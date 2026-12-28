//! Exporting: the settings an export runs with, saved presets, file naming, and the background
//! job that develops each photo at full size and writes it out (L12). Where there is no folder
//! to write into, each file is handed to whoever is using the app instead ([`hand_back`]).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::catalog::{Origin, Photo, load_source, load_source_with_proxies};
use crate::imaging::annotation::{AnnotationSet, frame::{Framing, Layout, Ratio}};
use crate::imaging::cutout::{Background, Matte};
use crate::imaging::encode::{self, CatalogFields, Encoding, Format, MetadataOptions, MetadataScope};
use crate::imaging::output::{self, ColorSpace, Corner, Resize, Rgb16, SharpenAmount, SharpenFor};
use crate::imaging::space::Target;
use crate::imaging::{Prepared, Settings, develop16_to};

/// An export has somewhere to go: a folder to write into, or someone to hand each file to.
pub const OFFERED: bool = crate::host::FILES || crate::host::HANDS_BACK_FILES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileType {
    Jpeg,
    Png,
    Tiff,
    WebP,
    Avif,
    Jxl,
    Heic,
    /// The original file, copied as it is.
    Original,
}

impl FileType {
    pub const ALL: [FileType; 8] = [FileType::Jpeg, FileType::Png, FileType::Tiff, FileType::WebP, FileType::Avif, FileType::Jxl, FileType::Heic, FileType::Original];

    pub fn id(self) -> &'static str {
        match self {
            FileType::Jpeg => "jpeg",
            FileType::Png => "png",
            FileType::Tiff => "tiff",
            FileType::WebP => "webp",
            FileType::Avif => "avif",
            FileType::Jxl => "jxl",
            FileType::Heic => "heic",
            FileType::Original => "original",
        }
    }

    pub fn from_id(id: &str) -> FileType {
        Self::ALL.into_iter().find(|f| f.id() == id).unwrap_or(FileType::Jpeg)
    }

    pub fn label(self) -> &'static str {
        match self {
            FileType::Jpeg => "JPEG",
            FileType::Png => "PNG",
            FileType::Tiff => "TIFF",
            FileType::WebP => "WebP",
            FileType::Avif => "AVIF",
            FileType::Jxl => "JPEG XL",
            FileType::Heic => "HEIC",
            FileType::Original => "Original",
        }
    }

    /// Whether a file of this type can be handed back: TIFF isn't taken, and a photo that was
    /// handed over has no original file to copy.
    pub fn handed_back(self) -> bool {
        matches!(self, FileType::Jpeg | FileType::Png)
    }

    pub(crate) fn has_quality(self, lossless: bool) -> bool {
        matches!(self, Self::Jpeg | Self::WebP | Self::Avif | Self::Jxl | Self::Heic)
            && (self != Self::Jxl || !lossless)
    }

    pub(crate) fn allows_16_bit(self) -> bool {
        self.encoder().is_some_and(Format::allows_16_bit)
    }

    pub(crate) fn allows_alpha(self) -> bool {
        self.encoder().is_some_and(Format::allows_alpha)
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn rendered_formats() -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(|kind| *kind != Self::Original && kind.offered())
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Jpeg => &["jpg", "jpeg"],
            Self::Png => &["png"],
            Self::Tiff => &["tif", "tiff"],
            Self::WebP => &["webp"],
            Self::Avif => &["avif"],
            Self::Jxl => &["jxl"],
            Self::Heic => &["heic", "heif"],
            Self::Original => &[],
        }
    }

    pub fn offered(self) -> bool {
        if !crate::host::FILES {
            return self.handed_back();
        }
        match self {
            Self::WebP | Self::Avif => cfg!(any(target_os = "macos", target_os = "linux")),
            Self::Jxl => cfg!(not(target_family = "wasm")),
            Self::Heic => encode::heic_available(),
            _ => true,
        }
    }

    pub fn extension(self, original_name: &str) -> String {
        match self.encoder() {
            Some(format) => format.extension().into(),
            None => Path::new(original_name).extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase()),
        }
    }

    fn encoder(self) -> Option<Format> {
        match self {
            FileType::Jpeg => Some(Format::Jpeg),
            FileType::Png => Some(Format::Png),
            FileType::Tiff => Some(Format::Tiff),
            FileType::WebP => Some(Format::WebP),
            FileType::Avif => Some(Format::Avif),
            FileType::Jxl => Some(Format::Jxl),
            FileType::Heic => Some(Format::Heic),
            FileType::Original => None,
        }
    }
}

/// What to do when a file of the planned name is already in the folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Existing {
    /// Number the new file instead (`name-1.jpg`).
    Unique,
    Overwrite,
    Skip,
}

impl Existing {
    pub const ALL: [Existing; 3] = [Existing::Unique, Existing::Overwrite, Existing::Skip];

    pub fn id(self) -> &'static str {
        match self {
            Existing::Unique => "unique",
            Existing::Overwrite => "overwrite",
            Existing::Skip => "skip",
        }
    }

    pub fn from_id(id: &str) -> Existing {
        Self::ALL.into_iter().find(|e| e.id() == id).unwrap_or(Existing::Unique)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Watermark {
    None,
    Text(String),
    Image(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    Nothing,
    ShowInFileManager,
    OpenIn,
}

impl After {
    pub const ALL: [After; 3] = [After::Nothing, After::ShowInFileManager, After::OpenIn];

    pub fn id(self) -> &'static str {
        match self {
            After::Nothing => "nothing",
            After::ShowInFileManager => "finder",
            After::OpenIn => "open",
        }
    }

    pub fn from_id(id: &str) -> After {
        Self::ALL.into_iter().find(|a| a.id() == id).unwrap_or(After::Nothing)
    }
}

/// Everything an export runs with. Presets are named copies of this.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportSettings {
    // Location
    pub folder: PathBuf,
    /// Put the files in this subfolder of `folder`; empty for none.
    pub subfolder: String,
    pub existing: Existing,
    // File naming
    /// Tokens: `{name}` original name, `{seq}` 1-based number, `{date}` capture date
    /// (YYYYMMDD), `{title}` the photo's title (else its name), `{text}` the custom text.
    pub template: String,
    pub custom_text: String,
    pub start_number: usize,
    // File settings
    pub file_type: FileType,
    pub(crate) video_preset: Option<crate::video::Preset>,
    pub hdr_gain_map: bool,
    /// Lossy compression quality, 0–100.
    pub quality: u8,
    pub lossless: bool,
    /// Keep JPEGs under this many KB.
    pub size_limit_kb: Option<u32>,
    pub color_space: ColorSpace,
    /// PNG, TIFF and JPEG XL.
    pub sixteen_bit: bool,
    // Sizing
    pub resize: Option<Resize>,
    pub dont_enlarge: bool,
    pub(crate) framing: Framing,
    // Output sharpening
    pub sharpen: Option<(SharpenFor, SharpenAmount)>,
    // Metadata
    pub metadata: MetadataScope,
    pub strip_location: bool,
    pub strip_personal: bool,
    // Watermark
    pub watermark: Watermark,
    /// The watermark's width as a percentage of the photo's.
    pub watermark_size: f32,
    pub watermark_opacity: f32,
    pub watermark_corner: Corner,
    // Post-processing
    pub after: After,
    pub open_app: Option<PathBuf>,
}

impl Default for ExportSettings {
    fn default() -> Self {
        ExportSettings {
            folder: default_folder(),
            subfolder: String::new(),
            existing: Existing::Unique,
            template: "{name}".into(),
            custom_text: String::new(),
            start_number: 1,
            file_type: FileType::Jpeg,
            video_preset: None,
            hdr_gain_map: false,
            quality: 90,
            lossless: false,
            size_limit_kb: None,
            color_space: ColorSpace::Srgb,
            sixteen_bit: false,
            resize: None,
            dont_enlarge: true,
            framing: Framing::default(),
            sharpen: None,
            metadata: MetadataScope::All,
            strip_location: false,
            strip_personal: false,
            watermark: Watermark::None,
            watermark_size: 18.0,
            watermark_opacity: 0.6,
            watermark_corner: Corner::BottomRight,
            after: After::Nothing,
            open_app: None,
        }
    }
}

pub fn default_folder() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
    let pictures = home.join("Pictures");
    if pictures.is_dir() { pictures } else { home }
}

fn resize_json(resize: Option<Resize>) -> Value {
    match resize {
        None => Value::Null,
        Some(Resize::LongEdge(px)) => json!({ "mode": "long", "value": px }),
        Some(Resize::ShortEdge(px)) => json!({ "mode": "short", "value": px }),
        Some(Resize::Dimensions(w, h)) => json!({ "mode": "dimensions", "width": w, "height": h }),
        Some(Resize::Megapixels(mp)) => json!({ "mode": "megapixels", "value": mp }),
        Some(Resize::Percent(p)) => json!({ "mode": "percent", "value": p }),
    }
}

fn resize_from(v: &Value) -> Option<Resize> {
    let n = |k: &str| v.get(k).and_then(Value::as_f64);
    let value = n("value").unwrap_or(0.0);
    Some(match v.get("mode")?.as_str()? {
        "long" => Resize::LongEdge(value as u32),
        "short" => Resize::ShortEdge(value as u32),
        "dimensions" => Resize::Dimensions(n("width")? as u32, n("height")? as u32),
        "megapixels" => Resize::Megapixels(value as f32),
        "percent" => Resize::Percent(value as f32),
        _ => return None,
    })
}

pub fn sharpen_for_id(s: SharpenFor) -> &'static str {
    match s {
        SharpenFor::Screen => "screen",
        SharpenFor::MattePaper => "matte",
        SharpenFor::GlossyPaper => "glossy",
    }
}

pub fn amount_id(a: SharpenAmount) -> &'static str {
    match a {
        SharpenAmount::Low => "low",
        SharpenAmount::Standard => "standard",
        SharpenAmount::High => "high",
    }
}

pub fn sharpen_for_from(id: &str) -> SharpenFor {
    match id {
        "matte" => SharpenFor::MattePaper,
        "glossy" => SharpenFor::GlossyPaper,
        _ => SharpenFor::Screen,
    }
}

pub fn amount_from(id: &str) -> SharpenAmount {
    match id {
        "low" => SharpenAmount::Low,
        "high" => SharpenAmount::High,
        _ => SharpenAmount::Standard,
    }
}

pub fn scope_id(s: MetadataScope) -> &'static str {
    match s {
        MetadataScope::All => "all",
        MetadataScope::AllExceptCamera => "no-camera",
        MetadataScope::CopyrightOnly => "copyright",
        MetadataScope::None => "none",
    }
}

pub fn scope_from(id: &str) -> MetadataScope {
    match id {
        "no-camera" => MetadataScope::AllExceptCamera,
        "copyright" => MetadataScope::CopyrightOnly,
        "none" => MetadataScope::None,
        _ => MetadataScope::All,
    }
}

pub fn corner_id(c: Corner) -> &'static str {
    match c {
        Corner::TopLeft => "top-left",
        Corner::TopRight => "top-right",
        Corner::BottomLeft => "bottom-left",
        Corner::BottomRight => "bottom-right",
        Corner::Centre => "centre",
    }
}

pub fn corner_from(id: &str) -> Corner {
    match id {
        "top-left" => Corner::TopLeft,
        "top-right" => Corner::TopRight,
        "bottom-left" => Corner::BottomLeft,
        "centre" => Corner::Centre,
        _ => Corner::BottomRight,
    }
}

impl ExportSettings {
    pub fn to_json(&self) -> Value {
        json!({
            "folder": self.folder.to_string_lossy(),
            "subfolder": self.subfolder,
            "existing": self.existing.id(),
            "template": self.template,
            "custom_text": self.custom_text,
            "start_number": self.start_number,
            "file_type": self.file_type.id(),
            "video_preset": self.video_preset.map(crate::video::Preset::id),
            "hdr_gain_map": self.hdr_gain_map,
            "quality": self.quality,
            "lossless": self.lossless,
            "size_limit_kb": self.size_limit_kb,
            "color_space": self.color_space.id(),
            "sixteen_bit": self.sixteen_bit,
            "resize": resize_json(self.resize),
            "dont_enlarge": self.dont_enlarge,
            "framing": self.framing,
            "sharpen": self.sharpen.map(|(f, a)| json!({ "for": sharpen_for_id(f), "amount": amount_id(a) })),
            "metadata": scope_id(self.metadata),
            "strip_location": self.strip_location,
            "strip_personal": self.strip_personal,
            "watermark": match &self.watermark {
                Watermark::None => Value::Null,
                Watermark::Text(text) => json!({ "text": text }),
                Watermark::Image(path) => json!({ "image": path.to_string_lossy() }),
            },
            "watermark_size": self.watermark_size,
            "watermark_opacity": self.watermark_opacity,
            "watermark_corner": corner_id(self.watermark_corner),
            "after": self.after.id(),
            "open_app": self.open_app.as_ref().map(|p| p.to_string_lossy()),
        })
    }

