//! Export-only framing around the photo and its artwork.

use image::imageops::{self, FilterType};
use serde::{Deserialize, Serialize};

use crate::imaging::{
    output::{self, Resize, Rgb16},
    space::Target,
};

pub(crate) const MAX_TRIM: u16 = 1000;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Ratio {
    #[default]
    Photo,
    Square,
    Portrait,
    Story,
}

impl Ratio {
    pub(crate) const OPTIONS: &[(&str, &str)] = &[
        ("photo", "No fixed ratio"),
        ("square", "1:1"),
        ("portrait", "4:5"),
        ("story", "9:16"),
    ];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Photo => "photo",
            Self::Square => "square",
            Self::Portrait => "portrait",
            Self::Story => "story",
        }
    }

    pub(crate) fn from_id(id: &str) -> Self {
        match id {
            "square" => Self::Square,
            "portrait" => Self::Portrait,
            "story" => Self::Story,
            _ => Self::Photo,
        }
    }

    pub(crate) fn dimensions(self) -> Option<(u32, u32)> {
        match self {
            Self::Photo => None,
            Self::Square => Some((1, 1)),
            Self::Portrait => Some((4, 5)),
            Self::Story => Some((9, 16)),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct Framing {
    pub ratio: Ratio,
    pub blur: bool,
    pub padding_colour: Colour,
    pub border: Trim,
    pub mat: Trim,
}

impl Default for Framing {
    fn default() -> Self {
        Self {
            ratio: Ratio::Photo,
            blur: false,
            padding_colour: Colour::default(),
            border: Trim {
                width: 0,
                colour: Colour([24; 3]),
            },
            mat: Trim::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub(crate) struct Colour(pub [u8; 3]);

impl Default for Colour {
    fn default() -> Self {
        Self([255; 3])
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct Trim {
    pub width: u16,
    pub colour: Colour,
}

#[derive(Clone, Copy)]
pub(crate) struct Layout {
    framing: Framing,
    pub(crate) photo: (u32, u32),
    pub(crate) canvas: (u32, u32),
}

impl Framing {
    pub(crate) fn layout(
        mut self,
        (width, height): (u32, u32),
        resize: Option<Resize>,
        dont_enlarge: bool,
    ) -> Result<Layout, String> {
        self.border.width = self.border.width.min(MAX_TRIM);
        self.mat.width = self.mat.width.min(MAX_TRIM);
        let trim = 2 * (u32::from(self.border.width) + u32::from(self.mat.width));
        let (photo, canvas) = if let Some((rw, rh)) = self.ratio.dimensions() {
            let (w, h) = (width.saturating_add(trim), height.saturating_add(trim));
            let scale = w.div_ceil(rw).max(h.div_ceil(rh));
            let natural = (rw.saturating_mul(scale), rh.saturating_mul(scale));
            let (w, h) = resize.map_or(natural, |r| r.size(natural.0, natural.1, false));
            // Keep an exact aspect ratio within the requested size.
            let scale = (w / rw).min(h / rh);
            let (w, h) = (scale * rw, scale * rh);
            if w <= trim || h <= trim {
                return Err("The selected canvas is too small. Increase the export size or reduce the border and mat widths.".into());
            }
            let photo = Resize::Dimensions(w - trim, h - trim).size(
                width,
                height,
                dont_enlarge || resize.is_none(),
            );
            ((photo.0.min(w - trim), photo.1.min(h - trim)), (w, h))
        } else {
            let photo = resize.map_or((width, height), |r| r.size(width, height, dont_enlarge));
            let canvas = (photo.0.saturating_add(trim), photo.1.saturating_add(trim));
            (photo, canvas)
        };
        // A long panorama on a tall canvas can ask for far more pixels than the source.
        if canvas != photo && u64::from(canvas.0) * u64::from(canvas.1) > 200_000_000 {
            return Err(
                "The framed image exceeds 200 megapixels. Choose a smaller size in Image sizing."
                    .into(),
            );
        }
        Ok(Layout {
            framing: self,
            photo,
            canvas,
        })
    }
}

impl Layout {
    pub(crate) fn origin(self) -> (u32, u32) {
        (
            (self.canvas.0 - self.photo.0) / 2,
            (self.canvas.1 - self.photo.1) / 2,
        )
    }

    pub(crate) fn blurred_padding(self, photo: &Rgb16) -> Option<Rgb16> {
        let trim = 2 * (u32::from(self.framing.border.width) + u32::from(self.framing.mat.width));
        if !self.framing.blur || self.canvas == (self.photo.0 + trim, self.photo.1 + trim) {
            return None;
        }
        let (w, h) = Resize::LongEdge(144).size(photo.width(), photo.height(), true);
        let thumbnail = imageops::resize(photo, w, h, FilterType::Triangle);
        let blurred = imageops::blur(&thumbnail, (w.min(h) as f32 * 0.08).max(1.0));
        let (cw, ch) = self.canvas;
        let (w, h, cw, ch) = (u64::from(w), u64::from(h), u64::from(cw), u64::from(ch));
        let (crop_w, crop_h) = ((h * cw / ch).clamp(1, w), (w * ch / cw).clamp(1, h));
        Some(
            imageops::crop_imm(
                &blurred,
                ((w - crop_w) / 2) as u32,
                ((h - crop_h) / 2) as u32,
                crop_w as u32,
                crop_h as u32,
            )
            .to_image(),
        )
    }

    pub(crate) fn composite(
        self,
        photo: Rgb16,
        padding: Option<Rgb16>,
        target: &Target,
        hdr: bool,
    ) -> Rgb16 {
        let (width, height) = self.canvas;
        if self.canvas == self.photo {
            return photo;
        }
        let mut canvas = match padding {
            Some(padding) => imageops::resize(&padding, width, height, FilterType::Triangle),
            None => Rgb16::from_pixel(
                width,
                height,
                output::solid_overlay(self.framing.padding_colour.0, target, hdr),
            ),
        };
        let (x, y) = self.origin();
        let (mut w, mut h) = self.photo;
        let (mut x0, mut y0) = (x, y);
        for trim in [self.framing.mat, self.framing.border] {
            let size = u32::from(trim.width);
            if size != 0 {
                (x0, y0, w, h) = (x0 - size, y0 - size, w + 2 * size, h + 2 * size);
                output::composite_frame(
                    &mut canvas,
                    [x0, y0, w, h],
                    size,
                    output::solid_overlay(trim.colour.0, target, hdr),
                );
            }
        }
        imageops::replace(&mut canvas, &photo, i64::from(x), i64::from(y));
        canvas
    }
}
