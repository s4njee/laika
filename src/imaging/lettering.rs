//! Portable font discovery, layout and rasterisation for annotations and watermarks.

use std::sync::{Mutex, OnceLock};

use cosmic_text::{
    Align, Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight, Wrap,
    fontdb,
};
use image::{Pixel, Rgba, RgbaImage};

pub(crate) const DEFAULT_FONT: &str = "IBM Plex Sans";
pub(crate) const BUNDLED: &[&str] = &[
    "IBM Plex Sans",
    "IBM Plex Sans Light",
    "IBM Plex Sans Medium",
    "IBM Plex Sans SemiBold",
    "IBM Plex Mono",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Alignment {
    #[default]
    Left,
    Centre,
    Right,
}

impl Alignment {
    pub(crate) const OPTIONS: &[(&str, &str)] =
        &[("left", "Left"), ("centre", "Centre"), ("right", "Right")];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Centre => "centre",
            Self::Right => "right",
        }
    }

    pub(crate) fn from_id(id: &str) -> Self {
        match id {
            "centre" => Self::Centre,
            "right" => Self::Right,
            _ => Self::Left,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FontSource {
    Bundled,
    System,
    #[default]
    Both,
}

impl FontSource {
    pub(crate) const OPTIONS: &'static [(&'static str, &'static str)] = &[
        ("bundled", "Bundled Fonts"),
        ("system", "System Fonts"),
        ("both", "Bundled and System Fonts"),
    ];
    pub(crate) const IDS: &'static [&'static str] = &["bundled", "system", "both"];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Bundled => "bundled",
            Self::System => "system",
            Self::Both => "both",
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        match id {
            "bundled" => Some(Self::Bundled),
            "system" => Some(Self::System),
            "both" => Some(Self::Both),
            _ => None,
        }
    }
}

struct SystemFonts {
    renderer: Mutex<FontSystem>,
    names: Vec<String>,
}

fn add_bundled(db: &mut fontdb::Database) {
    for bytes in [
        include_bytes!("../../assets/fonts/IBMPlexSans-Regular.ttf").as_slice(),
        include_bytes!("../../assets/fonts/IBMPlexSans-Light.ttf").as_slice(),
        include_bytes!("../../assets/fonts/IBMPlexSans-Medium.ttf").as_slice(),
        include_bytes!("../../assets/fonts/IBMPlexSans-SemiBold.ttf").as_slice(),
        include_bytes!("../../assets/fonts/IBMPlexMono-Regular.ttf").as_slice(),
    ] {
        db.load_font_data(bytes.to_vec());
    }
    db.set_sans_serif_family(DEFAULT_FONT);
    db.set_monospace_family("IBM Plex Mono");
}

fn bundled() -> &'static Mutex<FontSystem> {
    static BUNDLED_RENDERER: OnceLock<Mutex<FontSystem>> = OnceLock::new();
    BUNDLED_RENDERER.get_or_init(|| {
        let mut db = fontdb::Database::new();
        add_bundled(&mut db);
        Mutex::new(FontSystem::new_with_locale_and_db("en-US".into(), db))
    })
}

fn system() -> &'static SystemFonts {
    static SYSTEM: OnceLock<SystemFonts> = OnceLock::new();
    SYSTEM.get_or_init(|| {
        let mut db = fontdb::Database::new();
        #[cfg(not(target_family = "wasm"))]
        db.load_system_fonts();
        let mut names: Vec<_> = db
            .faces()
            .filter_map(|face| face.families.first())
            .map(|(name, _)| name.clone())
            .filter(|name| !BUNDLED.contains(&name.as_str()))
            .collect();
        names.sort_unstable_by_key(|name| name.to_lowercase());
        names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        add_bundled(&mut db);
        SystemFonts {
            renderer: Mutex::new(FontSystem::new_with_locale_and_db("en-US".into(), db)),
            names,
        }
    })
}

pub(crate) fn fonts(source: FontSource) -> Vec<&'static str> {
    let mut choices = Vec::new();
    if source != FontSource::System {
        choices.extend_from_slice(BUNDLED);
    }
    if source != FontSource::Bundled {
        choices.extend(system().names.iter().map(String::as_str));
    }
    choices
}

