//! Desktop appearance choices, from the workspace to individual photo views.

use crate::{
    photo_metadata::Field,
    region::choices,
    settings::{self, Appearance, Prefs},
};
use gpui_pre::{Rgba, rgb};

choices!(Density {
    Compact => ("compact", "Compact"),
    Regular => ("regular", "Regular"),
});

choices!(Accent {
    Neutral => ("neutral", "Neutral"),
    Blue => ("blue", "Blue"),
    Violet => ("violet", "Violet"),
    Teal => ("teal", "Teal"),
    Amber => ("amber", "Amber"),
    Rose => ("rose", "Rose"),
});

impl Accent {
    pub(crate) fn color(self, light: bool) -> Option<Rgba> {
        Some(rgb(match (self, light) {
            (Self::Neutral, _) => return None,
            (Self::Blue, false) => 0x8cbaff,
            (Self::Blue, true) => 0x235bb3,
            (Self::Violet, false) => 0xc5abfa,
            (Self::Violet, true) => 0x6541aa,
            (Self::Teal, false) => 0x6ad8ca,
            (Self::Teal, true) => 0x0b7066,
            (Self::Amber, false) => 0xf1bf69,
            (Self::Amber, true) => 0x854b00,
            (Self::Rose, false) => 0xffa9bb,
            (Self::Rose, true) => 0xa63756,
        }))
    }
}

choices!(AccessMode {
    System => ("system", "System"),
    On => ("on", "On"),
    Off => ("off", "Off"),
});

impl AccessMode {
    pub(crate) fn resolve(self, system: bool) -> bool {
        match self {
            Self::System => system,
            Self::On => true,
            Self::Off => false,
        }
    }
}

choices!(Surround {
    Black => ("black", "Black"),
    Dark => ("dark", "Dark grey"),
    Mid => ("mid", "Mid grey"),
    Light => ("light", "Light grey"),
    White => ("white", "White"),
    Paper => ("paper", "Simulated paper"),
});

impl Surround {
    pub(crate) const GREYS: &'static [&'static str] = &["black", "dark", "mid", "light", "white"];

    pub(crate) fn color(self) -> Rgba {
        rgb(match self {
            Self::Black => 0x000000,
            Self::Dark => 0x303030,
            Self::Mid => 0x808080,
            Self::Light => 0xc8c8c8,
            Self::White | Self::Paper => 0xffffff,
        })
    }
}

choices!(GridCells {
    Compact => ("compact", "Compact"),
    Expanded => ("expanded", "Expanded"),
});

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Interface {
    pub(crate) theme: Appearance,
    pub(crate) scale: f64,
    pub(crate) text_scale: f64,
    pub(crate) density: Density,
    pub(crate) accent: Accent,
    pub(crate) motion: AccessMode,
    pub(crate) contrast: AccessMode,
}

