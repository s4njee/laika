//! One declaration supplies storage, validation, typed access and UI metadata for each setting.

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::PathBuf;

use super::{Appearance, DisplayPreference, LaunchCatalog, value::Stored};
use crate::app::{LibraryView, Sort};
use crate::develop_defaults::{DevelopDefaults, FineDrag, OverlayColor, ZoomTarget};
use crate::export::DragPhotoAs;
use crate::imaging::retouch::Fill;
use crate::imaging::merge::Projection;
use crate::{before_after::Mode as ComparisonMode, crop::Guides};
use crate::metadata_policy::{KeywordStyle, Placement};
use crate::library_behavior::{Advance, DayBoundary, DeleteConfirmation, OpenPhoto};
use crate::appearance::{AccessMode, Accent, Density, GridCells, InfoField, Surround};
use crate::region::{Altitude, DateOrder, Distance, TimeFormat, UiLanguage, WeekStart, Welcome};
use crate::{
    external::Options, host::Platform, ingest::Naming, photo_metadata::Presets,
    save::BackupSchedule,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    App,
    Catalog,
    Workspace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    General,
    Files,
    Appearance,
    Library,
    Develop,
    Performance,
    Storage,
    Import,
    Export,
    Metadata,
    Display,
    Privacy,
    Models,
    Advanced,
    Keyboard,
    ThisCatalog,
    Internal,
}

impl Section {
    pub(crate) const VISIBLE: [Self; 16] = [
        Self::General,
        Self::Files,
        Self::Appearance,
        Self::Library,
        Self::Develop,
        Self::Performance,
        Self::Storage,
        Self::Import,
        Self::Export,
        Self::Metadata,
        Self::Display,
        Self::Privacy,
        Self::Models,
        Self::Advanced,
        Self::Keyboard,
        Self::ThisCatalog,
    ];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Files => "files",
            Self::Appearance => "appearance",
            Self::Library => "library",
            Self::Develop => "develop",
            Self::Performance => "performance",
            Self::Storage => "storage",
            Self::Import => "import",
            Self::Export => "export",
            Self::Metadata => "metadata",
            Self::Display => "display",
            Self::Privacy => "privacy",
            Self::Models => "models",
            Self::Advanced => "advanced",
            Self::Keyboard => "keyboard",
            Self::ThisCatalog => "this-catalog",
            Self::Internal => "internal",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Files => "Files",
            Self::Appearance => "Appearance",
            Self::Library => "Library",
            Self::Develop => "Develop",
            Self::Performance => "Performance",
            Self::Storage => "Storage",
            Self::Import => "Import",
            Self::Export => "Export",
            Self::Metadata => "Metadata",
            Self::Display => "Display",
            Self::Privacy => "Privacy",
            Self::Models => "Models",
            Self::Advanced => "Advanced",
            Self::Keyboard => "Keyboard",
            Self::ThisCatalog => "This Catalog",
            Self::Internal => "Internal",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WindowState {
    pub width: u32,
    pub height: u32,
    pub section: Section,
}

impl WindowState {
    pub(crate) const MIN_WIDTH: u32 = 620;
    pub(crate) const MIN_HEIGHT: u32 = 440;

    pub(crate) fn new(width: u32, height: u32, section: Section) -> Self {
        Self {
            width: width.clamp(Self::MIN_WIDTH, 8192),
            height: height.clamp(Self::MIN_HEIGHT, 8192),
            section,
        }
    }
}

impl Default for WindowState {
    fn default() -> Self {
        Self::new(845, 650, Section::General)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Apply {
    Live,
    Restart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Switch,
    Unsigned {
        min: u64,
        max: u64,
    },
    Decimal { min: u64, max: u64 },
    Choice(&'static [&'static str]),
    Path,
    Paths,
    Text,
    TileUrl,
    Object {
        fields: &'static [&'static str],
        choices: &'static [&'static str],
    },
    Presets,
    LabelNames,
    ShortcutSets,
    EditorPresets,
    InfoLines,
    DevelopDefaults,
    MonitorPreferences,
}

impl Kind {
    pub(crate) fn expected(self) -> String {
        match self {
            Self::Unsigned { min, max } => format!("a whole number from {min} to {max}"),
            Self::Decimal { min, max } => format!("a number from {min} to {max}"),
            Self::MonitorPreferences => "display overrides keyed by stable monitor identifiers".into(),
            Self::DevelopDefaults => "a global Develop recipe and non-overlapping camera rules".into(),
            Self::InfoLines => "three metadata fields".into(),
            Self::Choice(ids) => format!("one of {}", ids.join(", ")),
            Self::Switch => "on or off".into(),
            Self::Path => "a path".into(),
            Self::Paths => "a list of paths".into(),
            Self::Text => "text".into(),
            Self::TileUrl => "an HTTPS URL template with {z}, {x} and {y}".into(),
            Self::Object { .. } => "a valid set of options".into(),
            Self::Presets => "a collection of named metadata presets".into(),
            Self::LabelNames => "five distinct label names".into(),
            Self::EditorPresets => "a list of distinct external editor presets".into(),
            Self::ShortcutSets => "a collection of valid shortcut sets".into(),
        }
    }
}

pub(crate) struct Definition {
    pub id: &'static str,
    pub kind: Kind,
    pub optional: bool,
    pub scope: Scope,
    pub section: Section,
    pub label: &'static str,
    pub help: &'static str,
    pub keywords: &'static [&'static str],
    pub platforms: &'static [Platform],
    pub apply: Apply,
    pub default_json: fn() -> Value,
    pub(super) legacy: &'static str,
    pub(super) read: fn(&Prefs) -> Value,
    pub(super) decode: fn(&mut Prefs, &Value) -> bool,
}

impl Definition {
    /// Default-off app switches in this namespace appear under Advanced → Experiments.
    pub(crate) fn experiment(&self) -> bool {
        self.id.starts_with("experiments.")
    }
    pub(crate) fn json(&self, prefs: &Prefs) -> Value {
        (self.read)(prefs)
    }

    pub(crate) fn set_json(&'static self, prefs: &mut Prefs, value: &Value) -> bool {
        let valid = (self.decode)(prefs, value);
        if valid { prefs.edited.insert(self.id); }
        valid
    }

    pub(crate) fn changed(&self, prefs: &Prefs) -> bool {
        (self.read)(prefs) != (self.default_json)()
    }

    pub(crate) fn number(&self, prefs: &Prefs) -> Option<u64> {
        (self.read)(prefs).as_u64()
    }

    pub(crate) fn numeric(&self, prefs: &Prefs) -> Option<f64> {
        (self.read)(prefs).as_f64()
    }

    pub(crate) fn set_numeric(&'static self, prefs: &mut Prefs, value: f64) {
        if matches!(self.kind, Kind::Unsigned { .. }) {
            self.set_number(prefs, value.round() as u64);
        } else if (self.decode)(prefs, &serde_json::json!(value)) {
            prefs.edited.insert(self.id);
        }
    }

    pub(crate) fn checked(&self, prefs: &Prefs) -> Option<bool> {
        (self.read)(prefs).as_bool()
    }

    pub(crate) fn set_number(&'static self, prefs: &mut Prefs, value: u64) {
        if (self.decode)(prefs, &serde_json::json!(value)) {
            prefs.edited.insert(self.id);
        }
    }

    pub(crate) fn set_checked(&'static self, prefs: &mut Prefs, value: bool) {
        if (self.decode)(prefs, &serde_json::json!(value)) {
            prefs.edited.insert(self.id);
        }
    }

    pub(crate) fn available(&self) -> bool {
        Platform::CURRENT.is_some_and(|platform| self.platforms.contains(&platform))
    }
}

pub(crate) struct Setting<T> {
    pub definition: &'static Definition,
    default: fn() -> T,
    read: fn(&Values) -> &T,
    write: fn(&mut Values) -> &mut T,
    pub(super) decode: fn(&Value) -> Option<T>,
    pub(super) encode: fn(&T) -> Value,
}

impl<T> Setting<T> {
    pub(crate) fn default_value(&self) -> T {
        (self.default)()
    }

    pub(crate) fn accepts(&self, value: &T) -> bool {
        (self.decode)(&(self.encode)(value)).is_some()
    }
}

