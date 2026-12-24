//! Album theme settings, shared by the canvas and HTML export.

use gpui_pre::{FontWeight, rgb};
use mkit::{
    colour_tools::{Colour, Hsl, Srgb},
    core::contrast::{contrast_ratio, relative_luminance},
};
use serde_json::{Value, json};

use super::page::{PageStyle, STUDIO};

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod panel;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) use panel::Panel;

pub(super) const MONO: &str = "IBM Plex Mono";
pub(super) const HOVER_SCALE: f32 = 1.06;
pub(super) const MIN_TITLE_SIZE: u8 = 24;
pub(super) const MAX_TITLE_SIZE: u8 = 96;
const MIN_CONTRAST: f32 = 4.5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Pairing {
    #[default]
    Sans,
    Mono,
    Light,
}

impl Pairing {
    const ALL: [Self; 3] = [Self::Sans, Self::Mono, Self::Light];

    fn id(self) -> &'static str {
        match self {
            Self::Sans => "sans",
            Self::Mono => "mono",
            Self::Light => "light",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Sans => "Plex Sans display",
            Self::Mono => "Plex Sans + Mono",
            Self::Light => "Light display",
        }
    }

    pub fn title_weight(self) -> FontWeight {
        if self == Self::Light {
            FontWeight::LIGHT
        } else {
            FontWeight::SEMIBOLD
        }
    }

    pub fn caption_font(self) -> &'static str {
        if self == Self::Mono {
            MONO
        } else {
            crate::ui::SANS
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Palette {
    page: u32,
    surround: u32,
    ink: u32,
    accent: u32,
}

const STUDIO_PALETTE: Palette = Palette {
    page: 0x121517,
    surround: 0x0f1113,
    ink: 0xf2efe6,
    accent: 0x9b93e8,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Theme {
    pub(super) colors: Palette,
    pub(super) pairing: Pairing,
    pub(super) title_size: u8,
    pub(super) show_captions: bool,
    pub(super) hover_zoom: bool,
    pub(super) radius: u8,
}

impl Default for Theme {
    fn default() -> Self {
        BUILT_INS[0].1
    }
}

const BUILT_INS: [(&str, Theme); 3] = [
    ("Studio", BUILT_INS_STUDIO),
    (
        "Paper",
        Theme {
            colors: Palette {
                page: 0xfffdf8,
                surround: 0xede7db,
                ink: 0x22262b,
                accent: 0x080147,
            },
            ..BUILT_INS_STUDIO
        },
    ),
    (
        "Laika",
        Theme {
            colors: Palette {
                page: 0x17191f,
                surround: 0x20232b,
                ink: 0xf1f3f7,
                accent: 0xf1f3f7,
            },
            ..BUILT_INS_STUDIO
        },
    ),
];

const BUILT_INS_STUDIO: Theme = Theme {
    colors: STUDIO_PALETTE,
    pairing: Pairing::Sans,
    title_size: 42,
    show_captions: true,
    hover_zoom: false,
    radius: 4,
};

impl Theme {
    pub(crate) fn page(self) -> PageStyle {
        let colors = self.colors;
        PageStyle {
            background: colors.page,
            surround: colors.surround,
            letterbox: colors.surround,
            ink: colors.ink,
            secondary_ink: if colors.page == STUDIO_PALETTE.page && colors.ink == STUDIO_PALETTE.ink
            {
                STUDIO.secondary_ink
            } else {
                let mixed = mix(colors.ink, colors.page, 0.18);
                if contrast(mixed, colors.page) >= MIN_CONTRAST {
                    mixed
                } else {
                    colors.ink
                }
            },
            accent: colors.accent,
            caption_font: self.pairing.caption_font(),
            title_weight: self.pairing.title_weight(),
            title_size: f32::from(self.title_size),
            title_line: f32::from(self.title_size) + 6.0,
            hover_zoom: self.hover_zoom,
            radius: f32::from(self.radius),
            ..STUDIO
        }
    }

    pub(super) fn to_json(self) -> Value {
        json!({
            "page": self.colors.page, "surround": self.colors.surround,
            "ink": self.colors.ink, "accent": self.colors.accent,
            "pairing": self.pairing.id(), "title_size": self.title_size,
            "show_captions": self.show_captions, "hover_zoom": self.hover_zoom,
            "radius": self.radius,
        })
    }

    pub(super) fn from_json(value: &Value) -> Self {
        let default = Self::default();
        let color = |key: &str, fallback| {
            value[key]
                .as_u64()
                .filter(|&n| n <= 0xff_ff_ff)
                .map_or(fallback, |n| n as u32)
        };
        let pairing = Pairing::ALL
            .into_iter()
            .find(|pairing| value["pairing"].as_str() == Some(pairing.id()));
        Self {
            colors: Palette {
                page: color("page", default.colors.page),
                surround: color("surround", default.colors.surround),
                ink: color("ink", default.colors.ink),
                accent: color("accent", default.colors.accent),
            },
            pairing: pairing.unwrap_or_default(),
            title_size: value["title_size"]
                .as_u64()
                .map_or(default.title_size, |n| {
                    n.clamp(MIN_TITLE_SIZE.into(), MAX_TITLE_SIZE.into()) as u8
                }),
            show_captions: value["show_captions"]
                .as_bool()
                .unwrap_or(default.show_captions),
            hover_zoom: value["hover_zoom"].as_bool().unwrap_or(default.hover_zoom),
            radius: value["radius"]
                .as_u64()
                .map_or(default.radius, |n| n.min(16) as u8),
        }
    }
}

fn colour(value: u32) -> Colour {
    Colour::from_srgb(Srgb {
        red: (value >> 16) as u8,
        green: (value >> 8) as u8,
        blue: value as u8,
    })
}

fn rgb_value(value: Colour) -> u32 {
    let Srgb { red, green, blue } = value.to_srgb();
    u32::from_be_bytes([0, red, green, blue])
}

fn mix(a: u32, b: u32, amount: f64) -> u32 {
    let a = colour(a);
    let b = colour(b);
    let lerp = |a, b| a * (1.0 - amount) + b * amount;
    rgb_value(Colour {
        red: lerp(a.red, b.red),
        green: lerp(a.green, b.green),
        blue: lerp(a.blue, b.blue),
    })
}

fn contrast(ink: u32, page: u32) -> f32 {
    contrast_ratio(rgb(ink), rgb(page))
}

/// Find the nearest HSL lightness that reaches the contrast target after RGB quantization.
fn fix_contrast(ink: u32, page: u32) -> u32 {
    if contrast(ink, page) >= MIN_CONTRAST {
        return ink;
    }
    let hsl = colour(ink).to_hsl();
    let candidate = |lightness| rgb_value(Colour::from_hsl(Hsl { lightness, ..hsl }));
    [0.0, 100.0]
        .into_iter()
        .filter_map(|mut passing| {
            if contrast(candidate(passing), page) < MIN_CONTRAST {
                return None;
            }
            let mut failing = hsl.lightness;
            for _ in 0..16 {
                let midpoint = (passing + failing) / 2.0;
                if contrast(candidate(midpoint), page) >= MIN_CONTRAST {
                    passing = midpoint;
                } else {
                    failing = midpoint;
                }
            }
            Some((candidate(passing), (passing - hsl.lightness).abs()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(ink, |(color, _)| color)
}

pub(super) fn light_page(background: u32) -> bool {
    relative_luminance(rgb(background)) > 0.45
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn album_theme_studio_flags_the_dark_accent_and_fixes_its_lightness() {
        let page = Theme::default().page().background;
        let accent = 0x080147;
        assert!(contrast(accent, page) < MIN_CONTRAST);
        let fixed = fix_contrast(accent, page);
        assert!(contrast(fixed, page) >= MIN_CONTRAST);
        assert!((colour(fixed).to_hsl().hue - colour(accent).to_hsl().hue).abs() < 2.0);
        for (_, builtin) in BUILT_INS {
            assert!(contrast(builtin.colors.ink, builtin.colors.page) >= MIN_CONTRAST);
            assert!(contrast(builtin.colors.accent, builtin.colors.page) >= MIN_CONTRAST);
            assert_eq!(Theme::from_json(&builtin.to_json()), builtin);
        }
        assert_eq!(Theme::from_json(&Value::Null), Theme::default());
    }
}
