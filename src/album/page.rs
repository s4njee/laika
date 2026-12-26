//! Page measurements in CSS pixels, shared by the canvas and the album output.

use super::{
    Fit,
    layout::{Breakpoint, Rect},
};

#[derive(Clone, Copy)]
pub(crate) struct PageStyle {
    pub background: u32,
    pub surround: u32,
    pub ink: u32,
    pub secondary_ink: u32,
    pub accent: u32,
    pub letterbox: u32,
    pub font: &'static str,
    pub caption_font: &'static str,
    pub title_weight: gpui_pre::FontWeight,
    pub hover_zoom: bool,
    pub padding: f32,
    pub spacing: f32,
    pub title_size: f32,
    pub title_line: f32,
    pub body_size: f32,
    pub body_line: f32,
    pub caption_size: f32,
    pub caption_line: f32,
    pub caption_lines: usize,
    pub caption_gap: f32,
    pub radius: f32,
}

pub(crate) const STUDIO: PageStyle = PageStyle {
    background: 0x121517,
    surround: 0x0f1113,
    ink: 0xf2efe6,
    secondary_ink: 0xc8c6bf,
    accent: 0x9b93e8,
    letterbox: 0x0f1113,
    font: crate::ui::SANS,
    caption_font: crate::ui::SANS,
    title_weight: gpui_pre::FontWeight::SEMIBOLD,
    hover_zoom: false,
    padding: 24.0,
    spacing: 12.0,
    title_size: 42.0,
    title_line: 48.0,
    body_size: 16.0,
    body_line: 24.0,
    caption_size: 13.0,
    caption_line: 18.0,
    caption_lines: 2,
    caption_gap: 6.0,
    radius: 4.0,
};

impl PageStyle {
    pub fn content_width(&self, breakpoint: Breakpoint) -> f32 {
        breakpoint.preview_width() - 2.0 * self.padding
    }

    /// A caption has its own space inside the tile. Even at unusual row ratios, the
    /// caption cannot take more than half the space reserved for the photo.
    pub fn caption_space(&self, tile_height: f32, has_caption: bool) -> f32 {
        if !has_caption {
            return 0.0;
        }
        (self.caption_gap + self.caption_line * self.caption_lines as f32).min(tile_height / 2.0)
    }
}

/// CSS object-fit and object-position for the pixels inside an album cell. Fit centres
/// the object, while Fill aligns the corresponding point of the image and the cell.
pub(crate) fn image_rect(cell: Rect, image: (f32, f32), fit: Fit, focal: (f32, f32)) -> Rect {
    let sx = cell.width / image.0;
    let sy = cell.height / image.1;
    let (scale, (x, y)) = match fit {
        Fit::Fit => (sx.min(sy), (0.5, 0.5)),
        Fit::Fill => (sx.max(sy), focal),
    };
    let (width, height) = (image.0 * scale, image.1 * scale);
    Rect {
        x: cell.x + (cell.width - width) * x,
        y: cell.y + (cell.height - height) * y,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_fit_and_position_agree_with_css_geometry() {
        let cell = Rect {
            x: 8.0,
            y: 12.0,
            width: 200.0,
            height: 100.0,
        };
        let fill = |y| image_rect(cell, (100.0, 200.0), Fit::Fill, (0.5, y));
        assert_eq!(
            fill(0.0),
            Rect {
                x: 8.0,
                y: 12.0,
                width: 200.0,
                height: 400.0
            }
        );
        assert_eq!(fill(0.25).y, -63.0);
        assert_eq!(fill(1.0).y, -288.0);
        let fit = image_rect(cell, (100.0, 200.0), Fit::Fit, (1.0, 0.0));
        assert_eq!(
            fit,
            Rect {
                x: 83.0,
                y: 12.0,
                width: 50.0,
                height: 100.0
            }
        );
        let panoramic = image_rect(cell, (400.0, 100.0), Fit::Fill, (0.75, 0.5));
        assert_eq!(
            panoramic,
            Rect {
                x: -142.0,
                y: 12.0,
                width: 400.0,
                height: 100.0
            }
        );
    }

    #[test]
    fn page_padding_and_caption_space_fit_at_every_width() {
        for (breakpoint, full_width) in Breakpoint::ALL.into_iter().zip([1200.0, 768.0, 375.0]) {
            assert_eq!(
                STUDIO.content_width(breakpoint) + 2.0 * STUDIO.padding,
                full_width
            );
        }
        assert_eq!(STUDIO.caption_space(200.0, true), 42.0);
        assert_eq!(STUDIO.caption_space(40.0, true), 20.0);
        assert_eq!(STUDIO.caption_space(200.0, false), 0.0);
    }
}

/// A placed photo's metadata used to expand the album's meta line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MetaPhoto {
    date: Option<chrono::NaiveDate>,
    place: Option<String>,
}