macro_rules! registry {
    ($(
        $(#[$attribute:meta])*
        $key:ident $field:ident : $ty:ty = $default:expr;
        $id:literal, $legacy:literal, $kind:expr;
        $scope:ident, $section:ident, $platforms:ident, $apply:ident;
        $label:literal, $help:literal, [$($keyword:literal),+ $(,)?];
    )+) => {
        #[derive(Clone, Debug, PartialEq)]
        struct Values { $($(#[$attribute])* $field: $ty,)+ }

        impl Default for Values {
            fn default() -> Self {
                Self { $($(#[$attribute])* $field: $key.default_value(),)+ }
            }
        }

        $(
            $(#[$attribute])*
            pub(crate) static $key: Setting<$ty> = Setting {
                definition: &Definition {
                    id: $id,
                    legacy: $legacy,
                    kind: $kind,
                    optional: <$ty as Stored>::OPTIONAL,
                    scope: Scope::$scope,
                    section: Section::$section,
                    label: $label,
                    help: $help,
                    keywords: &[$($keyword),+],
                    platforms: Platform::$platforms,
                    apply: Apply::$apply,
                    default_json: || <$ty as Stored>::encode(&$default),
                    read: |prefs| prefs.values.$field.encode(),
                    decode: |prefs, raw| {
                        let Some(value) = <$ty as Stored>::decode(raw, $kind) else { return false };
                        prefs.values.$field = value;
                        true
                    },
                },
                default: || $default,
                read: |values| &values.$field,
                write: |values| &mut values.$field,
                decode: |raw| <$ty as Stored>::decode(raw, $kind),
                encode: <$ty as Stored>::encode,
            };
        )+

        pub(crate) static REGISTRY: &[&Definition] = &[$($(#[$attribute])* $key.definition,)+];
    };
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Prefs {
    values: Values,
    pub(super) edited: BTreeSet<&'static str>,
}

impl PartialEq for Prefs {
    fn eq(&self, other: &Self) -> bool {
        self.values == other.values
    }
}

impl Prefs {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn clear_edits(&mut self) {
        self.edited.clear();
    }

    pub(crate) fn get<T>(&self, key: &Setting<T>) -> &T {
        (key.read)(&self.values)
    }

    pub(crate) fn value<T: Copy>(&self, key: &Setting<T>) -> T {
        *self.get(key)
    }

    pub(crate) fn set<T>(&mut self, key: &Setting<T>, value: T) {
        *self.edit(key) = value;
    }

    pub(crate) fn edit<T>(&mut self, key: &Setting<T>) -> &mut T {
        self.edited.insert(key.definition.id);
        (key.write)(&mut self.values)
    }
}

use Kind::{Choice, Object, Path, Paths, Switch, Text, TileUrl, Unsigned};
registry! {
    CATALOG catalog: Option<PathBuf> = None;
    "session.catalog", "/catalog", Path;
    App, Internal, DESKTOP, Restart;
    "Last opened catalog", "Remember the last successfully opened catalog.", ["database", "startup"];

    LAUNCH_CATALOG launch_catalog: LaunchCatalog = LaunchCatalog::LastUsed;
    "general.launch_catalog", "/launch_catalog", Object { fields: &["mode", "path"], choices: &["last_used", "default", "specific"] };
    App, General, DESKTOP, Restart;
    "Catalog at launch", "Choose which catalog Laika opens on its next launch.", ["startup", "database"];

    LAUNCH_GRID launch_grid: bool = false;
    "general.launch_grid", "/launch_grid", Switch;
    App, General, MAC_LINUX, Restart;
    "Always open Grid", "Start in Library Grid instead of restoring the last workspace view.", ["startup", "last view"];

    OPEN_SECOND_WINDOW open_second_window: bool = false;
    "general.open_second_window", "/open_second_window", Switch;
    App, General, MAC_LINUX, Restart;
    "Open the second window at launch", "Open a photo window when another display is connected.", ["startup", "monitor", "dual display"];

    DEFAULT_SECOND_WINDOW_MODE default_second_window_mode: String = "loupe".into();
    "general.second_window_mode", "/second_window_mode", Choice(&["loupe", "grid", "compare", "survey"]);
    App, General, MAC_LINUX, Live;
    "Default second window view", "Choose the view for catalogs that have no saved second window view.", ["monitor", "loupe", "dual display"];

    LAUNCH_WELCOME launch_welcome: Welcome = Welcome::Empty;
    "general.welcome", "/launch_welcome", Choice(Welcome::IDS);
    App, General, MAC_LINUX, Restart;
    "Show Welcome", "Choose when Laika presents the Welcome screen.", ["startup", "welcome"];

    REOPEN_DEVELOP reopen_develop: bool = true;
    "general.reopen_develop", "/reopen_develop", Switch;
    App, General, MAC_LINUX, Restart;
    "Reopen the last Develop photo", "Restore the selected photo when Laika returns to Develop at launch.", ["startup", "restore", "selection"];

    UI_LANGUAGE ui_language: UiLanguage = UiLanguage::System;
    "general.language", "/language", Choice(UiLanguage::IDS);
    App, General, MAC_LINUX, Live;
    "Language", "Choose the language used in Laika’s interface.", ["english", "locale", "spelling"];

    DATE_ORDER date_order: DateOrder = DateOrder::System;
    "general.date_order", "/date_order", Choice(DateOrder::IDS);
    App, General, MAC_LINUX, Live;
    "Date order", "Order of the day, month and year in Timeline, metadata and export filenames.", ["region", "locale", "date", "export"];

    TIME_FORMAT time_format: TimeFormat = TimeFormat::System;
    "general.time_format", "/time_format", Choice(TimeFormat::IDS);
    App, General, MAC_LINUX, Live;
    "Time format", "Display capture times using a 12-hour or 24-hour clock.", ["region", "locale", "clock"];

    WEEK_START week_start: WeekStart = WeekStart::System;
    "general.week_start", "/week_start", Choice(WeekStart::IDS);
    App, General, MAC_LINUX, Live;
    "First day of the week", "Choose the first column of the Timeline calendar.", ["region", "locale", "monday", "sunday"];

    DISTANCE_UNITS distance_units: Distance = Distance::System;
    "general.distance_units", "/distance_units", Choice(Distance::IDS);
    App, General, MAC_LINUX, Live;
    "Distance units", "Choose the units shown on the Map scale.", ["region", "metric", "imperial"];

    ALTITUDE_UNITS altitude_units: Altitude = Altitude::System;
    "general.altitude_units", "/altitude_units", Choice(Altitude::IDS);
    App, General, MAC_LINUX, Live;
    "Altitude units", "Choose the units shown for GPS altitude.", ["region", "metric", "feet", "elevation"];

    RECENT recent: Vec<PathBuf> = Vec::new();
    "session.recent_catalogs", "/recent", Paths;
    App, Internal, DESKTOP, Live;
    "Recent catalogs", "Remember recently opened catalogs for the Catalogs list.", ["history", "database"];

    EDITOR editor: Option<PathBuf> = None;
    "files.external_editor", "/editor", Path;
    App, Files, DESKTOP, Live;
    "Default external editor", "Choose the app offered first when you use Edit In.", ["edit in", "external"];

    EDITORS editors: Vec<PathBuf> = Vec::new();
    "files.external_editors", "/external_editors", Paths;
    App, Files, MAC_LINUX, Live;
    "External editors", "Save additional applications or commands in the Edit In list.", ["edit in", "applications", "programs"];

    SETTINGS_WINDOW settings_window: WindowState = WindowState::default();
    "session.settings_window", "/settings_window", Object { fields: &["width", "height", "section"], choices: &[] };
    App, Internal, MAC_LINUX, Live;
    "Settings window layout", "Remember the window size and last Settings section.", ["window", "settings"];

    EDIT_OPTIONS edit_options: Option<Options> = None;
    "files.external_editor_options", "/edit_options", Object { fields: &["what", "sixteen_bit", "space"], choices: &["adjusted", "copy", "original"] };
    App, Files, MAC_LINUX, Live;
    "External editor handoff", "Remember how Edit In prepares and opens photos.", ["copy", "bit depth", "colour space"];

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    EDITOR_PRESETS editor_presets: Vec<crate::external::EditorPreset> = Vec::new();
    "files.editor_presets", "/external_editor_presets", Kind::EditorPresets;
    App, Files, MAC_LINUX, Live;
    "Edit In presets", "Save a separate file format and shortcut for each editor.", ["external editor", "photoshop", "application", "suffix", "stack", "bit depth", "resolution"];

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    FFMPEG_BINARY ffmpeg_binary: Option<PathBuf> = None;
    "files.ffmpeg", "/video/ffmpeg", Path;
    App, Files, MAC_LINUX, Live;
    "FFmpeg location", "Use the system FFmpeg or choose a local executable for video tools.", ["ffmpeg", "video", "codec", "binary"];

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    VIDEO_EXPORT_PRESET video_export_preset: String = "full-h264".into();
    "export.video_preset", "/video/export_preset", Choice(crate::video::Preset::IDS);
    App, Export, MAC_LINUX, Live;
    "Video export preset", "Choose the default size and codec for rendered clips.", ["video", "export", "codec", "size"];

    EXPORT_PRESET export_default_preset: Option<String> = None;
    "export.preset", "/export_defaults/preset", Text;
    Catalog, Export, MAC_LINUX, Live;
    "Export preset", "Start the Export dialog with this preset.", ["export", "output"];

    EXPORT_FOLDER export_default_folder: Option<PathBuf> = None;
    "export.folder", "/export_defaults/folder", Path;
    Catalog, Export, MAC_LINUX, Live;
    "Export folder", "Use this folder as the starting export destination.", ["export", "output"];

    EXPORT_AFTER export_default_after: Option<String> = None;
    "export.after", "/export_defaults/after", Choice(&["nothing", "finder", "open"]);
    Catalog, Export, MAC_LINUX, Live;
    "After exporting", "Set what happens after the files have been written.", ["export", "output"];

    EXPORT_AFTER_APP export_default_application: Option<PathBuf> = None;
    "export.application", "/export_defaults/application", Path;
    Catalog, Export, MAC_LINUX, Live;
    "After-export application", "Choose the application that opens the exported files.", ["export", "output"];

    EXPORT_WATERMARK export_default_watermark: Option<String> = None;
    "export.watermark", "/export_defaults/watermark", Choice(&["none", "text", "image"]);
    Catalog, Export, MAC_LINUX, Live;
    "Default watermark", "Use the preset’s watermark, turn it off, or apply default text or an image.", ["export", "output"];

    EXPORT_WATERMARK_TEXT export_default_watermark_text: Option<String> = None;
    "export.watermark_text", "/export_defaults/watermark_text", Text;
    Catalog, Export, MAC_LINUX, Live;
    "Watermark text", "Use this text when the default watermark is set to Text.", ["export", "output"];

    EXPORT_WATERMARK_IMAGE export_default_watermark_image: Option<PathBuf> = None;
    "export.watermark_image", "/export_defaults/watermark_image", Path;
    Catalog, Export, MAC_LINUX, Live;
    "Watermark image", "Use this image when the default watermark is set to Image.", ["export", "output"];

    SAVE_COPY_PRESET export_default_save_copy_preset: Option<String> = None;
    "export.save_copy_preset", "/export_defaults/save_copy_preset", Text;
    Catalog, Export, MAC_LINUX, Live;
    "Save a Copy preset", "Choose the rendering preset for Save a Copy.", ["export", "output"];

    SAVE_COPY_FORMAT export_save_copy_format: Option<String> = None;
    "export.save_copy_format", "/export_defaults/save_copy_format", Choice(&["jpeg", "png", "tiff", "webp", "avif", "jxl", "heic"]);
    Catalog, Export, MAC_LINUX, Live;
    "Save a Copy format", "Use this image format or follow the Save a Copy preset.", ["export", "output", "jpeg"];

    SAVE_COPY_QUALITY export_save_copy_quality: Option<u8> = None;
    "export.save_copy_quality", "/export_defaults/save_copy_quality", Unsigned { min: 0, max: 100 };
    Catalog, Export, MAC_LINUX, Live;
    "Save a Copy quality", "Set the quality for JPEG, WebP and AVIF copies or follow the preset.", ["export", "output", "compression"];

    SAVE_COPY_FOLDER export_save_copy_folder: Option<PathBuf> = None;
    "export.save_copy_folder", "/export_defaults/save_copy_folder", Path;
    Catalog, Export, MAC_LINUX, Live;
    "Save a Copy folder", "Start in this folder or beside the original photo when a folder is unset.", ["export", "output", "destination"];

    CLIPBOARD_PRESET export_default_clipboard_preset: Option<String> = None;
    "export.clipboard_preset", "/export_defaults/clipboard_preset", Text;
    Catalog, Export, MAC_LINUX, Live;
    "Clipboard and drag preset", "Choose the export preset that sets the size, format and colour space for copied photos and rendered drags.", ["export", "output", "clipboard", "drag"];

    DRAG_PHOTO export_drag_photo: DragPhotoAs = DragPhotoAs::Rendition;
    "export.drag_photo", "/export_defaults/drag_photo", Choice(DragPhotoAs::IDS);
    Catalog, Export, MAC_LINUX, Live;
    "Drag photo as", "Choose what a plain drag from the grid hands to another application.", ["export", "output", "drag"];

    DRAG_PHOTO_ALT export_drag_photo_alt: DragPhotoAs = DragPhotoAs::Original;
    "export.drag_photo_alt", "/export_defaults/drag_photo_alt", Choice(DragPhotoAs::IDS);
    Catalog, Export, MAC_LINUX, Live;
    "Drag photo with Option / Alt as", "Choose what a drag from the grid hands to another application while Option or Alt is held.", ["export", "output", "drag"];

    ALBUM_ENCODING_PRESET export_default_album_preset: Option<String> = None;
    "export.album_preset", "/export_defaults/album_preset", Text;
    Catalog, Export, MAC_LINUX, Live;
    "Album encoding preset", "Start new albums with this encoding preset.", ["export", "output"];

    PRINT_PAPER print_paper: String = "letter".into();
    "print.paper", "/print/paper", Choice(&["letter", "a4", "legal", "a3"]);
    Catalog, Export, DESKTOP, Live;
    "Default print paper", "Start new print layouts with this paper size.", ["print", "paper", "pdf"];

    PRINT_MARGIN print_margin: u8 = 12;
    "print.margin_mm", "/print/margin_mm", Unsigned { min: 0, max: 60 };
    Catalog, Export, DESKTOP, Live;
    "Default print margin (mm)", "Leave this much space on each edge of a new print layout.", ["print", "paper", "margin"];

    PRINT_SHARPEN print_sharpen: String = "none".into();
    "print.sharpen", "/print/sharpen", Choice(&["none", "matte", "glossy"]);
    Catalog, Export, DESKTOP, Live;
    "Default print sharpening", "Set sharpening for matte or glossy paper.", ["print", "sharpen"];

    PRINT_INHERIT_PROOF print_inherit_proof: bool = true;
    "print.inherit_proof", "/print/inherit_proof", Switch;
    Catalog, Internal, DESKTOP, Live;
    "Use soft-proof defaults for print", "Use the default proof profile and intent for a new print layout.", ["print", "icc"];

    PRINT_PROFILE print_profile: Option<PathBuf> = None;
    "print.profile", "/print/profile", Path;
    Catalog, Internal, DESKTOP, Live;
    "Default printer profile", "Use this ICC profile for a new print layout.", ["print", "icc"];

    PRINT_INTENT print_intent: crate::imaging::proof::Intent = crate::imaging::proof::Intent::default();
    "print.intent", "/print/intent", Choice(&["perceptual", "relative"]);
    Catalog, Internal, DESKTOP, Live;
    "Default print rendering intent", "Choose how a print maps colours to the printer.", ["print", "icc"];

    SLIDESHOW_DURATION slideshow_duration: u8 = 4;
    "slideshow.duration", "/slideshow/duration", Unsigned { min: 1, max: 60 };
    App, Internal, DESKTOP, Live;
    "Slideshow duration", "Show each slide for this many seconds.", ["slideshow", "timing"];

    SLIDESHOW_TRANSITION slideshow_transition: String = "fade".into();
    "slideshow.transition", "/slideshow/transition", Choice(&["cut", "fade"]);
    App, Internal, DESKTOP, Live;
    "Slideshow transition", "Cut or fade between slides.", ["slideshow", "transition"];

    SLIDESHOW_BACKGROUND slideshow_background: String = "black".into();
    "slideshow.background", "/slideshow/background", Choice(&["black", "gray", "white"]);
    App, Internal, DESKTOP, Live;
    "Slideshow background", "Choose the colour around the photo.", ["slideshow", "background"];

    SLIDESHOW_CAPTION slideshow_caption: String = "none".into();
    "slideshow.caption", "/slideshow/caption", Choice(&["none", "caption", "title", "filename", "date"]);
    App, Internal, DESKTOP, Live;
    "Slideshow caption", "Choose the catalog field shown under each photo.", ["slideshow", "caption"];

    SLIDESHOW_LOOP slideshow_loop: bool = false;
    "slideshow.loop", "/slideshow/loop", Switch;
    App, Internal, DESKTOP, Live;
    "Slideshow loop", "Return to the first slide after the last one.", ["slideshow", "loop"];

    DISPLAY display: DisplayPreference = DisplayPreference::System;
    "display.profile", "/display", Object { fields: &["mode", "path"], choices: &["system", "srgb", "profile"] };
    App, Display, MAC_LINUX, Live;
    "Display profile", "Use this default on displays without a specific profile choice.", ["monitor", "colour", "icc"];

    DISPLAY_OVERRIDES display_overrides: super::MonitorPreferences = Default::default();
    "display.display_overrides", "/colour/display_overrides", Kind::MonitorPreferences;
    App, Display, MAC_LINUX, Live;
    "Connected displays", "Choose a profile and HDR preference for each monitor.", ["monitor", "colour", "icc", "proof"];

    PROOF_DEFAULT_PROFILE proof_default_profile: Option<PathBuf> = None;
    "display.proof_default_profile", "/colour/proof_default_profile", Path;
    Catalog, Display, MAC_LINUX, Live;
    "Default proof profile", "Choose the output ICC profile used when starting a soft proof.", ["monitor", "colour", "icc", "proof"];

    PROOF_DEFAULT_INTENT proof_default_intent: crate::imaging::proof::Intent = crate::imaging::proof::Intent::default();
    "display.proof_default_intent", "/colour/proof_default_intent", Choice(&["perceptual", "relative"]);
    Catalog, Display, MAC_LINUX, Live;
    "Default rendering intent", "Choose how a new soft proof maps out-of-gamut colours.", ["monitor", "colour", "icc", "proof"];

    PROOF_DEFAULT_BPC proof_default_bpc: bool = true;
    "display.proof_default_bpc", "/colour/proof_default_bpc", Switch;
    Catalog, Display, MAC_LINUX, Live;
    "Default black-point compensation", "Map source black to the output’s black point for new soft proofs.", ["monitor", "colour", "icc", "proof"];

    GAMUT_WARNING_COLOR gamut_warning_color: OverlayColor = OverlayColor::Red;
    "display.gamut_warning_color", "/colour/gamut_warning_color", Choice(OverlayColor::IDS);
    App, Display, MAC_LINUX, Live;
    "Gamut warning colour", "Choose the colour used to mark pixels outside the proof gamut.", ["monitor", "colour", "icc", "proof"];

    EXPORT_COLOR_SPACE export_color_space: Option<crate::imaging::output::ColorSpace> = None;
    "display.export_color_space", "/colour/export_color_space", Choice(&["srgb", "p3", "adobe-rgb", "prophoto"]);
    Catalog, Display, MAC_LINUX, Live;
    "Default export colour space", "Override the starting export colour space. Use the export preset to inherit its setting.", ["monitor", "colour", "icc", "proof"];

    EDITOR_COLOR_SPACE editor_color_space: Option<crate::imaging::output::ColorSpace> = None;
    "display.editor_color_space", "/colour/editor_color_space", Choice(&["srgb", "p3", "adobe-rgb", "prophoto"]);
    App, Display, MAC_LINUX, Live;
    "Default Edit In colour space", "Set the starting colour space for one-off edits and new editor presets.", ["monitor", "colour", "icc", "proof"];

    BACKUP_SCHEDULE backup_schedule: Option<BackupSchedule> = None;
    "general.backup_schedule", "/backup_schedule", Choice(&["weekly", "daily", "quit", "never"]);
    Catalog, General, DESKTOP, Live;
    "Back up catalog", "Scheduled backups run when Laika quits.", ["backup", "schedule", "quit"];

    BACKUP_FOLDER backup_folder: Option<PathBuf> = None;
    "general.backup_folder", "/backup_folder", Path;
    Catalog, General, DESKTOP, Live;
    "Backup folder", "Choose where Laika saves catalog backups.", ["backup", "location", "directory"];

    BACKUPS_TO_KEEP backups_to_keep: usize = 10;
    "general.backups_to_keep", "/backups_to_keep", Unsigned { min: 1, max: 100 };
    Catalog, General, DESKTOP, Live;
    "Backups to keep", "Set how many backups to keep when using count-based retention.", ["backup", "retention", "count"];

    BACKUP_RETENTION backup_retention: String = "count".into();
    "general.backup_retention", "/backup_retention", Choice(&["count", "age"]);
    Catalog, General, MAC_LINUX, Live;
    "Backup retention", "Keep backups by count or by age in the current backup folder.", ["backup", "retention", "age"];

    BACKUP_KEEP_DAYS backup_keep_days: u32 = 30;
    "general.backup_keep_days", "/backup_keep_days", Unsigned { min: 1, max: 3650 };
    Catalog, General, MAC_LINUX, Live;
    "Days to keep backups", "Set how long backups are kept when using age-based retention.", ["backup", "retention", "days"];

    AUTO_WRITE_XMP auto_write_xmp: Option<bool> = None;
    "files.auto_write_xmp", "/auto_write_xmp", Switch;
    Catalog, Metadata, MAC_LINUX, Live;
    "Write XMP", "Write after catalog changes or use Save Metadata to Files.", ["metadata", "sidecar", "save"];

    XMP_DEVELOP xmp_develop: bool = true;
    "metadata.xmp_develop", "/xmp_develop", Switch;
    Catalog, Metadata, MAC_LINUX, Live;
    "Write Develop settings", "Include Develop settings when saving XMP.", ["metadata", "xmp"];

    XMP_RATINGS xmp_ratings: bool = true;
    "metadata.xmp_ratings", "/xmp_ratings", Switch;
    Catalog, Metadata, MAC_LINUX, Live;
    "Write ratings and colour labels", "Include star ratings and colour labels when saving XMP.", ["metadata", "xmp"];

    XMP_KEYWORDS xmp_keywords: bool = true;
    "metadata.xmp_keywords", "/xmp_keywords", Switch;
    Catalog, Metadata, MAC_LINUX, Live;
    "Write keywords", "Include keywords when saving XMP.", ["metadata", "xmp"];

    XMP_LOCATION xmp_location: bool = true;
    "metadata.xmp_location", "/xmp_location", Switch;
    Catalog, Metadata, MAC_LINUX, Live;
    "Write location", "Include GPS corrections and IPTC place names when saving metadata.", ["metadata", "xmp"];

    XMP_JPEG xmp_jpeg: Placement = Placement::Automatic;
    "metadata.xmp_jpeg", "/xmp_jpeg", Choice(Placement::IDS);
    Catalog, Metadata, MAC_LINUX, Live;
    "JPEG XMP storage", "Choose embedded metadata or a sidecar for JPEG files.", ["metadata", "xmp"];

    XMP_TIFF xmp_tiff: Placement = Placement::Automatic;
    "metadata.xmp_tiff", "/xmp_tiff", Choice(Placement::IDS);
    Catalog, Metadata, MAC_LINUX, Live;
    "TIFF XMP storage", "Choose embedded metadata or a sidecar for TIFF files.", ["metadata", "xmp"];

    XMP_PNG xmp_png: Placement = Placement::Automatic;
    "metadata.xmp_png", "/xmp_png", Choice(Placement::IDS);
    Catalog, Metadata, MAC_LINUX, Live;
    "PNG XMP storage", "Choose embedded metadata or a sidecar for PNG files.", ["metadata", "xmp"];

    XMP_DNG xmp_dng: Placement = Placement::Automatic;
    "metadata.xmp_dng", "/xmp_dng", Choice(Placement::IDS);
    Catalog, Metadata, MAC_LINUX, Live;
    "DNG XMP storage", "Choose embedded metadata or a sidecar for DNG files.", ["metadata", "xmp"];

    XMP_EMBED_CAPTURE xmp_embed_capture: bool = false;
    "metadata.xmp_embed_capture", "/xmp_embed_capture", Switch;
    Catalog, Metadata, MAC_LINUX, Live;
    "Embed capture-time corrections", "Write corrected capture time inside JPEG, TIFF, PNG and DNG originals. Proprietary RAW uses a sidecar.", ["metadata", "xmp"];

    XMP_READ_AUTO xmp_read_auto: bool = false;
    "metadata.xmp_read_auto", "/xmp_read_auto", Switch;
    Catalog, Metadata, MAC_LINUX, Live;
    "Read external metadata changes", "Read file-only changes automatically or ask before reading them.", ["metadata", "xmp"];

    XMP_KEYWORD_STYLE xmp_keyword_style: KeywordStyle = KeywordStyle::Leaf;
    "metadata.xmp_keyword_style", "/xmp_keyword_style", Choice(KeywordStyle::IDS);
    Catalog, Metadata, MAC_LINUX, Live;
    "Keyword hierarchy separator", "Choose how the portable keyword list renders paths. Lightroom paths retain their standard separator.", ["metadata", "xmp"];

    XMP_PARENT_KEYWORDS xmp_parent_keywords: bool = false;
    "metadata.xmp_parent_keywords", "/xmp_parent_keywords", Switch;
    Catalog, Metadata, MAC_LINUX, Live;
    "Include parent keywords", "Write ancestor keywords alongside their children in XMP and photo exports.", ["metadata", "xmp"];

    XMP_SYNONYMS xmp_synonyms: bool = false;
    "metadata.xmp_synonyms", "/xmp_synonyms", Switch;
    Catalog, Metadata, MAC_LINUX, Live;
    "Export keyword synonyms", "Include keyword synonyms in XMP and photo exports.", ["metadata", "xmp"];

    IMPORT_CREATOR import_creator: Option<String> = None;
    "metadata.import_creator", "/import_creator", Text;
    Catalog, Metadata, MAC_LINUX, Live;
    "Default creator on import", "Fill a missing creator during import.", ["metadata", "xmp"];

    IMPORT_COPYRIGHT import_copyright: Option<String> = None;
    "metadata.import_copyright", "/import_copyright", Text;
    Catalog, Metadata, MAC_LINUX, Live;
    "Default copyright on import", "Fill a missing copyright notice during import.", ["metadata", "xmp"];

    EXPORT_STRIP_LOCATION export_strip_location: Option<bool> = None;
    "metadata.export_strip_location", "/export_strip_location", Switch;
    Catalog, Metadata, MAC_LINUX, Live;
    "Export location default", "Strip location from every export, or keep it outside private places.", ["metadata", "xmp"];

    APPEARANCE appearance: Appearance = Appearance::System;
    "appearance.theme", "/appearance", Choice(&["system", "light", "dark", "editing"]);
    App, Appearance, MAC_LINUX, Live;
    "Theme", "Choose the light, dark, editing, or system appearance.", ["dark mode", "light mode"];

    UI_SCALE ui_scale: f64 = 100.0;
    "appearance.ui_scale", "/ui_scale", Kind::Decimal { min: 90, max: 150 };
    App, Appearance, MAC_LINUX, Live;
    "UI scale", "Resize interface text, spacing and controls.", ["zoom", "text size", "accessibility"];

    TEXT_SCALE text_scale: f64 = 100.0;
    "appearance.text_scale", "/text_scale", Kind::Decimal { min: 90, max: 150 };
    App, Appearance, MAC_LINUX, Live;
    "Text size", "Adjust text size independently of the interface scale.", ["font", "accessibility"];

    DENSITY density: Density = Density::Compact;
    "appearance.density", "/density", Choice(Density::IDS);
    App, Appearance, MAC_LINUX, Live;
    "Interface density", "Choose compact controls or the regular spacing and control sizes.", ["spacing", "layout"];

    ACCENT accent: Accent = Accent::Neutral;
    "appearance.accent", "/accent", Choice(Accent::IDS);
    App, Appearance, MAC_LINUX, Live;
    "Accent colour", "Set the colour used for active controls and focus.", ["color", "highlight"];

    REDUCE_MOTION reduce_motion: AccessMode = AccessMode::System;
    "appearance.reduce_motion", "/reduce_motion", Choice(AccessMode::IDS);
    App, Appearance, MAC_LINUX, Live;
    "Reduce motion", "Follow the desktop preference or set whether controls animate.", ["accessibility", "animation"];

    INCREASE_CONTRAST increase_contrast: AccessMode = AccessMode::System;
    "appearance.increase_contrast", "/increase_contrast", Choice(AccessMode::IDS);
    App, Appearance, MAC_LINUX, Live;
    "Increase contrast", "Follow the desktop preference or choose higher contrast.", ["accessibility", "visibility"];

    LOUPE_SURROUND loupe_surround: Surround = Surround::Dark;
    "appearance.loupe_surround", "/loupe_surround", Choice(Surround::GREYS);
    App, Appearance, MAC_LINUX, Live;
    "Library Loupe surround", "Set the background around the Library Loupe photo.", ["background", "grey"];

    DEVELOP_SURROUND develop_surround: Surround = Surround::Dark;
    "appearance.develop_surround", "/develop_surround", Choice(Surround::GREYS);
    App, Appearance, MAC_LINUX, Live;
    "Develop surround", "Set the background around the photo in Develop.", ["background", "grey"];

    PROOF_SURROUND proof_surround: Surround = Surround::Paper;
    "appearance.proof_surround", "/proof_surround", Choice(Surround::IDS);
    App, Appearance, MAC_LINUX, Live;
    "Soft proofing surround", "Set the background around the proofed photo, or use the simulated paper.", ["background", "print", "paper"];

    GRID_CELLS grid_cells: GridCells = GridCells::Compact;
    "appearance.grid_cells", "/grid_cells", Choice(GridCells::IDS);
    App, Appearance, MAC_LINUX, Live;
    "Grid cell layout", "Show compact thumbnails or a larger view of the whole photo.", ["thumbnail", "expanded"];

    GRID_NAME grid_name: bool = true;
    "appearance.grid_name", "/grid_name", Switch;
    App, Appearance, MAC_LINUX, Live;
    "Grid file name", "Show the file name under each Grid photo.", ["thumbnail", "filename"];

    GRID_RATING grid_rating: bool = true;
    "appearance.grid_rating", "/grid_rating", Switch;
    App, Appearance, MAC_LINUX, Live;
    "Grid ratings", "Show star ratings in Grid.", ["thumbnail", "stars"];

    GRID_LABEL grid_label: bool = true;
    "appearance.grid_label", "/grid_label", Switch;
    App, Appearance, MAC_LINUX, Live;
    "Grid colour labels", "Show colour-label dots in Grid.", ["thumbnail", "color"];

    GRID_FLAG grid_flag: bool = true;
    "appearance.grid_flag", "/grid_flag", Switch;
    App, Appearance, MAC_LINUX, Live;
    "Grid flags", "Show Pick and Reject badges in Grid.", ["thumbnail", "culling"];

    GRID_DIMENSIONS grid_dimensions: bool = false;
    "appearance.grid_dimensions", "/grid_dimensions", Switch;
    App, Appearance, MAC_LINUX, Live;
    "Grid dimensions", "Show pixel dimensions under Grid photos.", ["thumbnail", "size"];

    GRID_STACK grid_stack: bool = true;
    "appearance.grid_stack", "/grid_stack", Switch;
    App, Appearance, MAC_LINUX, Live;
    "Grid stack counts", "Show the number of photos in a stack on its cover.", ["thumbnail", "badge"];

    GRID_EDITED grid_edited: bool = false;
    "appearance.grid_edited", "/grid_edited", Switch;
    App, Appearance, MAC_LINUX, Live;
    "Grid edited badges", "Mark photos with adjustments in Grid.", ["thumbnail", "badge"];

    GRID_KEYWORDS grid_keywords: bool = false;
    "appearance.grid_keywords", "/grid_keywords", Switch;
    App, Appearance, MAC_LINUX, Live;
    "Grid keyword badges", "Mark photos with keywords in Grid.", ["thumbnail", "tags"];

    GRID_STATUS grid_status: bool = true;
    "appearance.grid_status", "/grid_status", Switch;
    App, Appearance, MAC_LINUX, Live;
    "Grid file status badges", "Show missing files, virtual copies, video durations and metadata status in Grid.", ["thumbnail", "badge"];

    GRID_TINT grid_tint: bool = false;
    "appearance.grid_tint", "/grid_tint", Switch;
    App, Appearance, MAC_LINUX, Live;
    "Tint Grid cells by label", "Tint each cell using its photo’s colour label.", ["thumbnail", "color"];

    FILMSTRIP_RATING filmstrip_rating: bool = true;
    "appearance.filmstrip_rating", "/filmstrip_rating", Switch;
    App, Appearance, MAC_LINUX, Live;
    "Filmstrip ratings", "Show star ratings in the Filmstrip.", ["thumbnail", "stars"];

    FILMSTRIP_BADGES filmstrip_badges: bool = true;
    "appearance.filmstrip_badges", "/filmstrip_badges", Switch;
    App, Appearance, MAC_LINUX, Live;
    "Filmstrip badges", "Show flags, colour labels, virtual copies and edited markers in the Filmstrip.", ["thumbnail", "badges"];

    FILMSTRIP_STACK filmstrip_stack: bool = true;
    "appearance.filmstrip_stack", "/filmstrip_stack", Switch;
    App, Appearance, MAC_LINUX, Live;
    "Filmstrip stack counts", "Show the number of photos in each stack in the Filmstrip.", ["thumbnail", "badge"];

    INFO_ONE info_one: [InfoField; 3] = crate::appearance::INFO_ONE;
    "appearance.info_one", "/loupe_info_one", Kind::InfoLines;
    App, Appearance, MAC_LINUX, Live;
    "Loupe information one", "Choose the lines shown on this Loupe overlay.", ["metadata", "overlay"];

    INFO_TWO info_two: [InfoField; 3] = crate::appearance::INFO_TWO;
    "appearance.info_two", "/loupe_info_two", Kind::InfoLines;
    App, Appearance, MAC_LINUX, Live;
    "Loupe information two", "Choose the lines shown on this Loupe overlay.", ["metadata", "overlay"];

    AUTO_ADVANCE auto_advance: Advance = Advance::CapsLock;
    "library.auto_advance", "/auto_advance", Choice(Advance::IDS);
    App, Library, MAC_LINUX, Live;
    "Auto-advance", "Advance after flagging, rating or labelling a single photo.", ["culling", "caps lock", "next photo"];

    REPEAT_RATING_CLEARS repeat_rating_clears: bool = false;
    "library.repeat_rating_clears", "/repeat_rating_clears", Switch;
    App, Library, MAC_LINUX, Live;
    "Clear rating when pressed again", "Press the same number key again to clear the current rating.", ["culling", "stars", "rating"];

    RETURN_OPENS return_opens: OpenPhoto = OpenPhoto::Loupe;
    "library.return_opens", "/return_opens", Choice(OpenPhoto::IDS);
    App, Library, MAC_LINUX, Live;
    "Return opens", "Choose where Return opens the selected Library photo.", ["enter", "keyboard", "develop", "loupe"];

    DOUBLE_CLICK_OPENS double_click_opens: OpenPhoto = OpenPhoto::Loupe;
    "library.double_click_opens", "/double_click_opens", Choice(OpenPhoto::IDS);
    App, Library, MAC_LINUX, Live;
    "Double-click opens", "Choose where a double-click opens a Library thumbnail.", ["mouse", "develop", "loupe"];

    LOUPE_BATCH loupe_batch: bool = false;
    "library.loupe_batch", "/loupe_batch", Switch;
    App, Library, MAC_LINUX, Live;
    "Apply Loupe actions to the selection", "Apply flags, ratings and other photo actions to all selected photos in Loupe.", ["culling", "batch", "active photo"];

    DEFAULT_SORT default_sort: Sort = Sort::CaptureTime;
    "library.default_sort", "/default_sort", Choice(Sort::IDS);
    App, Library, MAC_LINUX, Live;
    "Default sort order", "Choose the sort order for new catalogs.", ["starting order", "file name", "rating"];

    DEFAULT_COLUMNS default_columns: u32 = 6;
    "library.default_columns", "/default_columns", Unsigned { min: 2, max: 9 };
    App, Library, MAC_LINUX, Live;
    "Default Grid thumbnail size", "Choose how many columns the Grid starts with in new catalogs. Fewer columns give larger thumbnails.", ["thumbnail size", "columns", "grid"];

    DEFAULT_LIBRARY_VIEW default_library_view: LibraryView = LibraryView::Grid;
    "library.default_library_view", "/default_library_view", Choice(LibraryView::IDS);
    App, Library, MAC_LINUX, Live;
    "Default Library view", "Choose the Library view for new catalogs.", ["new catalog", "grid", "gallery", "timeline", "loupe"];

    SIMILAR_INDEX similar_index: String = "on-demand".into();
    "library.similarity_index", "/library/similarity_index", Choice(&["on-import", "on-demand", "never"]);
    Catalog, Library, MAC_LINUX, Live;
    "Build similarity index", "Choose whether to index photos on import, when you use Find Similar, or never.", ["find similar", "image search", "duplicates"];

    COLLAPSE_IMPORT_STACKS collapse_import_stacks: bool = true;
    "library.collapse_import_stacks", "/collapse_import_stacks", Switch;
    Catalog, Library, MAC_LINUX, Live;
    "Collapse imported stacks", "Start automatically paired RAW and JPEG stacks collapsed.", ["stack", "import", "raw", "jpeg"];

    RATE_FLAG_STACK rate_flag_stack: bool = false;
    "library.rate_flag_stack", "/rate_flag_stack", Switch;
    Catalog, Library, MAC_LINUX, Live;
    "Rate and flag the whole stack", "Apply ratings and flags to every member of a targeted stack, including hidden photos.", ["culling", "stack", "pick", "reject"];

    TIMELINE_DAY_BOUNDARY timeline_day_boundary: DayBoundary = DayBoundary::Midnight;
    "library.timeline_day_boundary", "/timeline_day_boundary", Choice(DayBoundary::IDS);
    Catalog, Library, MAC_LINUX, Live;
    "Timeline day boundary", "Group photos into camera-local days beginning at midnight or 4:00 a.m.", ["timeline", "dates", "midnight"];

    DELETE_CONFIRMATION delete_confirmation: DeleteConfirmation = DeleteConfirmation::Always;
    "library.delete_confirmation", "/delete_confirmation", Choice(DeleteConfirmation::IDS);
    App, Library, MAC_LINUX, Live;
    "Delete rejected confirmation", "Choose when Delete Rejected Photos asks before removing photos.", ["culling", "delete", "trash", "confirm"];

    DELETE_THRESHOLD delete_threshold: u32 = 1;
    "library.delete_threshold", "/delete_threshold", Unsigned { min: 0, max: 1_000_000 };
    App, Library, MAC_LINUX, Live;
    "Delete confirmation threshold", "At or below this count, photos are removed from the catalog and can be restored with Undo.", ["culling", "delete", "confirm", "photos"];

    ANNOTATION_FONT annotation_font: String = crate::imaging::lettering::DEFAULT_FONT.to_owned();
    "develop.annotation_font", "/develop/annotation_font", Text;
    Catalog, Develop, MAC_LINUX, Live;
    "Annotation font", "Pick the starting font for new text annotations.", ["annotate", "text", "overlay"];

    ANNOTATION_SIZE annotation_size: u8 = 6;
    "develop.annotation_size", "/develop/annotation_size", Unsigned { min: 1, max: 40 };
    Catalog, Develop, MAC_LINUX, Live;
    "Annotation text size", "Set the starting text size as a percentage of the photo’s shortest edge.", ["annotate", "text", "overlay"];

    ANNOTATION_COLOUR annotation_colour: crate::imaging::annotation::Ink = crate::imaging::annotation::Ink([255; 4]);
    "develop.annotation_colour", "/develop/annotation_colour", Text;
    Catalog, Develop, MAC_LINUX, Live;
    "Annotation colour", "Set the starting colour for text and shapes using a hex RGB or RGBA value.", ["annotate", "text", "overlay"];

    ANNOTATION_FONTS annotation_fonts: crate::imaging::lettering::FontSource = crate::imaging::lettering::FontSource::Both;
    "develop.annotation_fonts", "/develop/annotation_fonts", Choice(crate::imaging::lettering::FontSource::IDS);
    Catalog, Develop, MAC_LINUX, Live;
    "Annotation font list", "Offer bundled IBM Plex fonts, installed system fonts, or both.", ["annotate", "text", "overlay"];

    DEVELOP_DEFAULTS develop_defaults: DevelopDefaults = DevelopDefaults::default();
    "develop.develop_defaults", "/develop_defaults", Kind::DevelopDefaults;
    Catalog, Develop, MAC_LINUX, Live;
    "Default settings", "Choose a starting point and optional camera and ISO rules.", ["camera", "iso", "profile", "preset", "reset"];

    AUTO_TONE_IMPORT auto_tone_import: bool = false;
    "develop.auto_tone_import", "/auto_tone_import", Switch;
    Catalog, Develop, MAC_LINUX, Live;
    "Auto Tone on import", "Analyze each new photo and apply Auto Tone when it has no edits from its file.", ["import", "tone"];

    MATCH_IMPORT_LENS match_import_lens: bool = false;
    "develop.match_import_lens", "/match_import_lens", Switch;
    Catalog, Develop, MAC_LINUX, Live;
    "Correct matched lenses on import", "Turn on profile corrections when Lensfun recognizes the lens.", ["import", "lensfun", "lens correction"];

    REMOVE_FILL remove_fill: Fill = Fill::Blend;
    "develop.remove_fill", "/remove_fill", Choice(Fill::IDS);
    App, Develop, MAC_LINUX, Live;
    "Remove fill method", "Choose how new Remove strokes use nearby pixels. Blend patch matches the surrounding colour. Copy patch keeps the donor colours.", ["remove", "retouch", "inpaint", "brush"];

    REMOVE_SOURCE_OVERLAY remove_source_overlay: bool = false;
    "develop.remove_source_overlay", "/remove_source_overlay", Switch;
    App, Develop, MAC_LINUX, Live;
    "Show Remove source overlay", "Outline the sampled area of the selected Remove stroke in Develop.", ["remove", "retouch", "patch", "donor"];

    SLIDER_WHEEL slider_wheel: bool = false;
    "develop.slider_wheel", "/slider_wheel", Switch;
    App, Develop, MAC_LINUX, Live;
    "Scroll wheel adjusts sliders", "Use the wheel over a Develop adjustment to change its value.", ["wheel", "trackpad", "slider"];

    SLIDER_FINE slider_fine: FineDrag = FineDrag::Shift;
    "develop.slider_fine", "/slider_fine", Choice(FineDrag::IDS);
    App, Develop, MAC_LINUX, Live;
    "Fine-drag modifier", "Choose the modifier for smaller changes while dragging a Develop slider.", ["slider", "shift", "precision"];

    SLIDER_DOUBLE_RESET slider_double_reset: bool = true;
    "develop.slider_double_reset", "/slider_double_reset", Switch;
    App, Develop, MAC_LINUX, Live;
    "Double-click resets sliders", "Double-click a slider or its label to restore the parameter’s starting value.", ["slider", "mouse", "reset"];

    CLICK_ZOOM click_zoom: ZoomTarget = ZoomTarget::Last;
    "develop.click_zoom", "/click_zoom", Choice(ZoomTarget::IDS);
    App, Develop, MAC_LINUX, Live;
    "Develop click zoom", "Choose the level to zoom to when clicking the photo at Fit.", ["view", "loupe", "ratio"];

    SPACE_ZOOM space_zoom: ZoomTarget = ZoomTarget::Last;
    "develop.space_zoom", "/space_zoom", Choice(ZoomTarget::IDS);
    App, Develop, MAC_LINUX, Live;
    "Develop Space zoom", "Choose the level to zoom to when pressing Space or the zoom shortcut.", ["view", "keyboard", "ratio"];

    SHADOW_CLIP_COLOR shadow_clip_color: OverlayColor = OverlayColor::Blue;
    "develop.shadow_clip_color", "/shadow_clip_color", Choice(OverlayColor::IDS);
    App, Develop, MAC_LINUX, Live;
    "Shadow clipping colour", "Choose the colour that marks fully clipped shadows.", ["color", "histogram", "clipping"];

    HIGHLIGHT_CLIP_COLOR highlight_clip_color: OverlayColor = OverlayColor::Red;
    "develop.highlight_clip_color", "/highlight_clip_color", Choice(OverlayColor::IDS);
    App, Develop, MAC_LINUX, Live;
    "Highlight clipping colour", "Choose the colour that marks clipped highlights.", ["color", "histogram", "clipping"];

    AID_PEAKING_COLOR aid_peaking_color: OverlayColor = OverlayColor::Yellow;
    "develop.peaking_color", "/viewing_aids/peaking_color", Choice(OverlayColor::IDS);
    App, Develop, MAC_LINUX, Live;
    "Focus peaking colour", "Choose the colour that marks sharp detail in Loupe, Compare and Develop.", ["focus", "color", "sharpness"];

    AID_PEAKING_THRESHOLD aid_peaking_threshold: u32 = 35;
    "develop.peaking_threshold", "/viewing_aids/peaking_threshold", Unsigned { min: 0, max: 100 };
    App, Develop, MAC_LINUX, Live;
    "Focus peaking threshold", "Raise the threshold to mark only stronger fine detail.", ["focus", "sharpness", "overlay"];

    AID_ZEBRA_LEVEL aid_zebra_level: u32 = 95;
    "develop.zebra_level", "/viewing_aids/zebra_level", Unsigned { min: 0, max: 100 };
    App, Develop, MAC_LINUX, Live;
    "Zebra level", "Mark areas at or above this display luma level.", ["exposure", "clipping", "stripes"];

    AID_SCOPE aid_scope: crate::view_aids::Scope = crate::view_aids::Scope::Histogram;
    "develop.default_scope", "/viewing_aids/scope", Choice(crate::view_aids::Scope::IDS);
    App, Develop, MAC_LINUX, Live;
    "Default scope", "Choose which scope Develop shows at startup.", ["histogram", "waveform", "rgb parade"];

    MASK_COLOR mask_color: OverlayColor = OverlayColor::Red;
    "develop.mask_color", "/mask_color", Choice(&["red", "green", "blue", "white"]);
    App, Develop, MAC_LINUX, Live;
    "Default mask overlay colour", "Choose the starting colour for the masking overlay.", ["mask", "color"];

    MASK_OPACITY mask_opacity: u32 = 50;
    "develop.mask_opacity", "/mask_opacity", Unsigned { min: 0, max: 100 };
    App, Develop, MAC_LINUX, Live;
    "Default mask overlay opacity", "Choose the initial opacity of the masking overlay.", ["mask", "transparency"];

    CROP_GUIDE crop_guide: Guides = Guides::Thirds;
    "develop.crop_guide", "/crop_guide", Choice(Guides::IDS);
    App, Develop, MAC_LINUX, Live;
    "Default crop guide", "Choose the guide displayed when opening the Crop tool.", ["crop", "grid", "thirds"];

    COMPARISON_MODE comparison_mode: ComparisonMode = ComparisonMode::SplitLeftRight;
    "develop.comparison_mode", "/comparison_mode", Choice(ComparisonMode::IDS);
    App, Develop, MAC_LINUX, Live;
    "Default Before and After layout", "Choose how the two images are arranged before a catalog sets its own layout.", ["view", "compare", "split"];

    HISTORY_LIMIT history_limit: u32 = 0;
    "develop.history_limit", "/history_limit", Unsigned { min: 0, max: 10000 };
    Catalog, Develop, MAC_LINUX, Live;
    "Develop history steps", "Keep this many recent steps per photo from its next edit. Use zero for unlimited history.", ["history", "undo", "limit"];

    ENHANCE_FOLDER enhance_folder: Option<PathBuf> = None;
    "develop.enhance_folder", "/enhance_folder", Path;
    App, Develop, MAC_LINUX, Live;
    "Enhance output folder", "Choose where new Enhance TIFFs are saved. By default, use the original photo’s folder or Pictures for Apple Photos.", ["enhance", "super resolution", "destination"];

    ENHANCE_STACK enhance_stack: bool = true;
    "develop.enhance_stack", "/enhance_stack", Switch;
    App, Develop, MAC_LINUX, Live;
    "Stack Enhance results with originals", "Add new Enhance TIFFs to the original photos’ stacks.", ["enhance", "super resolution", "group"];

    MERGE_ALIGN merge_align: bool = true;
    "develop.merge_align", "/merge_align", Switch;
    App, Develop, MAC_LINUX, Live;
    "Align HDR brackets", "Match the photos in a bracket before merging. Turn off alignment for a bracket shot from a fixed camera.", ["merge", "hdr", "alignment"];

    MERGE_DEGHOST merge_deghost: u32 = 35;
    "develop.merge_deghost", "/merge_deghost", Unsigned { min: 0, max: 100 };
    App, Develop, MAC_LINUX, Live;
    "HDR deghost amount", "Favor the reference exposure where a subject moves. Use zero to blend all exposures.", ["merge", "hdr", "deghost"];

    MERGE_PROJECTION merge_projection: Projection = Projection::Perspective;
    "develop.merge_projection", "/merge_projection", Choice(Projection::IDS);
    App, Develop, MAC_LINUX, Live;
    "Panorama projection", "Choose the projection used for new panoramas.", ["merge", "panorama", "projection"];

    MERGE_BOUNDARY_WARP merge_boundary_warp: u32 = 0;
    "develop.merge_boundary_warp", "/merge_boundary_warp", Unsigned { min: 0, max: 100 };
    App, Develop, MAC_LINUX, Live;
    "Panorama boundary warp", "Stretch the panorama toward a rectangular boundary.", ["merge", "panorama", "warp", "edges"];

    MERGE_FILL_EDGES merge_fill_edges: bool = false;
    "develop.merge_fill_edges", "/merge_fill_edges", Switch;
    App, Develop, MAC_LINUX, Live;
    "Fill panorama edges", "Use surrounding colours to fill uncovered areas at the panorama’s edges.", ["merge", "panorama", "fill", "edges"];

    MERGE_AUTO_TONE merge_auto_tone: bool = false;
    "develop.merge_auto_tone", "/merge_auto_tone", Switch;
    App, Develop, MAC_LINUX, Live;
    "Auto Tone after merge", "Apply Auto Tone to the new DNG’s Develop settings.", ["merge", "hdr", "panorama"];

    MERGE_STACK merge_stack: bool = true;
    "develop.merge_stack", "/merge_stack", Switch;
    App, Develop, MAC_LINUX, Live;
    "Stack merges with sources", "Put the new DNG and its sources in the same stack.", ["merge", "hdr", "panorama", "stack"];

    THUMBNAIL_CACHE_MB thumbnail_cache_mb: u32 = 3072;
    "performance.thumbnail_cache_mb", "/thumbnail_cache_mb", Unsigned { min: 0, max: 1_048_576 };
    App, Performance, MAC_LINUX, Live;
    "Thumbnail disk cache", "Set how much disk space Laika may use for cached thumbnails.", ["disk", "cache", "storage"];

    WORK_OFFLINE work_offline: bool = false;
    "privacy.work_offline", "/network/work_offline", Switch;
    App, Privacy, MAC_LINUX, Live;
    "Work offline", "Pause all of Laika’s network features without changing their individual permissions.", ["network", "privacy", "internet", "offline"];

    UPDATE_AUTOMATIC update_automatic: bool = false;
    "privacy.automatic_updates", "/updates/automatic", Switch;
    App, Privacy, MAC_LINUX, Live;
    "Automatic update checks", "Allow Laika to check GitHub for releases at most once a day.", ["updates", "network", "release"];

    UPDATE_CHANNEL update_channel: String = if option_env!("LAIKA_RELEASE_VERSION").unwrap_or_default().contains("-nightly.") { "nightly".into() } else { "stable".into() };
    "updates.channel", "/updates/channel", Choice(&["stable", "nightly"]);
    App, Privacy, MAC_LINUX, Live;
    "Update channel", "Choose which releases Laika checks for.", ["updates", "stable", "nightly"];

    UPDATE_DELIVERY update_delivery: String = "notify".into();
    "updates.delivery", "/updates/delivery", Choice(&["notify", "download"]);
    App, Privacy, MAC_LINUX, Live;
    "When an update is available", "Notify, or download a compatible package during automatic checks and offer to install it. After Check Now, choose Download in Release Notes.", ["updates", "notify", "download", "install"];

    MAP_ONLINE map_online: bool = false;
    "privacy.map_online", "/map_online", Switch;
    App, Privacy, MAC_LINUX, Live;
    "Online map tiles", "Allow Laika to request map tiles from the selected provider.", ["maps", "offline", "network"];

    MAP_CONSENTED_SOURCE map_consented_source: Option<String> = None;
    "privacy.map_consented_source", "/map_consented_source", TileUrl;
    App, Internal, MAC_LINUX, Live;
    "Approved map tile provider", "Remember which map provider you approved for online tiles.", ["maps", "privacy", "consent"];

    MAP_TILE_URL map_tile_url: Option<String> = None;
    "privacy.map_tile_url", "/map_tile_url", TileUrl;
    App, Privacy, MAC_LINUX, Live;
    "Map tile source", "Choose the HTTPS address Laika uses for online map tiles.", ["maps", "provider", "xyz"];

    MAP_ATTRIBUTION map_attribution: Option<String> = None;
    "privacy.map_attribution", "/map_attribution", Text;
    App, Privacy, MAC_LINUX, Live;
    "Map tile attribution", "Set the provider credit that appears on the map.", ["maps", "provider", "credit"];

    MAP_ARCHIVE map_archive: Option<PathBuf> = None;
    "files.map_archive", "/map_archive", Path;
    App, Files, MAC_LINUX, Live;
    "Offline map archive", "Choose a local tile archive for navigating the map offline.", ["map", "mbtiles", "offline"];

    MAP_CACHE_MB map_cache_mb: u32 = 256;
    "performance.map_cache_mb", "/map_cache_mb", Unsigned { min: 0, max: 1_048_576 };
    App, Performance, MAC_LINUX, Live;
    "Map tile disk cache", "Limit disk space for downloaded map tiles independently of local archives.", ["maps", "cache", "storage"];

    ACCEPT_PLACE_NAMES accept_place_names: bool = false;
    "files.accept_place_names", "/accept_place_names", Switch;
    Catalog, Metadata, MAC_LINUX, Live;
    "Suggested place names", "Save suggested IPTC place names when importing or placing photos that have no place name.", ["iptc", "geotag", "location"];

    MEMORY_THUMBNAILS memory_thumbnails: usize = 400;
    "performance.memory_thumbnails", "/memory_thumbnails", Unsigned { min: 50, max: 2000 };
    App, Performance, ALL, Live;
    "Thumbnails in memory", "Limit the decoded thumbnails kept for fast browsing.", ["memory", "ram", "cache"];

    GPU gpu: bool = true;
    "performance.gpu", "/gpu", Switch;
    App, Performance, MAC_LINUX, Live;
    "GPU acceleration", "Use a graphics adapter to accelerate supported Develop operations.", ["graphics", "cpu", "adapter"];

    THUMBNAIL_FOLDER thumbnail_folder: Option<PathBuf> = None;
    "performance.thumbnail_folder", "/storage/thumbnail_folder", Path;
    App, Internal, MAC_LINUX, Live;
    "Thumbnail cache location", "Store cached thumbnails in this folder.", ["storage", "cache", "performance"];

    MAP_CACHE_FOLDER map_cache_folder: Option<PathBuf> = None;
    "performance.map_cache_folder", "/storage/map_cache_folder", Path;
    App, Internal, MAC_LINUX, Live;
    "Map tile cache location", "Store downloaded map tiles in this folder.", ["storage", "cache", "performance"];

    SMART_PREVIEW_FOLDER smart_preview_folder: Option<PathBuf> = None;
    "performance.smart_preview_folder", "/storage/smart_preview_folder", Path;
    Catalog, Internal, MAC_LINUX, Live;
    "Smart preview location", "Store this catalog’s smart previews in this folder.", ["storage", "cache", "performance"];

    VIDEO_PROXY_FOLDER video_proxy_folder: Option<PathBuf> = None;
    "performance.video_proxy_folder", "/storage/video_proxy_folder", Path;
    App, Internal, MAC_LINUX, Live;
    "Video proxy location", "Store locally generated video proxies in this folder.", ["storage", "cache", "performance"];

    MODEL_FOLDER model_folder: Option<PathBuf> = None;
    "performance.model_folder", "/storage/model_folder", Path;
    App, Internal, MAC_LINUX, Live;
    "Local model location", "Store downloaded inference models in this folder.", ["storage", "cache", "performance"];

    LOG_FOLDER log_folder: Option<PathBuf> = None;
    "performance.log_folder", "/storage/log_folder", Path;
    App, Internal, MAC_LINUX, Live;
    "Log location", "Store Laika’s session logs in this folder.", ["storage", "cache", "performance"];

    LOG_LEVEL log_level: String = "info".into();
    "advanced.log_level", "/diagnostics/log_level", Choice(&["off", "error", "warn", "info", "debug", "trace"]);
    App, Advanced, MAC_LINUX, Live;
    "Log level", "Choose which general messages are written to the local application log.", ["diagnostics", "logging", "verbose"];

    FRAME_TIMING frame_timing: bool = false;
    "advanced.frame_timing", "/diagnostics/frame_timing", Switch;
    App, Advanced, MAC_LINUX, Live;
    "Frame timing", "Record Develop preview and render timings in a local file.", ["diagnostics", "render", "LAIKA_TIMING"];

    TILE_TRACING tile_tracing: bool = false;
    "advanced.tile_tracing", "/diagnostics/tile_tracing", Switch;
    App, Advanced, MAC_LINUX, Live;
    "Tile tracing", "Record Develop tile render and queue times in the local log.", ["diagnostics", "render", "LAIKA_TRACE_TILES"];

    LENSFUN_FOLDER lensfun_folder: Option<PathBuf> = None;
    "advanced.lensfun_folder", "/diagnostics/lensfun_folder", Path;
    App, Advanced, MAC_LINUX, Restart;
    "Lensfun data location", "Choose a directory containing Lensfun XML profiles, or use the bundled data.", ["lens correction", "profiles", "LAIKA_LENSFUN"];

    SMART_PREVIEW_LIMIT_MB smart_preview_limit_mb: u64 = 0;
    "performance.smart_preview_limit_mb", "/storage/smart_preview_limit_mb", Unsigned { min: 0, max: 1_048_576 };
    Catalog, Performance, MAC_LINUX, Live;
    "Smart preview storage limit", "Limit new smart preview builds. Zero means unlimited.", ["storage", "cache", "performance"];

    VIDEO_PROXY_LIMIT_MB video_proxy_limit_mb: u64 = 4096;
    "performance.video_proxy_limit_mb", "/storage/video_proxy_limit_mb", Unsigned { min: 0, max: 1_048_576 };
    App, Performance, MAC_LINUX, Live;
    "Video proxy storage limit", "Set a storage budget for generated video proxies. Zero means unlimited.", ["storage", "cache", "performance"];

    MODEL_LIMIT_MB model_limit_mb: u64 = 8192;
    "performance.model_limit_mb", "/storage/model_limit_mb", Unsigned { min: 0, max: 1_048_576 };
    App, Performance, MAC_LINUX, Live;
    "Local model storage limit", "Set a budget for installed models. Zero means unlimited.", ["storage", "cache", "performance"];

    LOG_LIMIT_MB log_limit_mb: u64 = 8;
    "performance.log_limit_mb", "/storage/log_limit_mb", Unsigned { min: 1, max: 1_048_576 };
    App, Performance, MAC_LINUX, Live;
    "Log storage limit", "Set the combined size of the active log and its rotated copy.", ["storage", "cache", "performance"];

    BACKUP_LIMIT_MB backup_limit_mb: u64 = 0;
    "performance.backup_limit_mb", "/storage/backup_limit_mb", Unsigned { min: 0, max: 1_048_576 };
    Catalog, Performance, MAC_LINUX, Live;
    "Catalog backup storage limit", "Prune older backups within this limit. Zero means unlimited.", ["storage", "cache", "performance"];

    PREVIEW_PIXELS preview_pixels: u32 = 0;
    "performance.preview_pixels", "/storage/preview_pixels", Unsigned { min: 0, max: 8192 };
    App, Performance, MAC_LINUX, Live;
    "Standard preview long edge", "Set the long edge in pixels. Zero uses the display resolution.", ["storage", "cache", "performance"];

    WORKER_CORES_FREE worker_cores_free: u32 = 0;
    "performance.worker_cores_free", "/storage/worker_cores_free", Unsigned { min: 0, max: 1024 };
    App, Performance, MAC_LINUX, Live;
    "CPU cores to leave free", "Set how many logical cores to reserve for other work. Zero uses automatic sizing.", ["storage", "cache", "performance"];

    PAUSE_ON_BATTERY pause_on_battery: bool = false;
    "performance.pause_on_battery", "/storage/pause_on_battery", Switch;
    App, Performance, MAC_LINUX, Live;
    "Pause background work on battery", "Pause thumbnail generation, automatic smart previews, and cache maintenance on battery power.", ["storage", "cache", "performance"];

    SMART_PREVIEW_EXPIRE_DAYS smart_preview_expire_days: u32 = 0;
    "performance.smart_preview_expire_days", "/storage/smart_preview_expire_days", Unsigned { min: 0, max: 3650 };
    Catalog, Performance, MAC_LINUX, Live;
    "Discard unused smart previews after", "Discard old previews when their originals are accessible. Zero keeps previews until removed.", ["storage", "cache", "performance"];

    GPU_ADAPTER gpu_adapter: Option<String> = None;
    "performance.gpu_adapter", "/storage/gpu_adapter", Text;
    App, Performance, MAC_LINUX, Restart;
    "Develop graphics adapter", "Choose a graphics adapter for Develop at the next launch.", ["graphics", "gpu", "performance"];

    STACK_RAW_JPEG stack_raw_jpeg: bool = true;
    "import.stack_raw_jpeg", "/stack_raw_jpeg", Switch;
    Catalog, Internal, MAC_LINUX, Live;
    "Stack RAW and JPEG on import", "Group matching filenames from the same folder with the RAW on top.", ["pair", "stack", "import"];

    IMPORT_DESTINATION import_destination: Option<PathBuf> = None;
    "import.destination", "/import/destination", Path;
    Catalog, Import, DESKTOP, Live;
    "Destination for Copy and Move", "Choose a default destination folder for copied and moved imports.", ["originals", "folder", "destination"];

    IMPORT_NAMING import_naming: Option<Naming> = None;
    "import.naming", "/import/naming", Object { fields: &["mode", "prefix", "pattern"], choices: &["original", "date", "custom", "template"] };
    Catalog, Import, DESKTOP, Live;
    "Filename template", "Choose the template used to name copied files.", ["rename", "prefix", "sequence"];

    IMPORT_SKIP_DUPLICATES import_skip_duplicates: Option<bool> = None;
    "import.skip_duplicates", "/import/skip_duplicates", Switch;
    Catalog, Import, DESKTOP, Live;
    "Suspected duplicates", "Choose whether Laika skips suspected duplicates during import.", ["ingest", "duplicate", "copy"];

    IMPORT_MODE import_mode: Option<String> = None;
    "import.mode", "/import/mode", Choice(&["add", "copy", "move"]);
    Catalog, Import, MAC_LINUX, Live;
    "Import mode", "Choose Add, Copy, or Move when opening the Import dialog.", ["import"];

    IMPORT_DATE_PATTERN import_date_pattern: Option<String> = None;
    "import.date_pattern", "/import/date_pattern", Text;
    Catalog, Import, MAC_LINUX, Live;
    "Dated folder pattern", "Use date tokens and slashes for nested folders. An empty pattern copies directly into the destination.", ["import"];

    IMPORT_DEVELOP_PRESET import_develop_preset: Option<String> = None;
    "import.develop_preset", "/import/develop_preset", Text;
    Catalog, Import, MAC_LINUX, Live;
    "Develop preset on import", "Apply a saved Develop preset to new photos.", ["import"];

    IMPORT_METADATA_PRESET import_metadata_preset: Option<String> = None;
    "import.metadata_preset", "/import/metadata_preset", Text;
    Catalog, Import, MAC_LINUX, Live;
    "Metadata preset on import", "Apply a saved metadata preset to new photos.", ["import"];

    WATCHED_FOLDERS watched_folders: crate::folders::WatchSettings = crate::folders::WatchSettings::default();
    "import.watched_folders", "/import/watched_folders", Object { fields: &["paused", "folders"], choices: &[] };
    Catalog, Import, MAC_LINUX, Live;
    "Watched folders", "Add new files in place using this catalog’s folder presets. Review moved and missing originals before changing their catalog entries.", ["watch", "automatic import", "incoming", "pause", "subfolders"];

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    TETHER_SESSION tether_session: Option<crate::tether::Options> = None;
    "import.tether_session", "/import/tether_session", Object { fields: &["folder", "prefix", "develop", "follow"], choices: &[] };
    Catalog, Internal, MAC_LINUX, Live;
    "Tethered capture session", "Remember the session folder, filename prefix, Develop preset and follow choice.", ["tether", "camera", "capture"];

    IMPORT_KEYWORDS import_keywords: Option<String> = None;
    "import.keywords", "/import/keywords", Text;
    Catalog, Import, MAC_LINUX, Live;
    "Keywords on import", "Apply these comma-separated keywords to new photos.", ["import"];

    IMPORT_SMART_PREVIEWS import_smart_previews: Option<bool> = None;
    "import.smart_previews", "/import/smart_previews", Switch;
    Catalog, Import, MAC_LINUX, Live;
    "Build smart previews on import", "Build smart previews for newly imported photos.", ["import"];

    IMPORT_PAIR import_pair_raw_jpeg: Option<bool> = None;
    "import.pair_raw_jpeg", "/import/pair_raw_jpeg", Switch;
    Catalog, Import, MAC_LINUX, Live;
    "Stack RAW and JPEG on import", "Group new RAW and JPEG files that share an original filename.", ["import"];

    IMPORT_JPEG_ON_TOP import_jpeg_on_top: Option<bool> = None;
    "import.jpeg_on_top", "/import/jpeg_on_top", Switch;
    Catalog, Import, MAC_LINUX, Live;
    "RAW and JPEG stack cover", "Choose which file represents a new RAW and JPEG stack.", ["import"];

    IMPORT_PATTERNS import_ignore_patterns: Option<String> = None;
    "import.ignore_patterns", "/import/ignore_patterns", Text;
    Catalog, Import, MAC_LINUX, Live;
    "Ignore filename patterns", "Enter comma-separated filename patterns. Use * for multiple characters and ? for one.", ["import"];

    IMPORT_MINIMUM_KB import_minimum_kb: Option<u64> = None;
    "import.minimum_kb", "/import/minimum_kb", Unsigned { min: 0, max: 1_000_000_000 };
    Catalog, Import, MAC_LINUX, Live;
    "Minimum file size (KiB)", "Skip media smaller than this size. Zero includes every file size.", ["import"];

    IMPORT_HIDE_FOLDERS import_hide_folders: Option<bool> = None;
    "import.hide_folders", "/import/hide_folders", Switch;
    Catalog, Import, MAC_LINUX, Live;
    "Ignore hidden folders", "Skip hidden folders when scanning a source.", ["import"];

    IMPORT_INCLUDE_VIDEO import_include_video: Option<bool> = None;
    "import.include_video", "/import/include_video", Switch;
    Catalog, Import, MAC_LINUX, Live;
    "Include video on import", "Show supported video files when scanning an import source.", ["import"];

    IMPORT_OPEN_CARD import_open_card: Option<bool> = None;
    "import.open_card", "/import/open_card", Switch;
    Catalog, Import, MAC_LINUX, Live;
    "Open Import when a card is detected", "Open the Import dialog already scanning a newly connected camera card.", ["import"];

    IMPORT_EJECT import_eject_card: Option<bool> = None;
    "import.eject_card", "/import/eject_card", Switch;
    Catalog, Import, MAC_LINUX, Live;
    "Eject card after import", "Unmount the card after a successful Copy or Move.", ["import"];

    IMPORT_SECOND_COPY import_second_copy: Option<bool> = None;
    "import.second_copy", "/import/second_copy", Switch;
    Catalog, Import, MAC_LINUX, Live;
    "Make a second copy on import", "Save an additional copy on another volume during Copy or Move.", ["import"];

    IMPORT_SECOND_FOLDER import_second_folder: Option<PathBuf> = None;
    "import.second_folder", "/import/second_folder", Path;
    Catalog, Import, MAC_LINUX, Live;
    "Second copy destination", "Choose an existing folder on a separate volume.", ["import"];

    IMPORT_VERIFY import_verify_copies: Option<bool> = None;
    "import.verify_copies", "/import/verify_copies", Switch;
    Catalog, Import, MAC_LINUX, Live;
    "Verify imported copies", "Compare checksums for copied files. Move always verifies before removing originals.", ["import"];

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    ACTIONS actions: crate::actions::Library = crate::actions::Library::default();
    "library.actions", "/actions", Object { fields: &["entries"], choices: &[] };
    App, Internal, MAC_LINUX, Live;
    "Actions", "Saved sequences of photo commands and their shortcuts.", ["automation", "sequence"];

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    ACTION_HOOKS action_hooks: crate::actions::Hooks = crate::actions::Hooks::default();
    "library.action_hooks", "/action_hooks", Object { fields: &["after_import", "after_export"], choices: &[] };
    App, Internal, MAC_LINUX, Live;
    "Automatic Actions", "Choose a saved Action to run after import or export.", ["automation"];

    LABEL_NAMES label_names: [String; 5] = crate::catalog::default_label_names();
    "files.label_names", "/label_names", Kind::LabelNames;
    Catalog, Library, MAC_LINUX, Live;
    "Color label names", "Choose a label set or name the five colors used in this catalog.", ["culling", "color", "lightroom", "bridge"];

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    SHORTCUTS shortcuts: crate::shortcuts::Keymaps = crate::shortcuts::Keymaps::default();
    "keyboard.sets", "/shortcut_sets", Kind::ShortcutSets;
    App, Internal, MAC_LINUX, Live;
    "Shortcut sets", "Customize commands and choose the active set.", ["keyboard", "keymap", "shortcuts"];

    METADATA_PRESETS metadata_presets: Presets = Presets::new();
    "files.metadata_presets", "/metadata_presets", Kind::Presets;
    App, Internal, ALL, Live;
    "Metadata presets", "Reuse named sets of metadata across photos and imports.", ["iptc", "copyright", "preset"];

    DEVELOP_HINTS develop_hints: u8 = 0;
    "session.develop_hints", "/develop_hints", Unsigned { min: 0, max: 7 };
    App, Internal, ALL, Live;
    "Hidden Develop tips", "Remember which introductory Develop tips you have dismissed permanently.", ["help", "hints", "onboarding"];

    MODEL_DOWNLOADS model_downloads: bool = false;
    "privacy.model_downloads", "/network/model_downloads", Switch;
    App, Privacy, MAC_LINUX, Live;
    "Model downloads", "Allow downloads of local inference models after approving their source and size.", ["network", "models", "download"];

    MODEL_NETWORK_AT model_network_at: Option<u64> = None;
    "privacy.model_used_at", "/network/model_used_at", Unsigned { min: 0, max: u64::MAX };
    App, Internal, MAC_LINUX, Live;
    "Last model network request", "Remember the last time Laika attempted to download a model.", ["network", "models"];

    PEOPLE_ENABLED people_enabled: bool = false;
    "people.enabled", "/people/enabled", Switch;
    Catalog, ThisCatalog, MAC_LINUX, Live;
    "People indexing", "Find faces on this device. Turning this off deletes faces, names, and suggestions from this catalog.", ["people", "face", "recognition"];

    PEOPLE_SCAN_IMPORT people_scan_import: bool = false;
    "people.scan_import", "/people/scan_import", Switch;
    Catalog, ThisCatalog, MAC_LINUX, Live;
    "Scan people on import", "Scan new photos on import when People is on and its models are installed. Scan from the People view when this is off.", ["people", "face", "scan"];

    PEOPLE_WRITE_XMP people_write_xmp: bool = false;
    "people.write_xmp", "/people/write_xmp", Switch;
    Catalog, ThisCatalog, MAC_LINUX, Live;
    "Write people names to XMP", "When you confirm a name, export it as a keyword under People using this catalog’s XMP options.", ["people", "name", "keyword", "metadata"];

    PUBLISH_NETWORK publish_network: bool = false;
    "privacy.publish_network", "/network/publish_network", Switch;
    App, Privacy, MAC_LINUX, Live;
    "Publish destinations", "Allow publishing to individually approved network destinations.", ["network", "upload", "publish"];

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    PUBLISH_DESTINATIONS publish_destinations: crate::publish::Destinations = Default::default();
    "privacy.publish_destinations", "/network/publish_destinations", Object { fields: &["destinations"], choices: &[] };
    App, Internal, MAC_LINUX, Live;
    "Saved publish destinations", "Remember destination locations, approval and last use. Login details are kept in the system keychain.", ["network", "upload", "publish"];

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    PLUGIN_NETWORK plugin_network: bool = false;
    "privacy.plugin_network", "/network/plugin_uploads", Switch;
    App, Privacy, MAC_LINUX, Live;
    "Plug-in uploads", "Manage installed plug-ins and allow uploads to individually approved endpoints.", ["network", "upload", "plug-ins", "extensions"];

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    PLUGINS plugins: crate::plugins::Registry = Default::default();
    "privacy.plugin_approvals", "/plugin_approvals", Object { fields: &["entries"], choices: &[] };
    App, Internal, MAC_LINUX, Live;
    "Plug-in approvals", "Remember local plug-in permissions and the approved module digests.", ["privacy", "plug-ins"];

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    PLUGIN_LAST_USE plugin_last_use: Option<crate::network::LastUse> = None;
    "privacy.plugin_last_use", "/network/plugin_last_use", Object { fields: &["at", "host"], choices: &[] };
    App, Internal, MAC_LINUX, Live;
    "Last plug-in upload request", "Remember when a plug-in upload was attempted and which host received the request.", ["privacy", "network", "plug-ins"];

    MAP_NETWORK_AT map_network_at: Option<u64> = None;
    "privacy.map_network_at", "/network/map_used_at", Unsigned { min: 0, max: u64::MAX };
    App, Internal, MAC_LINUX, Live;
    "Last map network request", "Remember the last time Laika attempted an online tile request.", ["network", "privacy", "maps"];

    MAP_NETWORK_HOST map_network_host: Option<String> = None;
    "privacy.map_network_host", "/network/map_host", Text;
    App, Internal, MAC_LINUX, Live;
    "Last map network host", "Remember the last map host without its URL, query, or tile coordinates.", ["network", "privacy", "maps"];

    UPDATE_NETWORK_AT update_network_at: Option<u64> = None;
    "privacy.update_network_at", "/network/update_used_at", Unsigned { min: 0, max: u64::MAX };
    App, Internal, MAC_LINUX, Live;
    "Last release network request", "Remember the last time Laika attempted a release request.", ["network", "privacy", "updates"];

    UPDATE_CHECKED_AT update_checked_at: Option<u64> = None;
    "updates.checked_at", "/updates/checked_at", Unsigned { min: 0, max: u64::MAX };
    App, Internal, MAC_LINUX, Live;
    "Last update check", "Remember when Laika last attempted an update check.", ["updates", "schedule"];

    UPDATE_RESULT update_result: Option<String> = None;
    "updates.result", "/updates/result", Text;
    App, Internal, MAC_LINUX, Live;
    "Update check result", "Remember the result of the last update check.", ["updates", "result"];

    UPDATE_SKIPPED_STABLE update_skipped_stable: Option<String> = None;
    "updates.skipped_stable", "/updates/skipped_stable", Text;
    App, Internal, MAC_LINUX, Live;
    "Skipped stable release", "Suppress the selected stable version.", ["updates", "skip"];

    UPDATE_SKIPPED_NIGHTLY update_skipped_nightly: Option<String> = None;
    "updates.skipped_nightly", "/updates/skipped_nightly", Text;
    App, Internal, MAC_LINUX, Live;
    "Skipped nightly build", "Suppress the selected nightly build.", ["updates", "skip"];

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    UPDATE_RELEASE update_release: Option<crate::updates::Release> = None;
    "updates.release", "/updates/release", Object { fields: &["tag", "version", "notes", "asset"], choices: &[] };
    App, Internal, MAC_LINUX, Live;
    "Cached release", "Remember the checked release and its notes for offline review.", ["updates", "release notes"];

    UPDATE_CACHE_EPOCH update_cache_epoch: u64 = 0;
    "updates.cache_epoch", "/updates/cache_epoch", Unsigned { min: 0, max: u64::MAX };
    App, Internal, MAC_LINUX, Live;
    "Release cache revision", "Keep in-flight checks from writing data after the release cache is cleared.", ["updates", "privacy"];

    UPDATE_LATEST_TAG update_latest_tag: Option<String> = None;
    "updates.latest_tag", "/updates/latest_tag", Text;
    App, Internal, MAC_LINUX, Live;
    "Latest release", "Remember the newest Laika release found by the last update check.", ["updates", "version"];
}