    /// Read settings back; anything missing or unreadable keeps its default.
    pub fn from_json(v: &Value) -> Self {
        let d = ExportSettings::default();
        let s = |k: &str| v.get(k).and_then(Value::as_str);
        let b = |k: &str, or: bool| v.get(k).and_then(Value::as_bool).unwrap_or(or);
        let f = |k: &str, or: f32| v.get(k).and_then(Value::as_f64).map_or(or, |n| n as f32);
        ExportSettings {
            folder: s("folder").filter(|p| !p.is_empty()).map_or(d.folder, PathBuf::from),
            subfolder: s("subfolder").unwrap_or_default().to_string(),
            existing: s("existing").map_or(d.existing, Existing::from_id),
            template: s("template").filter(|t| !t.trim().is_empty()).unwrap_or("{name}").to_string(),
            custom_text: s("custom_text").unwrap_or_default().to_string(),
            start_number: v.get("start_number").and_then(Value::as_u64).map_or(1, |n| n.max(1) as usize),
            file_type: s("file_type").map_or(d.file_type, FileType::from_id),
            video_preset: s("video_preset").and_then(crate::video::Preset::from_id),
            hdr_gain_map: b("hdr_gain_map", false),
            quality: v.get("quality").and_then(Value::as_u64).map_or(d.quality, |q| q.clamp(0, 100) as u8),
            lossless: b("lossless", false),
            size_limit_kb: v.get("size_limit_kb").and_then(Value::as_u64).map(|n| n.max(10) as u32),
            color_space: s("color_space").map_or(d.color_space, ColorSpace::from_id),
            sixteen_bit: b("sixteen_bit", false),
            resize: v.get("resize").and_then(resize_from),
            dont_enlarge: b("dont_enlarge", true),
            framing: v.get("framing").and_then(|value| serde_json::from_value(value.clone()).ok()).unwrap_or_default(),
            sharpen: v.get("sharpen").filter(|s| s.is_object()).map(|s| {
                let id = |k: &str| s.get(k).and_then(Value::as_str).unwrap_or_default();
                (sharpen_for_from(id("for")), amount_from(id("amount")))
            }),
            metadata: s("metadata").map_or(d.metadata, scope_from),
            strip_location: b("strip_location", false),
            strip_personal: b("strip_personal", false),
            watermark: match v.get("watermark") {
                Some(w) if w.get("text").is_some() => Watermark::Text(w["text"].as_str().unwrap_or_default().to_string()),
                Some(w) if w.get("image").is_some() => Watermark::Image(PathBuf::from(w["image"].as_str().unwrap_or_default())),
                _ => Watermark::None,
            },
            watermark_size: f("watermark_size", d.watermark_size).clamp(1.0, 100.0),
            watermark_opacity: f("watermark_opacity", d.watermark_opacity).clamp(0.0, 1.0),
            watermark_corner: s("watermark_corner").map_or(d.watermark_corner, corner_from),
            after: s("after").map_or(d.after, After::from_id),
            open_app: s("open_app").filter(|p| !p.is_empty()).map(PathBuf::from),
        }
    }

    /// These settings for an export whose files are handed back. There is no folder to choose
    /// and no other program to start, the encoder there writes no metadata, and a watermark
    /// can't be drawn or read from a file: each of those goes back to its default, and a file
    /// type that can't be handed back becomes JPEG.
    pub fn handed_back(self) -> Self {
        let d = ExportSettings::default();
        ExportSettings {
            folder: d.folder,
            subfolder: d.subfolder,
            existing: d.existing,
            file_type: if self.file_type.handed_back() { self.file_type } else { d.file_type },
            video_preset: None,
            hdr_gain_map: false,
            metadata: d.metadata,
            strip_location: d.strip_location,
            strip_personal: d.strip_personal,
            watermark: d.watermark,
            watermark_size: d.watermark_size,
            watermark_opacity: d.watermark_opacity,
            watermark_corner: d.watermark_corner,
            after: d.after,
            open_app: d.open_app,
            ..self
        }
    }

    /// These settings as an export can run with them here.
    pub fn offered(self) -> Self {
        if !crate::host::FILES {
            return self.handed_back();
        }
        if self.file_type.offered() { self } else { Self { file_type: FileType::Jpeg, ..self } }
    }

    pub(crate) fn supports_gain_map(file_type: FileType) -> bool {
        crate::host::FILES && matches!(file_type, FileType::Jpeg | FileType::Avif) && file_type.offered()
    }

    pub(crate) fn gain_map(&self) -> bool {
        self.hdr_gain_map && Self::supports_gain_map(self.file_type)
    }

    pub(crate) fn only_srgb(&self) -> bool {
        self.file_type == FileType::Avif || self.gain_map()
            || (cfg!(target_os = "windows") && self.file_type == FileType::Heic)
    }

    fn output_space(&self) -> ColorSpace {
        if self.only_srgb() { ColorSpace::Srgb } else { self.color_space }
    }

    /// Where the files go.
    pub fn destination(&self) -> PathBuf {
        let sub = sanitize(self.subfolder.trim());
        if sub.is_empty() { self.folder.clone() } else { self.folder.join(sub) }
    }

    /// A one-line description, for the preset list and the confirmation notice.
    pub fn summary(&self) -> String {
        let mut parts = vec![self.file_type.label().to_string()];
        if self.gain_map() {
            parts.push("HDR gain map".into());
        }
        if self.file_type == FileType::Jxl && self.lossless {
            parts.push("lossless".into());
        }
        if self.file_type != FileType::Original {
            match self.resize {
                Some(Resize::LongEdge(px)) => parts.push(format!("long edge {px}px")),
                Some(Resize::ShortEdge(px)) => parts.push(format!("short edge {px}px")),
                Some(Resize::Dimensions(w, h)) => parts.push(format!("within {w}×{h}")),
                Some(Resize::Megapixels(mp)) => parts.push(format!("{mp} MP")),
                Some(Resize::Percent(p)) => parts.push(format!("{p}%")),
                None => parts.push("full size".into()),
            }
            if let Some((w, h)) = self.framing.ratio.dimensions() {
                parts.push(format!("{w}:{h} canvas"));
            }
            parts.push(self.output_space().label().into());
        }
        parts.join(" · ")
    }
}

/// Names can't contain path separators or a colon (Finder shows `/` as `:`).
fn sanitize(text: &str) -> String {
    text.chars().map(|c| if matches!(c, '/' | ':' | '\\') { '-' } else { c }).collect::<String>().trim().to_string()
}

/// The file name (without extension) for one photo.
pub fn file_stem(template: &str, custom: &str, photo: &Item, sequence: usize) -> String {
    let date = photo.capture_date.map_or_else(|| "undated".into(), |date| photo.date_order.filename(date));
    crate::filename::stem(template, &photo.name, sequence, &date, &photo.fields.title, custom)
}

/// Lightroom's starting templates.
pub const TEMPLATES: [(&str, &str); 5] = [
    ("Filename", "{name}"),
    ("Filename - Sequence", "{name}-{seq}"),
    ("Date - Filename", "{date}-{name}"),
    ("Custom Name - Sequence", "{text}-{seq}"),
    ("Title", "{title}"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: String,
    pub builtin: bool,
    pub settings: ExportSettings,
}

pub fn builtin_presets() -> Vec<Preset> {
    let base = ExportSettings::default();
    let web = ExportSettings {
        subfolder: "Web 2048".into(),
        quality: 85,
        resize: Some(Resize::LongEdge(2048)),
        sharpen: Some((SharpenFor::Screen, SharpenAmount::Standard)),
        strip_location: true,
        ..base.clone()
    };
    let email = ExportSettings {
        subfolder: "Email".into(),
        quality: 75,
        size_limit_kb: Some(500),
        resize: Some(Resize::LongEdge(1000)),
        sharpen: Some((SharpenFor::Screen, SharpenAmount::Standard)),
        strip_location: true,
        strip_personal: true,
        ..base.clone()
    };
    let full = ExportSettings { subfolder: "Full size".into(), quality: 92, ..base.clone() };
    let print = ExportSettings {
        subfolder: "Print".into(),
        file_type: FileType::Tiff,
        sixteen_bit: true,
        color_space: ColorSpace::AdobeRgb,
        sharpen: Some((SharpenFor::GlossyPaper, SharpenAmount::Standard)),
        ..base.clone()
    };
    let originals = ExportSettings { subfolder: "Originals".into(), file_type: FileType::Original, ..base.clone() };
    let sharing = [
        ("Instagram Square", Ratio::Square, 1080, 1080),
        ("Instagram Portrait", Ratio::Portrait, 1080, 1350),
        ("Instagram Stories", Ratio::Story, 1080, 1920),
    ].map(|(name, ratio, width, height)| (name, ExportSettings {
        subfolder: name.into(),
        quality: 90,
        resize: Some(Resize::Dimensions(width, height)),
        framing: Framing { ratio, ..Framing::default() },
        sharpen: Some((SharpenFor::Screen, SharpenAmount::Standard)),
        strip_location: true,
        ..base.clone()
    }));
    [("Web 2048", web), ("Email", email), ("Full-size JPEG", full), ("Print TIFF (16-bit)", print), ("Originals", originals)]
        .into_iter()
        .chain(sharing)
        .map(|(name, settings)| Preset { name: name.into(), builtin: true, settings })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DragPhotoAs {
    Rendition,
    Original,
}

impl DragPhotoAs {
    pub(crate) const OPTIONS: &'static [(&'static str, &'static str)] =
        &[("rendition", "Rendered Photo"), ("original", "Original File")];
    pub(crate) const IDS: &'static [&'static str] = &["rendition", "original"];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Rendition => "rendition",
            Self::Original => "original",
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        match id {
            "rendition" => Some(Self::Rendition),
            "original" => Some(Self::Original),
            _ => None,
        }
    }
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy)]
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub(crate) enum PresetPurpose {
    Export,
    SaveCopy,
    Clipboard,
}

#[cfg(not(target_family = "wasm"))]
impl PresetPurpose {
    pub(crate) fn setting(self) -> &'static crate::settings::Setting<Option<String>> {
        use crate::settings::*;
        match self {
            Self::Export => &EXPORT_PRESET,
            Self::SaveCopy => &SAVE_COPY_PRESET,
            Self::Clipboard => &CLIPBOARD_PRESET,
        }
    }

    pub(crate) fn accepts(self, preset: &Preset) -> bool {
        let format = preset.settings.file_type;
        format.offered() && (matches!(self, Self::Export) || format != FileType::Original)
    }

    pub(crate) fn selected(self, app: &crate::app::Laika, presets: &Presets) -> Option<Preset> {
        self.named(app.catalog_setting(self.setting()).as_deref(), presets)
    }

    pub(crate) fn named(self, name: Option<&str>, presets: &Presets) -> Option<Preset> {
        let name = name?;
        presets.all().into_iter().find(|preset| preset.name == name && self.accepts(preset))
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl crate::app::Laika {
    pub(crate) fn apply_export_defaults(&self, settings: &mut ExportSettings) {
        use crate::settings::*;
        if let Some(space) = self.catalog_setting(&EXPORT_COLOR_SPACE) {
            settings.color_space = space;
        }
        if let Some(folder) = self.catalog_setting(&EXPORT_FOLDER) {
            settings.folder = folder;
        }
        if let Some(after) = self.catalog_setting(&EXPORT_AFTER) {
            settings.after = After::from_id(&after);
            if settings.after == After::OpenIn
                && let Some(app) = self.catalog_setting(&EXPORT_AFTER_APP)
            {
                settings.open_app = Some(app);
            }
        }
        match self.catalog_setting(&EXPORT_WATERMARK).as_deref() {
            Some("none") => settings.watermark = Watermark::None,
            Some("text") => {
                if let Some(text) = self.catalog_setting(&EXPORT_WATERMARK_TEXT).filter(|text| !text.trim().is_empty()) {
                    settings.watermark = Watermark::Text(text);
                }
            }
            Some("image") => {
                if let Some(path) = self.catalog_setting(&EXPORT_WATERMARK_IMAGE) {
                    settings.watermark = Watermark::Image(path);
                }
            }
            _ => {}
        }
    }
}

#[cfg(not(target_family = "wasm"))]
impl crate::app::Laika {
    /// Shared preset lookup for the photo copy commands. Their destination and delivery
    /// mechanism belong to the command; the preset supplies the rendered image settings.
    pub(crate) fn copy_render_settings(&self, purpose: PresetPurpose, presets: &Presets) -> ExportSettings {
        let mut settings = purpose.selected(self, presets).map(|preset| preset.settings).unwrap_or_default();
        if let Some(strip) = self.catalog_setting(&crate::settings::EXPORT_STRIP_LOCATION) {
            settings.strip_location = strip;
        }
        settings
    }
}

/// User presets and the last export's settings (for Export with Previous), kept beside the
/// app preferences so they work in every catalog.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Presets {
    pub user: Vec<Preset>,
    pub previous: Option<ExportSettings>,
}