impl MetaPhoto {
    pub(super) fn new(
        photo: &crate::catalog::Photo,
        saved: &[crate::places::SavedPlace],
        include_places: bool,
    ) -> Self {
        let place = if include_places && !crate::places::private_location(photo, saved) {
            let named = photo.gps().and_then(|gps| {
                saved
                    .iter()
                    .filter(|place| place.contains(gps))
                    .min_by(|a, b| a.radius.total_cmp(&b.radius))
            });
            named
                .map(|place| place.name.clone())
                .or_else(|| crate::places::names_of(photo).pop())
        } else {
            None
        };
        Self {
            date: photo.capture_time.map(|time| time.date()),
            place,
        }
    }
}

pub(super) fn display_meta(album: &super::Album, catalog: &crate::catalog::Catalog) -> String {
    let raw = &album.page.meta;
    if !has_meta_tokens(raw) {
        return raw.clone();
    }
    let include_places = raw.contains("{places}");
    let photos: Vec<_> = album
        .cells
        .iter()
        .filter(|cell| cell.placed && catalog.contains(cell.photo))
        .map(|cell| {
            MetaPhoto::new(
                catalog.photo(cell.photo),
                &catalog.saved_places,
                include_places,
            )
        })
        .collect();
    expand_meta(raw, photos.iter())
}

fn has_meta_tokens(text: &str) -> bool {
    ["{count}", "{places}", "{dates}"]
        .into_iter()
        .any(|token| text.contains(token))
}

pub(super) fn expand_meta<'a>(text: &str, photos: impl Iterator<Item = &'a MetaPhoto>) -> String {
    if !has_meta_tokens(text) {
        return text.to_owned();
    }
    let mut count = 0;
    let mut first = None;
    let mut last = None;
    let mut places = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for photo in photos {
        count += 1;
        if let Some(date) = photo.date {
            first = Some(first.map_or(date, |old: chrono::NaiveDate| old.min(date)));
            last = Some(last.map_or(date, |old: chrono::NaiveDate| old.max(date)));
        }
        if let Some(place) = photo.place.as_deref()
            && seen.insert(place)
        {
            places.push(place);
        }
    }
    let count = count.to_string();
    let places = places.join(", ");
    let dates = match (first, last) {
        (Some(first), Some(last)) if first != last => {
            format!(
                "{} – {}",
                first.format("%b %-d, %Y"),
                last.format("%b %-d, %Y")
            )
        }
        (Some(first), _) => first.format("%b %-d, %Y").to_string(),
        _ => String::new(),
    };
    // Insert replacements in one pass. Place names and unknown tokens are literal text.
    let mut rendered = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, tail)) = rest.split_once('{') {
        rendered.push_str(before);
        let Some((token, after)) = tail.split_once('}') else {
            rendered.push('{');
            rendered.push_str(tail);
            return rendered;
        };
        match token {
            "count" => rendered.push_str(&count),
            "places" => rendered.push_str(&places),
            "dates" => rendered.push_str(&dates),
            _ => {
                rendered.push('{');
                rendered.push_str(token);
                rendered.push('}');
            }
        }
        rest = after;
    }
    rendered.push_str(rest);
    rendered
}