impl Prefs {
    pub(crate) fn interface(&self) -> Interface {
        Interface {
            theme: self.value(&settings::APPEARANCE),
            scale: self.value(&settings::UI_SCALE),
            text_scale: self.value(&settings::TEXT_SCALE),
            density: self.value(&settings::DENSITY),
            accent: self.value(&settings::ACCENT),
            motion: self.value(&settings::REDUCE_MOTION),
            contrast: self.value(&settings::INCREASE_CONTRAST),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SystemAccess {
    pub(crate) reduce_motion: bool,
    pub(crate) increase_contrast: bool,
}

#[cfg(target_os = "macos")]
pub(crate) fn system_access() -> SystemAccess {
    use objc2::{
        class, msg_send,
        runtime::{AnyObject, Bool},
    };
    // These NSWorkspace getters are read on the application thread.
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let motion: Bool = msg_send![workspace, accessibilityDisplayShouldReduceMotion];
        let contrast: Bool = msg_send![workspace, accessibilityDisplayShouldIncreaseContrast];
        SystemAccess {
            reduce_motion: motion.as_bool(),
            increase_contrast: contrast.as_bool(),
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn system_access() -> SystemAccess {
    use std::process::Command;

    let read = |program: &str, args: &[&str]| {
        let output = Command::new(program).args(args).output().ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| {
        desktop
            .split(':')
            .any(|name| name.eq_ignore_ascii_case("KDE"))
    });
    if kde {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| crate::app_paths::user_dir().join(".config"));
        let input = std::fs::read_to_string(config.join("kdeglobals")).unwrap_or_default();
        return kde_access(&input);
    }
    let gsettings = |schema, key| read("gsettings", &["get", schema, key]);
    let interface = "org.gnome.desktop.interface";
    let contrast =
        gsettings("org.gnome.desktop.a11y.interface", "high-contrast").as_deref() == Some("true");
    let theme = std::env::var("GTK_THEME")
        .ok()
        .or_else(|| gsettings(interface, "gtk-theme"));
    SystemAccess {
        reduce_motion: gsettings(interface, "enable-animations").as_deref() == Some("false"),
        increase_contrast: contrast || theme.is_some_and(|theme| high_contrast_name(&theme)),
    }
}

#[cfg(target_os = "linux")]
fn high_contrast_name(name: &str) -> bool {
    let normalized: String = name
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    normalized.starts_with("highcontrast")
}

#[cfg(target_os = "linux")]
fn kde_access(input: &str) -> SystemAccess {
    let mut group = "";
    let mut access = SystemAccess::default();
    for line in input.lines().map(str::trim) {
        if let Some(section) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            group = section;
        } else if let Some((key, value)) = line.split_once('=') {
            match (group, key.trim()) {
                ("KDE", "AnimationDurationFactor") => {
                    access.reduce_motion = value
                        .trim()
                        .parse::<f64>()
                        .is_ok_and(|factor| factor == 0.0)
                }
                ("General", "ColorScheme") => access.increase_contrast = high_contrast_name(value),
                _ => {}
            }
        }
    }
    access
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InfoField {
    None,
    FileName,
    Captured,
    Dimensions,
    Exposure,
    Camera,
    Lens,
    Rating,
    Keywords,
    Altitude,
    Metadata(Field),
}

impl InfoField {
    const FIXED: &'static [(Self, &'static str, &'static str)] = &[
        (Self::None, "none", "None"),
        (Self::FileName, "file_name", "File name"),
        (Self::Captured, "captured", "Capture date and time"),
        (Self::Dimensions, "dimensions", "Dimensions"),
        (Self::Exposure, "exposure", "Exposure"),
        (Self::Camera, "camera", "Camera"),
        (Self::Lens, "lens", "Lens"),
        (Self::Rating, "rating", "Rating"),
        (Self::Keywords, "keywords", "Keywords"),
        (Self::Altitude, "altitude", "Altitude"),
    ];

    pub(crate) fn options() -> impl Iterator<Item = (String, &'static str)> {
        Self::FIXED
            .iter()
            .map(|&(_, id, label)| (id.into(), label))
            .chain(
                Field::ALL
                    .iter()
                    .map(|&field| (Self::Metadata(field).id(), field.label())),
            )
    }

    pub(crate) fn id(self) -> String {
        if let Self::Metadata(field) = self {
            format!("metadata.{}", field.id())
        } else {
            Self::FIXED
                .iter()
                .find(|&&(field, _, _)| field == self)
                .expect("built-in overlay field")
                .1
                .into()
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        if let Some(key) = id.strip_prefix("metadata.") {
            Field::ALL
                .iter()
                .copied()
                .find(|field| field.id() == key)
                .map(Self::Metadata)
        } else {
            Self::FIXED
                .iter()
                .find_map(|&(field, name, _)| (name == id).then_some(field))
        }
    }

    pub(crate) fn text(
        self,
        photo: &crate::catalog::Photo,
        region: crate::region::Region,
    ) -> Option<String> {
        let exif = &photo.exif;
        let text = match self {
            Self::None => return None,
            Self::FileName => photo.name.clone(),
            Self::Captured => photo.capture_label(region),
            Self::Dimensions => exif.dimensions.clone(),
            Self::Exposure => [&exif.shutter, &exif.aperture, &exif.iso, &exif.focal]
                .into_iter()
                .filter(|value| !value.is_empty())
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("  ·  "),
            Self::Camera => exif.camera.clone(),
            Self::Lens => exif.lens.clone(),
            Self::Rating => "★".repeat(photo.rating as usize),
            Self::Keywords => photo.keywords.join(", "),
            Self::Altitude => region.altitude_label(photo.gps()?.altitude?),
            Self::Metadata(field) => field.on_photo(photo).to_owned(),
        };
        (!text.trim().is_empty()).then_some(text)
    }
}

pub(crate) const INFO_ONE: [InfoField; 3] = [
    InfoField::FileName,
    InfoField::Captured,
    InfoField::Dimensions,
];
pub(crate) const INFO_TWO: [InfoField; 3] =
    [InfoField::FileName, InfoField::Exposure, InfoField::None];