impl Presets {
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else { return Self::default() };
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        Presets {
            user: v
                .get("presets")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter(|p| !Self::is_album(p))
                        .filter_map(|p| {
                            let name = p.get("name")?.as_str()?.to_string();
                            Some(Preset { name, builtin: false, settings: ExportSettings::from_json(p.get("settings")?) })
                        })
                        .collect()
                })
                .unwrap_or_default(),
            previous: v.get("previous").filter(|p| p.is_object()).map(ExportSettings::from_json),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        // A page keeps no files: nothing is kept from one visit to the next yet (webasm/plan.md).
        if !crate::host::FILES {
            return Ok(());
        }
        #[cfg(not(target_family = "wasm"))]
        {
            crate::prefs::modify_json(path, |doc| {
                let mut records: Vec<_> = Self::records(doc).iter().filter(|p| Self::is_album(p)).cloned().collect();
                records.extend(self.user.iter().map(|p| json!({ "name": p.name, "settings": p.settings.to_json() })));
                doc["presets"] = json!(records);
                doc["previous"] = json!(self.previous.as_ref().map(ExportSettings::to_json));
                (true, ())
            }).map_err(|e| e.to_string())
        }
        #[cfg(target_family = "wasm")]
        Ok(())
    }

    fn is_album(record: &Value) -> bool {
        record["kind"].as_str() == Some("album")
    }

    fn records(doc: &Value) -> &[Value] {
        doc["presets"].as_array().map_or(&[], Vec::as_slice)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn album_presets(path: &Path) -> Vec<crate::album::output::Preset> {
        let doc = std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null);
        Self::records(&doc).iter().filter(|p| Self::is_album(p)).filter_map(|p| {
            Some(crate::album::output::Preset {
                name: p["name"].as_str()?.to_owned(),
                settings: crate::album::output::Settings::from_json(p.get("settings")?),
            })
        }).collect()
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn put_album(
        path: &Path, name: &str, settings: &crate::album::output::Settings,
    ) -> Result<String, String> {
        let mut name = name.trim().to_owned();
        if name.is_empty() {
            return Err("Enter a preset name".into());
        }
        if crate::album::output::builtin_presets().iter().any(|preset| preset.name == name) {
            name.push_str(" (copy)");
        }
        crate::prefs::modify_json(path, |doc| {
            let mut records = Self::records(doc).to_vec();
            let value = json!({ "kind": "album", "name": name, "settings": settings.to_json() });
            if let Some(record) = records.iter_mut().find(|p| Self::is_album(p) && p["name"].as_str() == Some(&name)) {
                *record = value;
            } else {
                records.push(value);
            }
            doc["presets"] = json!(records);
            (true, name)
        }).map_err(|error| error.to_string())
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn remove_album(path: &Path, name: &str) -> Result<(), String> {
        crate::prefs::modify_json(path, |doc| {
            let mut records = Self::records(doc).to_vec();
            let before = records.len();
            records.retain(|p| !Self::is_album(p) || p["name"].as_str() != Some(name));
            let changed = records.len() != before;
            if changed {
                doc["presets"] = json!(records);
            }
            (changed, ())
        }).map_err(|error| error.to_string())
    }

    /// Built-in presets first, then the person's own.
    pub fn all(&self) -> Vec<Preset> {
        builtin_presets().into_iter().chain(self.user.iter().cloned()).collect()
    }

    /// Save `settings` as `name`, replacing a user preset of that name. Built-in names are
    /// taken: those get " (copy)".
    pub fn put(&mut self, name: &str, settings: ExportSettings) -> String {
        let mut name = name.trim().to_string();
        if name.is_empty() {
            name = "Untitled preset".into();
        }
        if builtin_presets().iter().any(|p| p.name == name) {
            name.push_str(" (copy)");
        }
        match self.user.iter_mut().find(|p| p.name == name) {
            Some(existing) => existing.settings = settings,
            None => self.user.push(Preset { name: name.clone(), builtin: false, settings }),
        }
        name
    }

    pub fn remove(&mut self, name: &str) {
        self.user.retain(|p| p.name != name);
    }
}

pub fn presets_path() -> PathBuf {
    // A run on a chosen catalog (tests, manual checks) keeps its presets beside that catalog,
    // as it leaves the app preferences alone.
    match crate::app_paths::catalog_override() {
        Some(catalog) => catalog.with_file_name("export-presets.json"),
        None => crate::prefs::default_path().with_file_name("export-presets.json"),
    }
}

/// One photo to export, detached from the catalog so the work runs in the background.
#[derive(Clone)]
pub struct Item {
    pub photo: Option<crate::catalog::PhotoId>,
    /// Position in the original selection when preflight holds back some items.
    pub(crate) sequence_offset: Option<usize>,
    pub name: String,
    pub origin: Origin,
    pub settings: Settings,
    pub white: (f32, f32),
    pub capture_date: Option<chrono::NaiveDate>,
    pub(crate) date_order: crate::region::DateOrder,
    pub private_location: bool,
    pub fields: CatalogFields,
    pub(crate) clip: Option<(crate::video::Info, crate::video::Edit)>,
}

impl Item {
    pub fn of(photo: &Photo) -> Self {
        Item {
            photo: Some(photo.id),
            sequence_offset: None,
            name: photo.name.clone(),
            origin: photo.origin.clone(),
            settings: photo.settings,
            white: photo.white(),
            capture_date: photo.capture_time.map(crate::capture_time::CaptureTime::date),
            date_order: crate::region::DateOrder::YearMonthDay,
            private_location: false,
            clip: photo.exif.video.map(|info| (info, photo.clip_edit)),
            fields: CatalogFields {
                location: photo.location_edit,
                title: photo.title.clone(),
                caption: photo.caption.clone(),
                keywords: photo.keywords.clone(),
                details: photo.details.clone(),
                rating: photo.rating,
                ..Default::default()
            },
        }
    }

    pub(crate) fn from_catalog(catalog: &crate::catalog::Catalog, id: crate::catalog::PhotoId) -> Self {
        let photo = catalog.photo(id);
        let mut item = Self::of(photo);
        item.private_location = crate::places::private_location(photo, &catalog.saved_places);
        if crate::keywords::SUPPORTED {
            item.fields.keywords = catalog.keyword_book.output_words(&photo.keywords, Default::default(), true);
            item.fields.keywords_authoritative = true;
        }
        item
    }

    pub(crate) fn from_app(app: &crate::app::Laika, id: crate::catalog::PhotoId) -> Self {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        return Self::with_preferences(&app.catalog, id, &app.prefs);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        Self::from_catalog(&app.catalog, id)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn with_preferences(catalog: &crate::catalog::Catalog, id: crate::catalog::PhotoId, prefs: &crate::settings::Prefs) -> Self {
        Self::with_catalog_photo(catalog, catalog.photo(id), prefs)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn with_catalog_photo(catalog: &crate::catalog::Catalog, photo: &Photo, prefs: &crate::settings::Prefs) -> Self {
        let mut item = Self::of(photo);
        let options = crate::metadata_policy::KeywordOptions::from_catalog(catalog, prefs);
        item.private_location = crate::places::private_location(photo, &catalog.saved_places);
        item.date_order = prefs.region().order;
        item.fields.keyword_style = options.style;
        item.fields.keywords = catalog.keyword_book.output_words(&photo.keywords, options, true);
        item.fields.keywords_authoritative = true;
        item
    }

    pub(crate) fn file_type(&self, settings: &ExportSettings) -> FileType {
        if (self.private_location || settings.strip_location) && settings.file_type == FileType::Original {
            FileType::Jpeg
        } else {
            settings.file_type
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn renders_clip(&self, settings: &ExportSettings) -> bool {
        self.clip.is_some() && self.file_type(settings) != FileType::Original
    }

    pub(crate) fn extension(&self, settings: &ExportSettings) -> String {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.renders_clip(settings) {
            return settings.video_preset.unwrap_or_default().extension().into();
        }
        self.file_type(settings).extension(&self.name)
    }

    pub(crate) fn original_path(&self) -> Option<&Path> {
        match &self.origin {
            Origin::File { path } | Origin::ApplePhotos { path, .. } => Some(path),
            Origin::Sample(_) => None,
        }
    }
}

/// Shared between the job and the UI.
#[derive(Default)]
pub struct Progress {
    pub total: AtomicUsize,
    pub done: AtomicUsize,
    pub cancel: AtomicBool,
}

impl Progress {
    pub fn fraction(&self) -> f32 {
        let total = self.total.load(Ordering::Relaxed).max(1);
        self.done.load(Ordering::Relaxed) as f32 / total as f32
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub written: Vec<PathBuf>,
    pub(crate) written_photos: Vec<crate::catalog::PhotoId>,
    pub(crate) written_clips: usize,
    /// Names whose file was already there, with "Skip".
    pub skipped: usize,
    pub failed: Vec<crate::activity::Failure>,
    pub(crate) warnings: Vec<crate::activity::Failure>,
    pub cancelled: bool,
    /// Photos written from their smart preview because the original was offline: these are
    /// at most `smart_preview::EDGE` pixels on the long side, whatever size was asked for.
    pub from_smart_previews: usize,
    pub private_locations_stripped: usize,
    /// Where files are handed back: the answer that ended the run before its last photo.
    pub stopped: Option<NotTaken>,
}

/// Why a file that was handed back wasn't taken. (What `page::save` answers, named here so
/// the run that asks can be tried where there is no page.)
#[derive(Debug, PartialEq)]
pub enum NotTaken {
    /// Whoever is using the app said no to this file.
    // (Only a page asks them, so elsewhere only the tests answer this.)
    #[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
    Declined,
    /// It couldn't be handed over: a sentence saying why.
    Refused(String),
}

/// Each item's target path, decided before any work starts so parallel workers never race for
/// a name: numbered when taken (by an existing file or an earlier item), or `None` to skip.
pub fn plan(settings: &ExportSettings, items: &[Item]) -> Vec<Option<PathBuf>> {
    let dir = settings.destination();
    let mut claimed = HashSet::new();
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let ext = item.extension(settings);
            let stem = file_stem(&settings.template, &settings.custom_text, item, settings.start_number + item.sequence_offset.unwrap_or(i));
            let name = |n: usize| {
                let stem = if n == 0 { stem.clone() } else { format!("{stem}-{n}") };
                if ext.is_empty() { stem } else { format!("{stem}.{ext}") }
            };
            let first = dir.join(name(0));
            if first.exists() && settings.existing == Existing::Skip {
                return None;
            }
            // macOS file names are case-insensitive.
            let key = |p: &Path| p.to_string_lossy().to_lowercase();
            let free = |p: &PathBuf, claimed: &HashSet<String>| {
                !claimed.contains(&key(p)) && (settings.existing == Existing::Overwrite || !p.exists())
            };
            let path = (0..).map(|n| dir.join(name(n))).find(|p| free(p, &claimed)).expect("a free name");
            claimed.insert(key(&path));
            Some(path)
        })
        .collect()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn file_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    path.metadata().ok().map(|meta| (meta.dev(), meta.ino()))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn same_original(original: &Path, target: &Path) -> bool {
    file_id(original).is_some_and(|id| file_id(target) == Some(id))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn protect_originals(settings: &ExportSettings, items: &[Item]) -> Result<(), String> {
    let originals: HashSet<_> = items.iter().filter_map(Item::original_path).filter_map(file_id).collect();
    for target in plan(settings, items).into_iter().flatten() {
        if file_id(&target).is_some_and(|id| originals.contains(&id)) {
            return Err(format!("Export would overwrite an original at {}. Choose another output folder.", target.display()));
        }
    }
    Ok(())
}

pub fn render(item: &Item, settings: &ExportSettings, cancel: &AtomicBool) -> Result<Rgb16, String> {
    render_sdr(item, settings, cancel, crate::smart_preview::Proxies::current().as_ref(), false, None).map(|(image, _)| image)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn render_preview(item: &Item, settings: &ExportSettings, cancel: &AtomicBool, edge: u32) -> Result<Rgb16, String> {
    render_sdr(item, settings, cancel, crate::smart_preview::Proxies::current().as_ref(), false, Some(edge)).map(|(image, _)| image)
}

struct DevelopedPixels {
    image: Rgb16,
    preview_edge: Option<u32>,
    matte: Option<Matte>,
}

pub(crate) fn render_pixels_with_proxies(
    item: &Item,
    settings: &ExportSettings,
    cancel: &AtomicBool,
    proxies: Option<&crate::smart_preview::Proxies>,
) -> Result<(Rgb16, Option<u32>), String> {
    let DevelopedPixels { mut image, preview_edge, matte } = render_pixels_at_range(item, settings, cancel, proxies, false, None)?;
    if let Some(matte) = matte {
        matte.flatten(&mut image, item.settings.cutout_background, &Target::of(settings.output_space()), false);
    }
    Ok((image, preview_edge))
}

fn render_pixels_at_range(
    item: &Item, settings: &ExportSettings, cancel: &AtomicBool,
    proxies: Option<&crate::smart_preview::Proxies>, hdr: bool, source_edge: Option<u32>,
) -> Result<DevelopedPixels, String> {
    if item.origin.path().is_some_and(crate::video::is_clip) {
        return Err("Open the video in Loupe to save a clip or capture a still frame.".into());
    }
    let (source, from_preview) = load_source_with_proxies(&item.origin, source_edge, proxies)?;
    let preview_edge = from_preview.then_some(source.width.max(source.height));
    let white = source.as_shot.unwrap_or(item.white);
    // A photo is exported once: its blurs are worked out only if its settings use them.
    let prepared = Prepared::for_one_develop(Arc::new(source));
    #[cfg(test)]
    if crate::imaging::ONE_AT_A_TIME.load(Ordering::Relaxed) {
        // Timing the export as it was before L28: both blurs, always.
        prepared.fine();
        prepared.coarse();
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    // Straight into the output colour space, so colours sRGB can't hold reach the file. The
    // stages below work on that space's values.
    let space = Target::of(settings.output_space());
    // On the CPU: sending a full-size photo to the GPU for one develop takes longer than
    // developing it here (the tests can time the other way).
    #[cfg(not(test))]
    let ordinary = || develop16_to(&prepared, &item.settings, white, &space);
    #[cfg(test)]
    let ordinary = || tests::ON_GPU
        .load(Ordering::Relaxed)
        .then(|| crate::imaging::gpu::develop16_to(&prepared, &item.settings, white, &space))
        .flatten()
        .unwrap_or_else(|| develop16_to(&prepared, &item.settings, white, &space));
    let developed = if hdr { crate::imaging::develop::develop_hdr(&prepared, &item.settings, white) } else { ordinary() };
    let matte = Matte::build(&item.settings, &prepared, (developed.width, developed.height), &item.origin.cache_key())?;
    drop(prepared);
    let image = Rgb16::from_raw(developed.width, developed.height, developed.rgb)
        .ok_or_else(|| "developed buffer has the wrong size".to_owned())?;
    Ok(DevelopedPixels { image, preview_edge, matte })
}

fn render_sdr(
    item: &Item, settings: &ExportSettings, cancel: &AtomicBool,
    proxies: Option<&crate::smart_preview::Proxies>, keep_alpha: bool, source_edge: Option<u32>,
) -> Result<(Rgb16, Option<Matte>), String> {
    let DevelopedPixels { mut image, mut matte, .. } = render_pixels_at_range(item, settings, cancel, proxies, false, source_edge)?;
    let background = item.settings.cutout_background;
    let keep_alpha = keep_alpha && background == Background::Transparent;
    let layout = settings.framing.layout(image.dimensions(), settings.resize, settings.dont_enlarge)?;
    // Preserve the original photo for the blur before resampling discards RGB under zero alpha.
    let padding = if keep_alpha && matte.is_some() { layout.blurred_padding(&image) } else { None };
    if layout.photo != image.dimensions() {
        let (w, h) = layout.photo;
        if keep_alpha && let Some(alpha) = matte.take() {
            let (resized, alpha) = alpha.resize_image(image, w, h);
            image = resized;
            matte = Some(alpha);
        } else {
            image = output::resize(&image, w, h);
            matte = matte.map(|alpha| alpha.resize(w, h));
        }
    }
    let stage = OutputStage::new(settings, layout, item.settings.annotations)?;
    let cutout = matte.as_ref().filter(|_| !keep_alpha).map(|alpha| (alpha, background));
    let image = stage.composite(image, cutout, padding, false);
    let matte = matte.filter(|_| keep_alpha).map(|alpha| alpha.pad(layout.canvas, layout.origin()));
    Ok((image, matte))
}

/// Apply the treatments that depend on the image's output size.
pub(crate) fn finish_render(
    image: Rgb16, settings: &ExportSettings, annotations: AnnotationSet,
) -> Result<Rgb16, String> {
    let layout = settings.framing.layout(image.dimensions(), settings.resize, settings.dont_enlarge)?;
    let image = resize_output(image, layout.photo);
    Ok(OutputStage::new(settings, layout, annotations)?.composite(image, None, None, false))
}

fn resize_output(image: Rgb16, (w, h): (u32, u32)) -> Rgb16 {
    if image.dimensions() == (w, h) {
        image
    } else {
        output::resize(&image, w, h)
    }
}

fn output_mark(width: u32, settings: &ExportSettings) -> Result<Option<image::RgbaImage>, String> {
    let mut mark = match &settings.watermark {
        Watermark::None => None,
        Watermark::Text(text) if text.trim().is_empty() => None,
        Watermark::Text(text) => {
            // Size the text so the mark spans the asked-for share of the width.
            let probe = encode::render_text(text, 100.0)?;
            let wanted = width as f32 * settings.watermark_size / 100.0;
            Some(encode::render_text(text, (100.0 * wanted / probe.width().max(1) as f32).max(6.0))?)
        }
        Watermark::Image(path) => {
            let mark = image::open(path).map_err(|e| format!("watermark image: {e}"))?.to_rgba8();
            let w = (width as f32 * settings.watermark_size / 100.0).max(1.0) as u32;
            let h = ((mark.height() as f32 * w as f32 / mark.width().max(1) as f32).round() as u32).max(1);
            Some(image::imageops::resize(&mark, w, h, image::imageops::FilterType::Lanczos3))
        }
    };
    if let Some(mark) = mark.as_mut() {
        // The mark's colours are sRGB's; the photo's are the output space's by now.
        let width = mark.width() as usize;
        Target::of(settings.output_space()).convert_rgba(mark, width);
    }
    Ok(mark)
}

struct OutputStage<'a> {
    settings: &'a ExportSettings,
    layout: Layout,
    annotations: AnnotationSet,
    mark: Option<image::RgbaImage>,
    target: Target,
}

impl<'a> OutputStage<'a> {
    fn new(settings: &'a ExportSettings, layout: Layout, annotations: AnnotationSet) -> Result<Self, String> {
        let mark = output_mark(layout.photo.0, settings)?;
        let target = Target::of(settings.output_space());
        Ok(Self { settings, layout, annotations, mark, target })
    }

    fn composite(&self, mut image: Rgb16, cutout: Option<(&Matte, Background)>, padding: Option<Rgb16>, hdr: bool) -> Rgb16 {
        let padding = padding.or_else(|| self.layout.blurred_padding(&image));
        if let Some((target, amount)) = self.settings.sharpen {
            output::sharpen(&mut image, target, amount);
        }
        self.annotations.composite(&mut image, &self.target, hdr);
        if let Some(mark) = &self.mark {
            let margin = (image.width().min(image.height()) as f32 * 0.03) as u32;
            output::composite_at_range(&mut image, mark, self.settings.watermark_corner, margin, self.settings.watermark_opacity, hdr);
        }
        if let Some((matte, background)) = cutout {
            matte.flatten(&mut image, background, &self.target, hdr);
        }
        self.layout.composite(image, padding, &self.target, hdr)
    }
}

/// The finished file's bytes for `item`.
pub(crate) fn produce(item: &Item, settings: &ExportSettings, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    produce_with_proxies(item, settings, cancel, crate::smart_preview::Proxies::current().as_ref())
}

pub(crate) fn produce_with_proxies(
    item: &Item, settings: &ExportSettings, cancel: &AtomicBool, proxies: Option<&crate::smart_preview::Proxies>,
) -> Result<Vec<u8>, String> {
    let Some(format) = item.file_type(settings).encoder() else {
        let path = item.original_path().ok_or("the sample photos have no original file")?;
        return std::fs::read(path).map_err(|e| e.to_string());
    };
    let (base, hdr, matte) = output_renditions(item, settings, format, cancel, proxies)?;
    encode_renditions(item, settings, format, &base, hdr.as_ref(), matte.as_ref())
}

fn output_renditions(
    item: &Item, settings: &ExportSettings, format: Format, cancel: &AtomicBool,
    proxies: Option<&crate::smart_preview::Proxies>,
) -> Result<(Rgb16, Option<Rgb16>, Option<Matte>), String> {
    let renditions = if settings.gain_map() {
        let DevelopedPixels { image, matte, .. } = render_pixels_at_range(item, settings, cancel, proxies, true, None)?;
        let layout = settings.framing.layout(image.dimensions(), settings.resize, settings.dont_enlarge)?;
        let hdr = resize_output(image, layout.photo);
        let base = crate::imaging::hdr::sdr(&hdr);
        let stage = OutputStage::new(settings, layout, item.settings.annotations)?;
        let matte = matte.map(|alpha| alpha.resize(layout.photo.0, layout.photo.1));
        let cutout = matte.as_ref().map(|alpha| (alpha, item.settings.cutout_background));
        let base = stage.composite(base, cutout, None, false);
        let hdr = stage.composite(hdr, cutout, None, true);
        (base, Some(hdr), None)
    } else {
        let (image, matte) = render_sdr(item, settings, cancel, proxies, format.allows_alpha(), None)?;
        (image, None, matte)
    };
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    Ok(renditions)
}

fn encode_renditions(
    item: &Item, settings: &ExportSettings, format: Format, base: &Rgb16, hdr: Option<&Rgb16>, matte: Option<&Matte>,
) -> Result<Vec<u8>, String> {
    if let Some(alpha) = matte {
        return encode::encode_alpha(base, alpha.values(), &encoding(item, settings, format));
    }
    match hdr {
        Some(hdr) => encode::gain_map::encode(base, hdr, &encoding(item, settings, format), settings.size_limit_kb),
        None => encode_rendered(item, settings, base, format),
    }
}

/// Offer the preset's encoding with an optional SDR PNG for applications that request PNG.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn clipboard_rendition(
    item: &Item, settings: &ExportSettings, png_fallback: bool, cancel: &AtomicBool,
) -> Result<(Format, Vec<u8>, Option<Vec<u8>>), String> {
    let format = item.file_type(settings).encoder().ok_or("Choose a rendered clipboard preset.")?;
    let (base, hdr, matte) = output_renditions(item, settings, format, cancel, crate::smart_preview::Proxies::current().as_ref())?;
    let primary = encode_renditions(item, settings, format, &base, hdr.as_ref(), matte.as_ref())?;
    let fallback = if png_fallback && format != Format::Png && !cancel.load(Ordering::Relaxed) {
        let mut options = encoding(item, settings, Format::Png);
        options.sixteen_bit = false;
        options.metadata.scope = MetadataScope::None;
        Some(match &matte {
            Some(alpha) => encode::encode_alpha(&base, alpha.values(), &options)?,
            None => encode::encode(&base, &options)?,
        })
    } else {
        None
    };
    Ok((format, primary, fallback))
}

/// Encode pixels already developed with these output settings. An album can reuse them
/// when writing a modern image and its JPEG fallback.
pub(crate) fn encode_rendered(
    item: &Item, settings: &ExportSettings, image: &Rgb16, format: Format,
) -> Result<Vec<u8>, String> {
    let encoding = encoding(item, settings, format);
    match settings.size_limit_kb {
        Some(kb) if format == Format::Jpeg => encode::encode_within(image, &encoding, kb as usize * 1024),
        _ => encode::encode(image, &encoding),
    }
}

fn encoding<'a>(item: &'a Item, settings: &ExportSettings, format: Format) -> Encoding<'a> {
    Encoding {
        format,
        quality: settings.quality as f32 / 100.0,
        lossless: settings.lossless && format == Format::Jxl,
        sixteen_bit: settings.sixteen_bit,
        space: settings.output_space(),
        source: item.original_path(),
        metadata: MetadataOptions {
            scope: settings.metadata,
            strip_location: settings.strip_location || item.private_location,
            strip_personal: settings.strip_personal,
        },
        fields: item.fields.clone(),
    }
}

/// Render an editor handoff and install it only if the reserved path is still free.
pub(crate) fn write_new(item: &Item, settings: &ExportSettings, path: &Path) -> Result<(), String> {
    let bytes = produce(item, settings, &AtomicBool::new(false))?;
    write_atomically(path, &bytes, false, true).map_err(|error| error.to_string())
}

#[cfg(test)]
pub(crate) fn write_to(item: &Item, settings: &ExportSettings, path: &Path) -> Result<(), String> {
    let bytes = produce(item, settings, &AtomicBool::new(false))?;
    write_atomically(path, &bytes, true, false).map_err(|error| error.to_string())
}

/// Write `bytes` beside `path` under a hidden name, then move it into place, so a cancelled or
/// failed export never leaves a partial file.
#[cfg(not(target_family = "wasm"))]
fn write_atomically(path: &Path, bytes: &[u8], overwrite: bool, _private: bool) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    if !_private {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    let mut temporary = builder.tempfile_in(parent)?;
    temporary.write_all(bytes)?;
    if overwrite {
        temporary.persist(path)?;
    } else {
        temporary.persist_noclobber(path)?;
    }
    Ok(())
}

#[cfg(target_family = "wasm")]
fn write_atomically(path: &Path, bytes: &[u8], _: bool, _: bool) -> std::io::Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.laika-tmp"));
    std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// How many photos to work on at once: develop and resampling already use every core, so a
/// couple of photos in flight keeps them busy without starving the interface.
fn workers(count: usize) -> usize {
    (crate::imaging::cores() / 4).clamp(1, 3).min(count.max(1))
}

/// Export every item. Runs on the calling thread (with a few helpers); call it from a
/// background task.
pub fn run(settings: &ExportSettings, items: &[Item], progress: &Progress) -> Report {
    run_with_progress(settings, items, progress, crate::smart_preview::Proxies::current().as_ref(), |_, _| {})
}

pub(crate) fn run_with_progress(
    settings: &ExportSettings,
    items: &[Item],
    progress: &Progress,
    proxies: Option<&crate::smart_preview::Proxies>,
    advanced: impl Fn(usize, usize) + Sync,
) -> Report {
    progress.total.store(items.len(), Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    run_counted(settings, items, &progress.cancel, proxies, |done, total| {
        progress.done.store(done, Ordering::Relaxed);
        advanced(done, total);
    })
}

pub(crate) struct Preflight {
    pub photo: Option<crate::catalog::PhotoId>,
    pub name: String,
    pub missing: bool,
    pub preview: bool,
    pub masks: bool,
    pub details: Vec<String>,
}

impl Preflight {
    pub(crate) fn blocked(&self) -> bool { self.missing || self.masks }
}

pub(crate) fn preflight(item: &Item, settings: &ExportSettings, proxies: Option<&crate::smart_preview::Proxies>) -> Option<Preflight> {
    use crate::smart_preview::Status;
    if item.clip.is_some() { return None; }
    let original = item.file_type(settings) == FileType::Original;
    let status = proxies.map_or_else(|| crate::smart_preview::status(&item.origin), |proxies| proxies.status(&item.origin));
    let mut missing = status == Status::Missing || (original && status == Status::Preview);
    let mut preview = !original && status == Status::Preview;
    let masks = if original { Vec::new() } else { crate::mask_finder::unresolved_masks(item.settings.masks, &item.origin) };
    let mut details = Vec::new();
    if missing {
        details.push("Original is unavailable".into());
    } else if !original && (preview || settings.resize.is_some()) {
        let decoded = if preview {
            let proxies = proxies.cloned().or_else(crate::smart_preview::Proxies::current);
            proxies.ok_or_else(|| "Smart preview is unavailable".to_string())
                .and_then(|store| store.load(&item.origin, None)).map(|image| (image, true))
        } else {
            load_source_with_proxies(&item.origin, Some(1024), proxies)
        };
        match decoded {
            Ok((source, from_preview)) => {
                preview = from_preview;
                let scale = match (&item.origin, from_preview) {
                    (_, true) => 1.0,
                    (Origin::Sample(_), false) => source.width as f32 / crate::imaging::scene::FULL_WIDTH as f32,
                    _ => source.scale,
                };
                let full = |side| (side as f32 / scale.max(f32::EPSILON)).round() as u32;
                let prepared = Prepared::for_one_develop(Arc::new(source));
                let warp = prepared.warp_at(&item.settings, full(prepared.width()) as f32, full(prepared.height()) as f32);
                let (w, h) = warp.size();
                let (w, h) = item.settings.crop.output_size(w as u32, h as u32);
                if from_preview {
                    details.push(format!("Smart preview · {w} × {h} cropped pixels available"));
                }
                if settings.resize.is_some() && (settings.dont_enlarge || from_preview) {
                    match settings.framing.layout((w, h), settings.resize, false) {
                        Ok(layout) if layout.photo.0 > w || layout.photo.1 > h => details.push(format!(
                            "Requested {} × {} photo from {w} × {h} cropped pixels", layout.photo.0, layout.photo.1
                        )),
                        Ok(_) => {}
                        Err(reason) => { missing = true; details.push(reason); }
                    }
                }
            }
            Err(reason) => { missing = true; details.push(reason); }
        }
    }
    if !masks.is_empty() {
        details.push(format!("Unresolved masks · {}", masks.join(", ")));
    }
    (!details.is_empty()).then(|| Preflight {
        photo: item.photo, name: item.name.clone(), missing, preview, masks: !masks.is_empty(), details,
    })
}

pub(crate) fn run_checked(
    settings: &ExportSettings, items: &[Item], cancel: &AtomicBool,
    proxies: Option<&crate::smart_preview::Proxies>, advanced: impl Fn(usize, usize) + Sync,
) -> Report {
    let mut ready = Vec::new();
    let mut failures = Vec::new();
    let mut warnings = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) { return Report { cancelled: true, ..Default::default() }; }
        if let Some(issue) = preflight(item, settings, proxies) {
            let block = issue.blocked() || issue.preview;
            let detail = crate::activity::Failure::new(issue.photo, issue.name, issue.details.join(" · "));
            if block {
                failures.push(detail);
                continue;
            }
            // Don't Enlarge already authorizes smaller output from an available original.
            warnings.push(detail);
        }
        let mut item = item.clone();
        item.sequence_offset.get_or_insert(index);
        ready.push(item);
    }
    let mut report = if ready.is_empty() {
        Report::default()
    } else {
        run_counted(settings, &ready, cancel, proxies, |done, _| advanced(done + failures.len(), items.len()))
    };
    report.failed.extend(failures);
    report.warnings.extend(warnings);
    report
}

fn write_item(
    item: &Item, path: &Path, settings: &ExportSettings, cancel: &AtomicBool,
    proxies: Option<&crate::smart_preview::Proxies>,
) -> Result<Option<PathBuf>, String> {
    let overwrite = settings.existing == Existing::Overwrite;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if item.renders_clip(settings) && let Some((info, edit)) = item.clip {
        let source = item.original_path().ok_or("The video original is unavailable.")?;
        let preset = settings.video_preset.unwrap_or_default();
        let written = crate::video::render_clip(source, edit.range(info), edit.grade, preset, path, overwrite, cancel)?;
        return match (written, settings.existing) {
            (true, _) => Ok(Some(path.to_owned())),
            (false, Existing::Skip) => Ok(None),
            _ => Err("A file with this name already exists. Choose a different name.".into()),
        };
    }
    let bytes = produce_with_proxies(item, settings, cancel, proxies)?;
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    match write_atomically(path, &bytes, overwrite, false) {
        Ok(()) => Ok(Some(path.to_owned())),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && settings.existing == Existing::Skip => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

pub(crate) fn run_counted(
    settings: &ExportSettings,
    items: &[Item],
    cancel: &AtomicBool,
    proxies: Option<&crate::smart_preview::Proxies>,
    advanced: impl Fn(usize, usize) + Sync,
) -> Report {
    let mut report = Report::default();
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if settings.existing == Existing::Overwrite
        && let Err(error) = protect_originals(settings, items)
    {
        report.failed.push(crate::activity::Failure::file(settings.destination(), error));
        return report;
    }
    if let Err(e) = std::fs::create_dir_all(settings.destination()) {
        report.failed.push(crate::activity::Failure::file(settings.destination(), e.to_string()));
        return report;
    }
    let targets = plan(settings, items);
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<(usize, Result<Option<PathBuf>, String>)>> = Mutex::new(Vec::with_capacity(items.len()));
    crate::imaging::scope(|scope| {
        for _ in 0..workers(items.len()) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= items.len() || cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let outcome = match &targets[i] {
                        None => Ok(None),
                        Some(path) => write_item(&items[i], path, settings, cancel, proxies),
                    };
                    let mut results = results.lock().unwrap_or_else(|e| e.into_inner());
                    results.push((i, outcome));
                    advanced(results.len(), items.len());
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap_or_else(|e| e.into_inner());
    results.sort_by_key(|(i, _)| *i);
    report.cancelled = cancel.load(Ordering::Relaxed);
    for (i, outcome) in results {
        match outcome {
            Ok(Some(path)) => {
                report.from_smart_previews += usize::from(items[i].clip.is_none() && proxies.is_some_and(|proxies| {
                    proxies.status(&items[i].origin) == crate::smart_preview::Status::Preview
                }));
                report.private_locations_stripped += usize::from(items[i].private_location);
                report.written_photos.extend(items[i].photo);
                report.written_clips += usize::from(items[i].clip.is_some());
                report.written.push(path)
            }
            Ok(None) => report.skipped += 1,
            Err(error) if report.cancelled && error == "cancelled" => {}
            Err(error) => report.failed.push(crate::activity::Failure::new(items[i].photo, items[i].name.clone(), error)),
        }
    }
    report
}

/// Export every item where there is no folder to write into: each file is made, then offered
/// to `hand_over` under its planned name. One photo at a time and in order, as only one file
/// can be offered at once. The first file that isn't taken ends the run. Each photo is made
/// on `executor`: where that is the interface's own thread, the interface gets a turn between
/// one photo and the next.
pub async fn hand_back(
    settings: &ExportSettings,
    items: &[Item],
    progress: &Arc<Progress>,
    executor: &gpui_pre::BackgroundExecutor,
    mut hand_over: impl AsyncFnMut(&str, &[u8]) -> Result<(), NotTaken>,
) -> Report {
    progress.total.store(items.len(), Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    let mut report = Report::default();
    let settings = Arc::new(settings.clone());
    for (item, target) in items.iter().zip(plan(&settings, items)) {
        if progress.cancelled() {
            break;
        }
        let name = target.as_deref().and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned());
        // The plan leaves a photo out when a file of its name is there to be kept.
        let Some(name) = name else {
            report.skipped += 1;
            progress.done.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        // A photo of the library the page follows is fetched for this, as it is for Develop.
        #[cfg(target_family = "wasm")]
        crate::photos_sync::fetch_original(&item.origin).await;
        let made = executor
            .spawn({
                let (item, settings, progress) = (item.clone(), settings.clone(), progress.clone());
                async move { produce(&item, &settings, &progress.cancel) }
            })
            .await;
        match made {
            _ if progress.cancelled() => break,
            Err(error) => report.failed.push(crate::activity::Failure::new(item.photo, item.name.clone(), error)),
            Ok(bytes) => match hand_over(&name, &bytes).await {
                Ok(()) => {
                    report.from_smart_previews += usize::from(crate::smart_preview::stands_in(&item.origin));
                    report.private_locations_stripped += usize::from(item.private_location);
                    report.written.push(PathBuf::from(name));
                }
                Err(not) => {
                    report.stopped = Some(not);
                    break;
                }
            },
        }
        progress.done.fetch_add(1, Ordering::Relaxed);
    }
    report.cancelled = progress.cancelled();
    report
}

/// Post-processing once an export finishes.
pub fn after_export(settings: &ExportSettings, written: &[PathBuf]) {
    if written.is_empty() || !crate::host::PROGRAMS {
        return;
    }
    match settings.after {
        After::Nothing => {}
        After::ShowInFileManager => {
            if let Err(error) = crate::file_manager::show(written, true) {
                log::warn!("Could not show the export in the file manager: {error}");
            }
        }
        After::OpenIn => {
            if let Some(app) = &settings.open_app {
                if let Some(editor) = crate::external::Editor::at(app)
                    && let Err(error) = editor.open(written)
                {
                    log::warn!("Could not open the export in the editor: {error}");
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::catalog::SAMPLE_WHITE;

    #[test]
    fn photo_backlog_preflight_blocks_an_offline_proxy_with_a_pending_sky() {
        use crate::imaging::masks::{Blend, Component, MaskSet, Masks, Shape, tests::mask};
        use crate::imaging::detect::Detect;
        let dir = tempfile::tempdir().unwrap();
        let proxies = crate::smart_preview::Proxies::at(dir.path().join("previews"));
        let mut photo = item("offline.png", 0);
        photo.photo = Some(73);
        photo.origin = Origin::File { path: dir.path().join("offline.png") };
        let source = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2000, 400, image::Rgb([60, 110, 150])));
        proxies.put(&photo.origin, crate::imaging::SourceImage::from_dynamic(&source, 2000)).unwrap();
        photo.settings.masks = MaskSet::of(Masks { masks: vec![mask("Sky", vec![Component {
            shape: Shape::Detected { what: Detect::Sky, map: None, of: String::new() },
            blend: Blend::Add,
            invert: false,
        }], &[])] });
        let settings = ExportSettings {
            folder: dir.path().join("output"), resize: Some(Resize::LongEdge(4000)), ..Default::default()
        };
        let finding = preflight(&photo, &settings, Some(&proxies)).unwrap();
        assert!(finding.preview && finding.masks && finding.blocked());
        assert!(finding.details.iter().any(|line| line.contains("2000")));
        assert!(finding.details.iter().any(|line| line.contains("4000")));
        let report = run_checked(&settings, &[photo], &AtomicBool::new(false), Some(&proxies), |_, _| {});
        assert_eq!(report.failed[0].photo, Some(73));
        assert!(report.written.is_empty() && !settings.folder.exists());
    }

    fn item(name: &str, i: usize) -> Item {
        Item {
            photo: None,
            sequence_offset: None,
            name: name.into(),
            origin: Origin::Sample(i),
            settings: Settings::default(),
            white: SAMPLE_WHITE,
            capture_date: chrono::DateTime::from_timestamp(1_790_000_000, 0).map(|time| time.date_naive()),
            date_order: crate::region::DateOrder::YearMonthDay,
            private_location: false,
            clip: None,
            fields: CatalogFields { title: if i == 1 { "Glacier lagoon".into() } else { String::new() }, ..Default::default() },
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn jpeg_xl_export_reimports_lossless_sixteen_bit_pixels() {
        use crate::imaging::{decode, space};
        use image::ImageDecoder;

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("gradient.png");
        Rgb16::from_fn(93, 67, |x, y| {
            image::Rgb([(701 * x + 17 * y) as u16, (23 * x + 880 * y) as u16, (891 * y + 11 * x) as u16])
        }).save(&path).unwrap();
        let mut item = item("gradient.png", 0);
        item.origin = Origin::File { path };
        let settings = ExportSettings {
            file_type: FileType::Jxl,
            lossless: true,
            sixteen_bit: true,
            color_space: ColorSpace::DisplayP3,
            ..Default::default()
        };
        assert!(settings.file_type.offered());
        assert_eq!(ExportSettings::from_json(&settings.to_json()), settings);
        let cancel = AtomicBool::new(false);
        let expected = render(&item, &settings, &cancel).unwrap();
        let jxl = produce(&item, &settings, &cancel).unwrap();
        let mut decoder = jxl_oxide::integration::JxlDecoder::new(jxl.as_slice()).unwrap();
        assert_eq!(decoder.color_type(), image::ColorType::Rgb16);
        let profile = decoder.icc_profile().unwrap().unwrap();
        let pixels = image::DynamicImage::from_decoder(decoder).unwrap().into_rgb16();
        assert!(pixels == expected, "lossless JPEG XL changed the rendered pixels");
        let output = folder.path().join("gradient.jxl");
        std::fs::write(&output, jxl).unwrap();
        assert!(crate::ingest::is_photo(&output));
        assert_eq!(crate::ingest::probe(&output).unwrap().exif.dimensions, "93 × 67");
        let decoded = decode::decode_file(&output, None).unwrap();
        let linear = decoded.linear.as_ref().unwrap();
        let reader = space::Reader::of(&profile).unwrap();
        let max_error = pixels.pixels().zip(linear.chunks_exact(3))
            .flat_map(|(pixel, actual)| reader.linear(pixel.0).into_iter().zip(actual))
            .map(|(wanted, actual)| (wanted - actual).abs())
            .fold(0.0f32, f32::max);
        assert!(max_error < 0.0001, "linear decode exceeded the tolerance: {max_error}");
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn hdr_export_keeps_the_sdr_rendition_and_gain_map() {
        use crate::imaging::tiff_xmp::write_merged_dng;

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("steps.dng");
        let linear: Vec<f32> = (0..96 * 64)
            .flat_map(|i| {
                let light = [0.2, 1.3, 2.6, 5.2][i % 96 / 24];
                [light, light, light]
            })
            .collect();
        write_merged_dng(std::fs::File::create(&path).unwrap(), 96, 64, &linear).unwrap();
        let mut source = item("steps.dng", 1);
        source.origin = Origin::File { path };
        let cancel = AtomicBool::new(false);
        assert!(!ExportSettings::from_json(&json!({})).gain_map());

        for file_type in [FileType::Jpeg, FileType::Avif] {
            let settings = ExportSettings {
                file_type, hdr_gain_map: true, resize: Some(Resize::LongEdge(72)),
                metadata: MetadataScope::None, quality: 96, ..Default::default()
            };
            assert!(ExportSettings::from_json(&settings.to_json()).gain_map());
            let ordinary = produce(&source, &ExportSettings { hdr_gain_map: false, ..settings.clone() }, &cancel).unwrap();
            let bytes = produce(&source, &settings, &cancel).unwrap();
            let marker: &[u8] = if file_type == FileType::Jpeg { b"MPF\0" } else { b"tmap" };
            assert!(bytes.windows(marker.len()).any(|window| window == marker));
            assert!(!ordinary.windows(marker.len()).any(|window| window == marker));
            let path = folder.path().join(format!("rendition.{}", file_type.extension("dng")));
            std::fs::write(&path, bytes).unwrap();
            let decoded = crate::imaging::decode::decode_file(&path, None).unwrap();
            assert_eq!((decoded.width, decoded.height), (72, 48));
            let sample = |x: usize| decoded.rgb[(24 * 72 + x) * 3];
            assert!((115..=133).contains(&sample(9)));
            assert!(sample(27) < sample(45) && sample(45) < sample(63));

            let framed = ExportSettings {
                resize: Some(Resize::Dimensions(90, 160)),
                framing: Framing { ratio: Ratio::Story, ..Framing::default() },
                ..settings
            };
            let bytes = produce(&source, &framed, &cancel).unwrap();
            assert!(bytes.windows(marker.len()).any(|window| window == marker));
            std::fs::write(&path, bytes).unwrap();
            let decoded = crate::imaging::decode::decode_file(&path, None).unwrap();
            assert_eq!((decoded.width, decoded.height), (90, 160));
            assert!(decoded.rgb[..3].iter().all(|&sample| sample >= 250));
        }
    }

    #[test]
    fn sharing_presets_keep_exact_canvas_dimensions_for_any_photo_orientation() {
        let presets = builtin_presets();
        for (name, size) in [
            ("Instagram Square", (1080, 1080)),
            ("Instagram Portrait", (1080, 1350)),
            ("Instagram Stories", (1080, 1920)),
        ] {
            let settings = &presets.iter().find(|preset| preset.name == name).unwrap().settings;
            for source in [(4000, 3000), (3000, 4000), (240, 120)] {
                let layout = settings.framing.layout(source, settings.resize, settings.dont_enlarge).unwrap();
                assert_eq!(layout.canvas, size);
                assert!(layout.photo.0 <= source.0 && layout.photo.1 <= source.1);
                assert!((f64::from(layout.photo.0) / f64::from(layout.photo.1)
                    - f64::from(source.0) / f64::from(source.1)).abs() < 0.005);
            }
        }
    }

    /// For timing: develop exports on the GPU.
    pub(crate) static ON_GPU: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// A whole export of real files, three ways: as it was before L28 (the preparation steps
    /// on one core), as it is now, and with the develop itself on the GPU.
    /// `RAW_SAMPLES=<dir> cargo test export_three_ways -- --ignored --nocapture`
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn export_three_ways() {
        use crate::imaging::ONE_AT_A_TIME;
        let dir = PathBuf::from(std::env::var("RAW_SAMPLES").expect("set RAW_SAMPLES"));
        let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| crate::imaging::raw::is_raw(p)).collect();
        files.sort();
        let rounds: usize = std::env::var("ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
        for (name, edit) in [("default settings", Settings::default()), ("busy settings", busy_settings())] {
            let items: Vec<Item> = (0..rounds)
                .flat_map(|round| files.iter().enumerate().map(move |(i, path)| (round, i, path.clone())))
                .map(|(round, i, path)| Item {
                    photo: None,
                    sequence_offset: None,
                    name: format!("{round}-{i}.raw"),
                    origin: Origin::File { path },
                    settings: edit,
                    white: crate::imaging::DEFAULT_WHITE,
                    capture_date: chrono::DateTime::from_timestamp(1_790_000_000 + (round * 100 + i) as i64, 0)
                        .map(|time| time.date_naive()),
                    date_order: crate::region::DateOrder::YearMonthDay,
                    clip: None,
                    private_location: false,
                    fields: CatalogFields::default(),
                })
                .collect();
            println!("--- {} photos, {name}", items.len());
            let mut before = 0.0;
            for (way, serial, gpu) in [("warm-up", false, false), ("as it was", true, false), ("now", false, false), ("now, develop on the GPU", false, true)] {
                ONE_AT_A_TIME.store(serial, Ordering::Relaxed);
                ON_GPU.store(gpu, Ordering::Relaxed);
                let out = temp("three-ways");
                let settings = ExportSettings { folder: out.clone(), subfolder: String::new(), ..ExportSettings::default() };
                let progress = Progress::default();
                let started = std::time::Instant::now();
                let report = run(&settings, &items, &progress);
                let took = started.elapsed().as_secs_f64();
                assert!(report.failed.is_empty(), "{:?}", report.failed);
                std::fs::remove_dir_all(&out).ok();
                if way == "as it was" {
                    before = took;
                }
                if way != "warm-up" {
                    println!("{way:<26} {:>6.2} s a photo   {:>5.1} photos a minute   {:.2}x", took / items.len() as f64, items.len() as f64 * 60.0 / took, before / took);
                }
            }
            ONE_AT_A_TIME.store(false, Ordering::Relaxed);
            ON_GPU.store(false, Ordering::Relaxed);
        }
    }

    /// Settings with something in every stage, for timing and for comparing pipelines.
    pub(crate) fn busy_settings() -> Settings {
        use crate::imaging::Param;
        Settings::default().with(&[
            (Param::Temp, 12.0),
            (Param::Exposure, 0.4),
            (Param::Contrast, 20.0),
            (Param::Highlights, -40.0),
            (Param::Shadows, 30.0),
            (Param::Texture, 20.0),
            (Param::Clarity, 25.0),
            (Param::Vibrance, 20.0),
            (Param::CurveLights, 15.0),
            (Param::SharpenAmount, 60.0),
            (Param::NoiseLuminance, 25.0),
            (Param::NoiseColor, 25.0),
            (Param::Vignette, -25.0),
        ])
    }

    /// Where an export's time goes, and a preview's:
    /// `BENCH_RAW=<file> cargo test where_the_time_goes -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn where_the_time_goes() {
        use crate::imaging::{develop, develop16};
        let path = PathBuf::from(std::env::var("BENCH_RAW").expect("set BENCH_RAW"));
        let origin = Origin::File { path: path.clone() };
        let time = |what: &str, started: std::time::Instant| println!("{what:<44} {:>8.1} ms", started.elapsed().as_secs_f64() * 1e3);
        #[cfg(target_os = "macos")]
        if crate::imaging::raw::is_raw(&path) {
            println!("--- the parts of a full-size RAW decode");
            let t = std::time::Instant::now();
            let raw = crate::imaging::raw::decode(&path, None).unwrap();
            time("Core Image decode, to RGB floats", t);
            let t = std::time::Instant::now();
            let source = crate::imaging::SourceImage::from_linear(raw.width, raw.height, raw.linear, raw.as_shot);
            time("the 8-bit view of it", t);
            let t = std::time::Instant::now();
            let _ = (crate::imaging::raw::corrects_lens(&path), crate::imaging::macos::shot_info(&path), crate::imaging::raw::camera_reference(&path));
            time("lens, EXIF and the camera's rendering", t);
            let d = crate::imaging::detail::DetailSettings::of(&busy_settings()).unwrap();
            let t = std::time::Instant::now();
            let _ = crate::imaging::detail::maps_of(&source.rgb, source.width as usize, source.height as usize, 1.0, &d);
            time("detail maps (sharpen 60, noise 25/25)", t);
        }
        for (label, edge) in [("full size", None), ("preview (1800 px)", Some(1800))] {
            println!("--- {label}");
            let t = std::time::Instant::now();
            let source = load_source(&origin, edge).unwrap();
            time("decode", t);
            println!("{} × {} ({:.1} MP)", source.width, source.height, source.width as f64 * source.height as f64 / 1e6);
            let white = source.as_shot.unwrap_or(crate::imaging::DEFAULT_WHITE);
            let t = std::time::Instant::now();
            let prepared = Prepared::new(Arc::new(source));
            time("prepare (brightness and two blurs)", t);
            for (name, settings) in [("default", Settings::default()), ("busy", busy_settings())] {
                if edge.is_some() {
                    let t = std::time::Instant::now();
                    let _ = develop(&prepared, &settings, white);
                    time(&format!("develop 8-bit, {name}, first"), t);
                    let t = std::time::Instant::now();
                    for _ in 0..10 {
                        let _ = develop(&prepared, &settings, white);
                    }
                    println!("{:<44} {:>8.1} ms", format!("develop 8-bit, {name}, again"), t.elapsed().as_secs_f64() * 100.0);
                    let t = std::time::Instant::now();
                    let first = crate::imaging::gpu::develop(&prepared, &settings, white);
                    time(&format!("GPU develop 8-bit, {name}, first"), t);
                    if first.is_some() {
                        let t = std::time::Instant::now();
                        for _ in 0..50 {
                            let _ = crate::imaging::gpu::develop(&prepared, &settings, white);
                        }
                        println!("{:<44} {:>8.1} ms", format!("GPU develop 8-bit, {name}, again"), t.elapsed().as_secs_f64() * 20.0);
                    }
                } else {
                    let t = std::time::Instant::now();
                    let deep = develop16(&prepared, &settings, white);
                    time(&format!("develop 16-bit, {name}"), t);
                    let t = std::time::Instant::now();
                    let on_gpu = crate::imaging::gpu::develop16(&prepared, &settings, white);
                    time(&format!("GPU develop 16-bit, {name}, first"), t);
                    if on_gpu.is_some() {
                        let t = std::time::Instant::now();
                        let _ = crate::imaging::gpu::develop16(&prepared, &settings, white);
                        time(&format!("GPU develop 16-bit, {name}, again"), t);
                    }
                    if name == "busy" {
                        let image = Rgb16::from_raw(deep.width, deep.height, deep.rgb).unwrap();
                        let encoding = Encoding {
                            format: Format::Jpeg,
                            quality: 0.85,
                            lossless: false,
                            sixteen_bit: false,
                            space: settings_space(),
                            source: Some(&path),
                            metadata: MetadataOptions { scope: MetadataScope::All, strip_location: false, strip_personal: false },
                            fields: CatalogFields::default(),
                        };
                        let t = std::time::Instant::now();
                        let bytes = encode::encode(&image, &encoding).unwrap();
                        time("encode JPEG", t);
                        println!("{} bytes", bytes.len());
                        let t = std::time::Instant::now();
                        let _ = output::resize(&image, 2048, 2048 * image.height() / image.width());
                        time("resize to 2048 px", t);
                    }
                }
            }
        }
    }

    fn settings_space() -> crate::imaging::output::ColorSpace {
        ExportSettings::default().color_space
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("laika-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// An export is developed straight into its colour space: a photo's colours that sRGB
    /// can't hold reach a Display P3 file as they are, and an Adobe RGB file holds what
    /// Adobe RGB can. The file says which space it is in.
    #[test]
    fn an_export_keeps_what_srgb_cannot_hold() {
        use crate::imaging::output::ColorSpace;
        use image::Rgb;
        let dir = temp("wide-export");
        // Two patches in Display P3: its own red, and sRGB's red as P3 writes it.
        let mut chart = Rgb16::from_pixel(64, 32, Rgb([65535, 0, 0]));
        for (x, _, p) in chart.enumerate_pixels_mut() {
            if x >= 32 {
                *p = Rgb([234 * 257, 51 * 257, 35 * 257]);
            }
        }
        let encoding = |space| Encoding {
            format: Format::Png,
            quality: 1.0,
            lossless: false,
            sixteen_bit: false,
            space,
            source: None,
            metadata: MetadataOptions { scope: MetadataScope::All, strip_location: false, strip_personal: false },
            fields: CatalogFields::default(),
        };
        let original = dir.join("chart.png");
        std::fs::write(&original, encode::encode(&chart, &encoding(ColorSpace::DisplayP3)).unwrap()).unwrap();
        let item = Item { origin: Origin::File { path: original.clone() }, ..item("chart.png", 0) };
        // The file's own code values, whatever space it says they are in.
        let written = |space: ColorSpace| {
            let settings = ExportSettings { color_space: space, file_type: FileType::Png, resize: None, sharpen: None, ..ExportSettings::default() };
            let image = render(&item, &settings, &AtomicBool::new(false)).unwrap();
            let bytes = encode::encode(&image, &encoding(space)).unwrap();
            let out = dir.join(format!("out-{}.png", space.id()));
            std::fs::write(&out, &bytes).unwrap();
            let read = image::load_from_memory(&bytes).unwrap().to_rgb8();
            let at = |x: u32| read.get_pixel(x, 16).0.map(|v| v as i32);
            let tags = String::from_utf8(std::process::Command::new("exiftool").args(["-s", "-ProfileDescription", "-SRGBRendering"]).arg(&out).output().unwrap().stdout).unwrap();
            (at(16), at(48), tags)
        };
        let near = |got: [i32; 3], want: [i32; 3]| (0..3).all(|c| (got[c] - want[c]).abs() <= 1);
        let (own, srgb_red, tags) = written(ColorSpace::DisplayP3);
        assert!(near(own, [255, 0, 0]) && near(srgb_red, [234, 51, 35]), "Display P3: {own:?} {srgb_red:?}");
        assert!(tags.contains("Display P3"), "{tags}");
        // sRGB has one red for both. Adobe RGB shares sRGB's red primary and writes it at 219;
        // P3's red is outside it, and lands on its red axis further out.
        let (own, srgb_red, tags) = written(ColorSpace::Srgb);
        assert!(near(own, [255, 0, 0]) && near(srgb_red, [255, 0, 0]), "sRGB: {own:?} {srgb_red:?}");
        // (A PNG says sRGB with a chunk of its own rather than a profile.)
        assert!(tags.contains("sRGB") || tags.contains("SRGBRendering"), "{tags}");
        let (own, srgb_red, tags) = written(ColorSpace::AdobeRgb);
        assert!(near(own, [239, 0, 0]) && (srgb_red[0] - 219).abs() <= 1 && srgb_red[1] <= 2 && srgb_red[2] <= 1, "Adobe RGB: {own:?} {srgb_red:?}");
        assert!(tags.contains("Adobe RGB"), "{tags}");
        // ProPhoto holds both with room to spare: neither is at the edge.
        let (own, srgb_red, tags) = written(ColorSpace::ProPhoto);
        assert!(own[0] < 250 && own[1] > 5 && srgb_red[0] < own[0], "ProPhoto: {own:?} {srgb_red:?}");
        assert!(tags.contains("ROMM") || tags.contains("ProPhoto"), "{tags}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_follow_the_template() {
        let a = item("DSC_0412.ARW", 0);
        assert_eq!(file_stem("{name}", "", &a, 1), "DSC_0412");
        assert_eq!(file_stem("{text}-{seq}", "Iceland", &a, 7), "Iceland-0007");
        assert_eq!(file_stem("{date}-{name}", "", &a, 1), "20260921-DSC_0412");
        assert_eq!(file_stem("{title}", "", &item("x.jpg", 1), 1), "Glacier lagoon");
        assert_eq!(file_stem("{title}", "", &a, 1), "DSC_0412", "no title: the name");
        assert_eq!(file_stem("a/b:{name}", "", &a, 1), "a-b-DSC_0412");
    }

    #[test]
    fn planning_numbers_skips_or_overwrites() {
        let dir = temp("export-plan");
        std::fs::write(dir.join("DSC_0412.jpg"), b"x").unwrap();
        let items = [item("DSC_0412.ARW", 0), item("DSC_0412.NEF", 1), item("DSC_0413.ARW", 2)];
        let mut s = ExportSettings { folder: dir.clone(), ..Default::default() };
        let names = |plan: Vec<Option<PathBuf>>| -> Vec<Option<String>> {
            plan.into_iter().map(|p| p.map(|p| p.file_name().unwrap().to_string_lossy().into_owned())).collect()
        };
        assert_eq!(
            names(plan(&s, &items)),
            [Some("DSC_0412-1.jpg".into()), Some("DSC_0412-2.jpg".into()), Some("DSC_0413.jpg".into())]
        );
        s.existing = Existing::Skip;
        assert_eq!(names(plan(&s, &items)), [None, None, Some("DSC_0413.jpg".into())]);
        s.existing = Existing::Overwrite;
        assert_eq!(
            names(plan(&s, &items)),
            [Some("DSC_0412.jpg".into()), Some("DSC_0412-1.jpg".into()), Some("DSC_0413.jpg".into())]
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn settings_and_presets_round_trip() {
        let dir = temp("export-presets");
        let path = dir.join("export-presets.json");
        let mut presets = Presets::load(&path);
        assert_eq!(presets, Presets::default());
        let mut s = builtin_presets()[0].settings.clone();
        s.watermark = Watermark::Text("© Sanjee".into());
        s.after = After::ShowInFileManager;
        s.resize = Some(Resize::Dimensions(1600, 1200));
        s.framing = Framing {
            ratio: Ratio::Portrait,
            blur: true,
            border: crate::imaging::annotation::frame::Trim {
                width: 8,
                colour: crate::imaging::annotation::frame::Colour([32, 54, 78]),
            },
            ..Framing::default()
        };
        assert_eq!(ExportSettings::from_json(&json!({})).framing, Framing::default());
        assert_eq!(ExportSettings::from_json(&s.to_json()), s);
        assert_eq!(presets.put("Web 2048", s.clone()), "Web 2048 (copy)");
        assert_eq!(presets.put("Mine", s.clone()), "Mine");
        presets.put("Mine", ExportSettings { quality: 50, ..s.clone() });
        presets.previous = Some(s.clone());
        presets.save(&path).unwrap();
        let back = Presets::load(&path);
        assert_eq!(back, presets);
        assert_eq!(back.user.len(), 2);
        assert_eq!(back.user[1].settings.quality, 50);
        assert_eq!(back.all().len(), builtin_presets().len() + 2);
        std::fs::remove_dir_all(dir).ok();
    }

    /// The sample photos through Web 2048: right names and sizes, sharpened sRGB JPEGs, and a
    /// cancelled run leaves nothing half-written.
    #[test]
    fn web_2048_exports_resized_jpegs() {
        let dir = temp("export-run");
        let settings = ExportSettings { folder: dir.clone(), template: "{text}-{seq}".into(), custom_text: "Trip".into(), ..builtin_presets()[0].settings.clone() };
        let items: Vec<Item> = (0..3).map(|i| item(&format!("DSC_04{}.ARW", 12 + i), i)).collect();
        let progress = Progress::default();
        let report = run(&settings, &items, &progress);
        assert_eq!((report.written.len(), report.failed.len(), report.cancelled), (3, 0, false), "{:?}", report.failed);
        assert_eq!(progress.fraction(), 1.0);
        let out = dir.join("Web 2048");
        for n in 1..=3 {
            let (w, h) = image::image_dimensions(out.join(format!("Trip-{n:04}.jpg"))).unwrap();
            assert_eq!(w.max(h), 2048);
        }
        let cancelled = Progress::default();
        cancelled.cancel.store(true, Ordering::Relaxed);
        let report = run(&ExportSettings { custom_text: "Other".into(), ..settings }, &items, &cancelled);
        assert!(report.cancelled && report.written.is_empty());
        let names: Vec<String> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 3, "{names:?}");
        std::fs::remove_dir_all(dir).ok();
    }

    /// Settings kept for an export into a folder, used where files are handed back: what
    /// can't apply there goes back to its default, a file type that isn't taken becomes
    /// JPEG, and everything else stays.
    #[test]
    fn settings_fall_back_to_what_can_be_handed_back() {
        let presets = builtin_presets();
        let print = presets[3].settings.clone().handed_back();
        assert_eq!((print.file_type, print.color_space, print.subfolder.as_str()), (FileType::Jpeg, ColorSpace::AdobeRgb, ""));
        assert_eq!(presets[4].settings.clone().handed_back().file_type, FileType::Jpeg);
        let kept = ExportSettings {
            file_type: FileType::Png,
            sixteen_bit: true,
            existing: Existing::Skip,
            metadata: MetadataScope::CopyrightOnly,
            watermark: Watermark::Text("© Sanjee".into()),
            after: After::OpenIn,
            open_app: Some("/Applications/Preview.app".into()),
            ..presets[0].settings.clone()
        };
        let d = ExportSettings::default();
        let handed = ExportSettings {
            folder: d.folder,
            subfolder: String::new(),
            existing: Existing::Unique,
            metadata: MetadataScope::All,
            strip_location: false,
            watermark: Watermark::None,
            after: After::Nothing,
            open_app: None,
            ..kept.clone()
        };
        assert_eq!(kept.clone().handed_back(), handed);
        assert_eq!((handed.file_type, handed.sixteen_bit, handed.resize), (FileType::Png, true, Some(Resize::LongEdge(2048))));
        // Where there are files, settings are used as they are.
        assert_eq!(kept.clone().offered(), kept);
    }

    /// The sample photos handed back rather than written to a folder: one file at a time and
    /// in order, each under a name of its own, and the run ends at the first that isn't
    /// taken, or once it is cancelled.
    #[gpui::test]
    async fn photos_are_handed_back_one_at_a_time(cx: &mut gpui::TestAppContext) {
        use std::cell::{Cell, RefCell};
        let catalog = crate::catalog::Catalog::sample();
        let items: Vec<Item> = catalog.photos()[..3].iter().map(Item::of).collect();
        // One name for all three, so the plan has to tell them apart, and a folder that isn't
        // there, so nothing in it has a say.
        let settings = ExportSettings {
            folder: std::env::temp_dir().join(format!("laika-handed-back-{}", std::process::id())),
            template: "{text}".into(),
            custom_text: "Trip".into(),
            ..builtin_presets()[0].settings.clone().handed_back()
        };
        let executor = cx.executor();
        // Hand the photos to someone who gives these answers, one for each file offered: the
        // report, the files they took, how many they were offered and how far the progress got.
        let handed_to = async |answers: Vec<Result<(), NotTaken>>| {
            let (progress, taken, offered) = (Arc::new(Progress::default()), RefCell::new(Vec::new()), Cell::new(0));
            let mut answers = answers.into_iter();
            let report = hand_back(&settings, &items, &progress, &executor, async |name: &str, bytes: &[u8]| {
                offered.set(offered.get() + 1);
                let answer = answers.next().expect("an answer for each file offered");
                if answer.is_ok() {
                    taken.borrow_mut().push((name.to_string(), bytes.to_vec()));
                }
                answer
            })
            .await;
            (report, taken.into_inner(), offered.get(), progress.done.load(Ordering::Relaxed))
        };

        let (report, taken, offered, done) = handed_to(vec![Ok(()), Ok(()), Ok(())]).await;
        assert_eq!((report.written.len(), report.failed.len(), report.cancelled, &report.stopped), (3, 0, false, &None), "{:?}", report.failed);
        assert_eq!((offered, done), (3, 3));
        let names: Vec<&str> = taken.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["Trip.jpg", "Trip-1.jpg", "Trip-2.jpg"]);
        for (name, bytes) in &taken {
            let image = image::load_from_memory(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!((image.width(), image.height()), (2048, 1365), "{name}");
        }
        // Each file is a different photo.
        assert!(taken[0].1 != taken[1].1 && taken[1].1 != taken[2].1 && taken[0].1 != taken[2].1);

        // No to the second: the first is saved, and the third is never made or offered.
        let (report, taken, offered, done) = handed_to(vec![Ok(()), Err(NotTaken::Declined), Ok(())]).await;
        assert_eq!((report.written.len(), report.stopped, report.cancelled), (1, Some(NotTaken::Declined), false));
        assert_eq!((taken.len(), offered, done), (1, 2, 1));
        assert_eq!(taken[0].0, "Trip.jpg");

        // Files can't be handed over at all: the run ends with the sentence saying why.
        let why = "Files can't be saved from this view.";
        let (report, taken, offered, _) = handed_to(vec![Err(NotTaken::Refused(why.into()))]).await;
        assert_eq!((report.written.len(), report.stopped, report.failed.len()), (0, Some(NotTaken::Refused(why.into())), 0));
        assert_eq!((taken.len(), offered), (0, 1));

        // Cancel, pressed while the first file is on offer: that file is kept, and no other
        // is made.
        let progress = Arc::new(Progress::default());
        let offered = Cell::new(0);
        let report = hand_back(&settings, &items, &progress, &executor, async |_: &str, _: &[u8]| {
            offered.set(offered.get() + 1);
            progress.cancel.store(true, Ordering::Relaxed);
            Ok(())
        })
        .await;
        assert_eq!((report.written.len(), report.cancelled, report.stopped, offered.get()), (1, true, None, 1));
    }

    /// A crop carries through: a photo cropped to its top-left quarter exports at half the
    /// width and height of the uncropped one.
    #[test]
    fn crops_export_at_their_size() {
        let dir = temp("export-crop");
        let settings = ExportSettings { folder: dir.clone(), ..builtin_presets()[2].settings.clone() };
        let mut cropped = item("crop.ARW", 0);
        cropped.settings.crop = crate::imaging::Crop { left: 0.0, top: 0.0, right: 0.5, bottom: 0.5, angle: 0.0 };
        let report = run(&settings, &[item("full.ARW", 0), cropped], &Progress::default());
        assert_eq!(report.written.len(), 2, "{:?}", report.failed);
        let full = image::image_dimensions(&report.written[0]).unwrap();
        let crop = image::image_dimensions(&report.written[1]).unwrap();
        assert_eq!((crop.0 * 2, crop.1 * 2), full);
        std::fs::remove_dir_all(dir).ok();
    }

    /// The backlog's check for masks (L26), part 3, end to end: a photo with a radial, a
    /// linear and a brushed mask is exported at full size with each mask where the preview
    /// shows it, as shot and with a crop, a straighten angle and a lens and perspective warp.
    /// The tolerance: brought down to the preview's size, the export is on average at most
    /// 0.2 of a level (of 255) further from the preview than the same photo without masks
    /// is, and at most 0.3% more of its pixels are over 8 levels off in some channel. (The
    /// sample photo's own grain differs between the two sizes, which is why the unmasked
    /// photo is the measure.) Masks a twentieth of the frame out of place fail both.
    #[test]
    fn a_masked_photo_exports_with_its_masks_where_the_preview_shows_them() {
        use crate::imaging::develop::tests::{apart, busy_masks};
        use crate::imaging::develop::Developed16;
        use crate::imaging::masks::{MaskSet, Masks, Shape};
        use crate::imaging::{Crop, Param, develop};
        let export_settings = ExportSettings { folder: std::env::temp_dir(), resize: None, sharpen: None, ..ExportSettings::default() };
        let full = |settings: Settings| {
            let image = render(&Item { settings, ..item("masked.jpg", 2) }, &export_settings, &AtomicBool::new(false)).unwrap();
            Developed16 { width: image.width(), height: image.height(), rgb: image.into_raw() }
        };
        // The preview as the app makes it: the photo loaded at 1800 pixels.
        let small = Prepared::new(Arc::new(load_source(&Origin::Sample(2), Some(1800)).unwrap()));
        let with = |mut settings: Settings, masks: Masks| {
            settings.masks = MaskSet::of(masks);
            settings
        };
        let mut moved = busy_masks();
        for mask in &mut moved.masks {
            for component in &mut mask.components {
                match &mut component.shape {
                    Shape::Linear { from, to } => (from[1], to[1]) = (from[1] + 0.05, to[1] + 0.05),
                    Shape::Radial { centre, .. } => centre[0] += 0.05,
                    Shape::Brush { strokes } => {
                        for stroke in strokes {
                            for dab in &mut Arc::make_mut(stroke).dabs {
                                dab.y += 0.05;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut cropped = Settings::default().with(&[(Param::Exposure, 0.2), (Param::LensDistortion, 25.0), (Param::PerspVertical, 20.0)]);
        cropped.crop = Crop { left: 0.08, top: 0.1, right: 0.9, bottom: 0.88, angle: 5.0 };
        for (name, geometry) in [("as shot", Settings::default()), ("warped, cropped and straightened", cropped)] {
            let masked = with(geometry, busy_masks());
            let export = full(masked);
            if name == "as shot" {
                assert_eq!((export.width, export.height), (crate::imaging::scene::FULL_WIDTH, crate::imaging::scene::FULL_WIDTH * 2 / 3));
            }
            let preview = develop(&small, &masked, SAMPLE_WHITE);
            let (mean, far) = apart(&export, &preview, 8.0);
            let (plain_mean, plain_far) = apart(&full(geometry), &develop(&small, &geometry, SAMPLE_WHITE), 8.0);
            println!("{name}: masked {mean:.3} levels, {:.3}% far; unmasked {plain_mean:.3} levels, {:.3}% far", far * 100.0, plain_far * 100.0);
            assert!(mean < plain_mean + 0.2, "{name}: {mean} levels apart ({plain_mean} without masks)");
            assert!(far < plain_far + 0.003, "{name}: {far} of the pixels far apart ({plain_far} without masks)");
            let (moved_mean, moved_far) = apart(&full(with(geometry, moved.clone())), &preview, 8.0);
            assert!(moved_mean > mean + 1.0 && moved_far > far + 0.03, "{name}: masks a twentieth out pass too ({moved_mean} levels, {moved_far} far)");
        }
    }

    /// Found things and ranges (L27), end to end: a photo with a found map, a brightness
    /// range, a colour range and a depth range is exported at full size with each where
    /// the preview shows it, as shot and warped, cropped and straightened. The tolerance:
    /// brought down to the preview's size, the export is on average at most 0.25 of a level
    /// (of 255) further from the preview than the same photo without masks is, and at most
    /// 0.5% more of its pixels are over 8 levels off in some channel (a pixel at the very
    /// end of a range can fall either side of it, depending on the size the photo is read
    /// at). Masks a little out fail both.
    #[test]
    fn found_things_and_ranges_export_where_the_preview_shows_them() {
        use crate::imaging::develop::Developed16;
        use crate::imaging::develop::tests::{a_little_out, apart, colour_at, found_and_ranges};
        use crate::imaging::masks::{MaskSet, Masks};
        use crate::imaging::{Crop, Param, develop};
        let export_settings = ExportSettings { folder: std::env::temp_dir(), resize: None, sharpen: None, ..ExportSettings::default() };
        let full = |settings: Settings| {
            let image = render(&Item { settings, ..item("found.jpg", 2) }, &export_settings, &AtomicBool::new(false)).unwrap();
            Developed16 { width: image.width(), height: image.height(), rgb: image.into_raw() }
        };
        let small = Prepared::new(Arc::new(load_source(&Origin::Sample(2), Some(1800)).unwrap()));
        let with = |mut settings: Settings, masks: Masks| {
            settings.masks = MaskSet::of(masks);
            settings
        };
        let masks = found_and_ranges(colour_at(&small.source, 0.7, 0.3));
        let mut warped = Settings::default().with(&[(Param::Exposure, 0.2), (Param::LensDistortion, 25.0), (Param::PerspVertical, 20.0)]);
        warped.crop = Crop { left: 0.08, top: 0.1, right: 0.9, bottom: 0.88, angle: 5.0 };
        for (name, geometry) in [("as shot", Settings::default()), ("warped, cropped and straightened", warped)] {
            let masked = with(geometry, masks.clone());
            let preview = develop(&small, &masked, SAMPLE_WHITE);
            let (mean, far) = apart(&full(masked), &preview, 8.0);
            let plain_preview = develop(&small, &geometry, SAMPLE_WHITE);
            let (plain_mean, plain_far) = apart(&full(geometry), &plain_preview, 8.0);
            println!("{name}: masked {mean:.3} levels, {:.3}% far; unmasked {plain_mean:.3} levels, {:.3}% far", far * 100.0, plain_far * 100.0);
            assert!(mean < plain_mean + 0.25, "{name}: {mean} levels apart ({plain_mean} without masks)");
            assert!(far < plain_far + 0.005, "{name}: {far} of the pixels far apart ({plain_far} without masks)");
            let changed = preview.bgra.chunks_exact(4).zip(plain_preview.bgra.chunks_exact(4)).filter(|(a, b)| (0..3).any(|c| (a[c] as i32 - b[c] as i32).abs() > 8)).count();
            assert!(changed > (preview.width * preview.height) as usize / 3, "{name}: the masks change {changed} pixels");
            let (wrong_mean, wrong_far) = apart(&full(with(geometry, a_little_out(&masks))), &preview, 8.0);
            assert!(wrong_mean > mean + 0.5 && wrong_far > far + 0.03, "{name}: masks a little out pass too ({wrong_mean} levels, {wrong_far} far)");
        }
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[test]
fn private_place_original_export_cannot_leak_coordinates_or_iptc_location() {
    use crate::geo::{Gps, Location, Provenance};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("original.jpg");
    let at = Gps::new(38.71, -9.15).unwrap();
    let mut details = crate::photo_metadata::Values::default();
    details.insert(crate::photo_metadata::Field::City, "Lisbon".into());
    let image = image::ImageBuffer::from_pixel(32, 24, image::Rgb([14_000_u16, 30_000, 42_000]));
    let encoding = Encoding {
        format: Format::Jpeg, quality: 0.9, lossless: false, sixteen_bit: false, space: ColorSpace::Srgb, source: None,
        metadata: MetadataOptions { scope: MetadataScope::All, strip_location: false, strip_personal: false },
        fields: CatalogFields { location: Some(Location { gps: Some(at), source: Provenance::User }), details, ..Default::default() },
    };
    let original = encode::encode(&image, &encoding).unwrap();
    assert!(crate::imaging::exif::read(&original).and_then(|shot| shot.gps).is_some());
    std::fs::write(&path, original).unwrap();
    let mut catalog = crate::catalog::Catalog::sample();
    let photo = catalog.photo_mut(0);
    photo.origin = Origin::File { path };
    photo.exif.location = Some((at.lat, at.lon));
    photo.details = encoding.fields.details;
    catalog.saved_places.push(crate::places::SavedPlace { name: "Home".into(), at, private: true, radius: 1.0 });
    let item = Item::from_catalog(&catalog, 0);
    let settings = ExportSettings { folder: temp.path().join("out"), file_type: FileType::Original,
        metadata: MetadataScope::All, strip_location: false, ..Default::default() };
    let report = run(&settings, &[item], &Progress::default());
    assert_eq!(report.private_locations_stripped, 1, "{report:?}");
    let path = &report.written[0];
    let reader = exif::Reader::new().read_from_container(&mut std::io::BufReader::new(std::fs::File::open(path).unwrap())).unwrap();
    assert!(reader.fields().all(|value| value.tag.context() != exif::Context::Gps));
    let packet = crate::metadata::read_packet(path).unwrap();
    assert!(crate::photo_metadata::Values::read_details(&packet).get(crate::photo_metadata::Field::City).is_none());
}