pub(crate) struct Style<'a> {
    pub family: &'a str,
    pub size: f32,
    pub colour: [u8; 4],
    pub alignment: Alignment,
    pub shadow: bool,
}

/// Lay out the text in a supplied box, or measure its natural size for a watermark.
pub(crate) fn rasterise(
    text: &str,
    style: Style<'_>,
    bounds: Option<(u32, u32)>,
) -> Option<RgbaImage> {
    let fallback = !BUNDLED.contains(&style.family);
    rasterise_text(text, style, bounds, fallback)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn rasterise_caption(text: &str, style: Style<'_>, bounds: (u32, u32)) -> Option<RgbaImage> {
    rasterise_text(text, style, Some(bounds), true)
}

fn rasterise_text(
    text: &str,
    style: Style<'_>,
    bounds: Option<(u32, u32)>,
    system_fallback: bool,
) -> Option<RgbaImage> {
    if text.trim().is_empty() {
        return None;
    }
    let size = style.size.clamp(1.0, 2000.0);
    let line_height = (size * 1.18).ceil();
    let text: String = text.chars().take(2048).collect();
    let padding = (size * 0.10).ceil() as u32 + 1;
    let (family, weight) = match style.family {
        "IBM Plex Sans Light" => (DEFAULT_FONT, Weight::LIGHT),
        "IBM Plex Sans Medium" => (DEFAULT_FONT, Weight::MEDIUM),
        "IBM Plex Sans SemiBold" => (DEFAULT_FONT, Weight::SEMIBOLD),
        family => (family, Weight::NORMAL),
    };
    let renderer = if system_fallback {
        &system().renderer
    } else {
        bundled()
    };
    let mut fonts = renderer.lock().unwrap_or_else(|err| err.into_inner());
    let mut buffer = Buffer::new(&mut fonts, Metrics::new(size, line_height));
    let mut buffer = buffer.borrow_with(&mut fonts);
    if let Some((w, h)) = bounds {
        buffer.set_size(Some(w.max(1) as f32), Some(h.max(1) as f32));
        buffer.set_wrap(Wrap::WordOrGlyph);
    } else {
        buffer.set_wrap(Wrap::None);
    }
    let alignment = match style.alignment {
        Alignment::Left => Align::Left,
        Alignment::Centre => Align::Center,
        Alignment::Right => Align::Right,
    };
    let attrs = Attrs::new().family(Family::Name(family)).weight(weight);
    buffer.set_text(&text, &attrs, Shaping::Advanced, bounds.map(|_| alignment));
    let (w, h) = buffer.layout_runs().fold((0.0f32, 0.0f32), |(w, h), row| {
        (w.max(row.line_w), h.max(row.line_top + line_height))
    });
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let width = bounds.map_or((w.ceil() as u32).saturating_add(2 * padding), |(w, _)| w);
    let height = (h.ceil() as u32)
        .saturating_add(padding)
        .min(bounds.map_or(8192, |(_, h)| h));
    let mut image = RgbaImage::new(width.clamp(1, 16384), height.max(1));
    let offset = if bounds.is_none() { padding as i32 } else { 0 };
    let mut cache = SwashCache::new();
    let mut paint = |dx: i32, dy: i32, rgba: [u8; 4]| {
        buffer.draw(&mut cache, Color::rgb(255, 255, 255), |x, y, w, h, ink| {
            let alpha = ((u16::from(ink.a()) * u16::from(rgba[3]) + 127) / 255) as u8;
            let pixel = Rgba([rgba[0], rgba[1], rgba[2], alpha]);
            for py in y + dy..y + dy + h as i32 {
                for px in x + dx..x + dx + w as i32 {
                    if let Some(dst) = image.get_pixel_mut_checked(px as u32, py as u32) {
                        dst.blend(&pixel);
                    }
                }
            }
        });
    };
    if style.shadow {
        let d = (size * 0.06).round().max(1.0) as i32;
        paint(offset + d, d, [0, 0, 0, 170]);
    }
    paint(offset, 0, style.colour);
    Some(image)
}
