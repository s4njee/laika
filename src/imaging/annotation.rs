//! Editable artwork anchored to the cropped frame and rasterised at the requested output size.

pub(crate) mod frame;

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageEncoder, RgbaImage};
use serde_json::{Value, json};

use super::{
    develop::Developed,
    lettering::{self, Alignment},
    output::{self, Rgb16},
    space::Target,
};

const FRAME: u32 = 1000;
const IMAGE_EDGE: u32 = 3072;
const IMAGE_BYTES: usize = 48 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ink(pub [u8; 4]);

impl Ink {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let text = text.trim().strip_prefix('#').unwrap_or(text.trim());
        if !matches!(text.len(), 6 | 8) || !text.is_ascii() {
            return None;
        }
        let mut colour = [255; 4];
        for (channel, index) in colour.iter_mut().zip((0..text.len()).step_by(2)) {
            *channel = u8::from_str_radix(&text[index..index + 2], 16).ok()?;
        }
        Some(Self(colour))
    }

    pub(crate) fn hex(self) -> String {
        let [r, g, b, a] = self.0;
        if a == 255 {
            format!("#{r:02X}{g:02X}{b:02X}")
        } else {
            format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Text,
    Rectangle,
    Ellipse,
    Line,
    Arrow,
    Image,
}

impl Kind {
    pub(crate) const DRAWABLE: [Self; 5] = [
        Self::Text,
        Self::Rectangle,
        Self::Ellipse,
        Self::Line,
        Self::Arrow,
    ];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Rectangle => "rectangle",
            Self::Ellipse => "ellipse",
            Self::Line => "line",
            Self::Arrow => "arrow",
            Self::Image => "image",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Rectangle => "Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Line => "Line",
            Self::Arrow => "Arrow",
            Self::Image => "Image",
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        Self::DRAWABLE
            .into_iter()
            .chain([Self::Image])
            .find(|kind| kind.id() == id)
    }

    pub(crate) fn is_line(self) -> bool {
        matches!(self, Self::Line | Self::Arrow)
    }
}

#[derive(Debug)]
pub(crate) struct PlacedImage {
    name: String,
    data: String,
    pixels: RgbaImage,
    checksum: u64,
}

impl PartialEq for PlacedImage {
    fn eq(&self, other: &Self) -> bool {
        self.checksum == other.checksum && self.name == other.name && self.data == other.data
    }
}

impl Eq for PlacedImage {}

impl Hash for PlacedImage {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.checksum.hash(state);
    }
}

fn image_cache() -> &'static Mutex<HashMap<u64, Weak<PlacedImage>>> {
    static CACHE: OnceLock<Mutex<HashMap<u64, Weak<PlacedImage>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

impl PlacedImage {
    pub(crate) fn load(path: &std::path::Path) -> Result<Arc<Self>, String> {
        if std::fs::metadata(path)
            .map_err(|error| error.to_string())?
            .len()
            > IMAGE_BYTES as u64
        {
            return Err("Choose an image smaller than 48 MB.".into());
        }
        let mut reader = image::ImageReader::open(path)
            .and_then(image::ImageReader::with_guessed_format)
            .map_err(|error| error.to_string())?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(192 * 1024 * 1024);
        reader.limits(limits);
        let source = reader.decode().map_err(|error| error.to_string())?;
        let pixels = if source.width().max(source.height()) > IMAGE_EDGE {
            source
                .resize(
                    IMAGE_EDGE,
                    IMAGE_EDGE,
                    image::imageops::FilterType::Lanczos3,
                )
                .into_rgba8()
        } else {
            source.into_rgba8()
        };
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(
                pixels.as_raw(),
                pixels.width(),
                pixels.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|error| error.to_string())?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Placed image");
        let data = STANDARD.encode(bytes);
        let checksum = Self::checksum(name, &data);
        let asset = Arc::new(Self {
            name: name.into(),
            data,
            pixels,
            checksum,
        });
        image_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(checksum, Arc::downgrade(&asset));
        Ok(asset)
    }

    fn checksum(name: &str, data: &str) -> u64 {
        let mut hash = DefaultHasher::new();
        (name, data).hash(&mut hash);
        hash.finish()
    }

    fn restore(name: &str, data: &str) -> Option<Arc<Self>> {
        if data.len() > IMAGE_BYTES * 2 {
            return None;
        }
        let checksum = Self::checksum(name, data);
        if let Some(asset) = image_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&checksum)
            .and_then(Weak::upgrade)
            .filter(|asset| asset.name == name && asset.data == data)
        {
            return Some(asset);
        }
        let bytes = STANDARD.decode(data).ok()?;
        let mut reader =
            image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(IMAGE_EDGE);
        limits.max_image_height = Some(IMAGE_EDGE);
        limits.max_alloc = Some(IMAGE_BYTES as u64);
        reader.limits(limits);
        let pixels = reader.decode().ok()?.into_rgba8();
        let asset = Arc::new(Self {
            name: name.into(),
            data: data.into(),
            pixels,
            checksum,
        });
        image_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(checksum, Arc::downgrade(&asset));
        Some(asset)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Layer {
    pub kind: Kind,
    pub visible: bool,
    /// Left, top, width and height, each in thousandths of the cropped frame.
    pub frame: [u16; 4],
    pub text: String,
    pub font: String,
    /// Text em or stroke width, in thousandths of the shortest edge.
    pub size: u16,
    pub colour: [u8; 4],
    pub alignment: Alignment,
    pub shadow: bool,
    pub angle: i16,
    pub image: Option<Arc<PlacedImage>>,
}

impl Layer {
    pub(crate) fn new(kind: Kind, font: &str, size: u16, colour: [u8; 4]) -> Self {
        let (frame, text, size) = match kind {
            Kind::Text => ([100, 100, 800, 360], "Title".into(), size),
            Kind::Line | Kind::Arrow => ([180, 420, 420, 10], String::new(), 8),
            _ => ([200, 250, 350, 300], String::new(), size),
        };
        Self {
            kind,
            visible: true,
            frame,
            text,
            font: font.into(),
            size,
            colour,
            alignment: Alignment::Left,
            shadow: false,
            angle: 0,
            image: None,
        }
    }

    pub(crate) fn label(&self) -> String {
        if self.kind == Kind::Text && !self.text.trim().is_empty() {
            let first = self.text.trim().lines().next().unwrap_or_default();
            return first.chars().take(56).collect();
        }
        if let Some(image) = &self.image {
            return image.name.clone();
        }
        self.kind.label().into()
    }

    fn to_json(&self) -> Value {
        json!({
            "kind": self.kind.id(), "visible": self.visible, "frame": self.frame,
            "text": self.text, "font": self.font, "size": self.size, "colour": self.colour,
            "align": self.alignment.id(), "shadow": self.shadow, "angle": self.angle,
            "image": self.image.as_ref().map(|image| json!({"name": image.name, "png": image.data})),
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let kind = Kind::from_id(value["kind"].as_str()?)?;
        let font = value["font"].as_str().unwrap_or(lettering::DEFAULT_FONT);
        let colour = colour_from_json(&value["colour"]).unwrap_or([255, 255, 255, 255]);
        let mut layer = Self::new(kind, font, 54, colour);
        layer.visible = value["visible"].as_bool().unwrap_or(true);
        if let Some(frame) = value["frame"].as_array().filter(|frame| frame.len() == 4) {
            for (index, coordinate) in frame.iter().enumerate() {
                let lower = if index < 2 { 0 } else { 1 };
                if let Some(coordinate) = coordinate.as_u64() {
                    layer.frame[index] = coordinate.clamp(lower, FRAME as u64) as u16;
                }
            }
        }
        layer.text = value["text"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(2048)
            .collect();
        layer.size = value["size"]
            .as_u64()
            .unwrap_or(u64::from(layer.size))
            .clamp(1, 400) as u16;
        layer.alignment = Alignment::from_id(value["align"].as_str().unwrap_or_default());
        layer.shadow = value["shadow"].as_bool().unwrap_or_default();
        layer.angle = value["angle"].as_i64().unwrap_or_default().clamp(-180, 180) as i16;
        if kind == Kind::Image {
            layer.image = Some(PlacedImage::restore(
                value["image"]["name"].as_str()?,
                value["image"]["png"].as_str()?,
            )?);
        }
        Some(layer)
    }
}

fn colour_from_json(value: &Value) -> Option<[u8; 4]> {
    let channels = value.as_array()?;
    let [r, g, b, a] = channels.as_slice() else {
        return None;
    };
    Some([r, g, b, a].map(|channel| channel.as_u64().unwrap_or(255).min(255) as u8))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct AnnotationSet(u64);

fn layers() -> &'static Mutex<HashMap<u64, Arc<Vec<Layer>>>> {
    static SETS: OnceLock<Mutex<HashMap<u64, Arc<Vec<Layer>>>>> = OnceLock::new();
    SETS.get_or_init(Default::default)
}

impl AnnotationSet {
    pub(crate) fn of(list: Vec<Layer>) -> Self {
        if list.is_empty() {
            return Self::default();
        }
        let mut hash = DefaultHasher::new();
        list.hash(&mut hash);
        let mut id = hash.finish().max(1);
        let mut sets = layers().lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match sets.get(&id) {
                Some(existing) if **existing == list => return Self(id),
                Some(_) => id = id.wrapping_add(1).max(1),
                None => {
                    sets.insert(id, Arc::new(list));
                    return Self(id);
                }
            }
        }
    }

    pub(crate) fn get(self) -> Arc<Vec<Layer>> {
        static EMPTY: OnceLock<Arc<Vec<Layer>>> = OnceLock::new();
        layers()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&self.0)
            .cloned()
            .unwrap_or_else(|| EMPTY.get_or_init(Default::default).clone())
    }

    pub(crate) fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(crate) fn to_json(self) -> Value {
        Value::Array(self.get().iter().map(Layer::to_json).collect())
    }

    pub(crate) fn from_json(value: &Value) -> Self {
        Self::of(
            value
                .as_array()
                .into_iter()
                .flatten()
                .take(128)
                .filter_map(Layer::from_json)
                .collect(),
        )
    }
}

struct Raster {
    x: i64,
    y: i64,
    pixels: RgbaImage,
}

impl Layer {
    fn raster(&self, width: u32, height: u32) -> Option<Raster> {
        let [left, top, wide, tall] = self.frame.map(f32::from);
        let frame = FRAME as f32;
        let x = (left * width as f32 / frame).round() as i64;
        let y = (top * height as f32 / frame).round() as i64;
        let w = (wide * width as f32 / frame).round().max(1.0) as u32;
        let h = (tall * height as f32 / frame).round().max(1.0) as u32;
        let em = (f32::from(self.size) * width.min(height) as f32 / frame).max(1.0);
        let pixels = match self.kind {
            Kind::Text => lettering::rasterise(
                &self.text,
                lettering::Style {
                    family: &self.font,
                    size: em,
                    colour: self.colour,
                    alignment: self.alignment,
                    shadow: self.shadow,
                },
                Some((w, h)),
            )?,
            Kind::Image => {
                let image = &self.image.as_ref()?.pixels;
                let scale = (w as f32 / image.width() as f32).min(h as f32 / image.height() as f32);
                image::imageops::resize(
                    image,
                    (image.width() as f32 * scale).round().max(1.0) as u32,
                    (image.height() as f32 * scale).round().max(1.0) as u32,
                    image::imageops::FilterType::Lanczos3,
                )
            }
            Kind::Line | Kind::Arrow => return self.raster_line(x, y, w as f32, em),
            Kind::Rectangle | Kind::Ellipse => {
                let rect = tiny_skia::Rect::from_xywh(0.0, 0.0, w as f32, h as f32)?;
                let mut pixmap = tiny_skia::Pixmap::new(w, h)?;
                let path = if self.kind == Kind::Ellipse {
                    tiny_skia::PathBuilder::from_oval(rect)?
                } else {
                    tiny_skia::PathBuilder::from_rect(rect)
                };
                pixmap.fill_path(
                    &path,
                    &self.paint(),
                    tiny_skia::FillRule::Winding,
                    tiny_skia::Transform::identity(),
                    None,
                );
                demultiply(pixmap)?
            }
        };
        Some(Raster { x, y, pixels })
    }

    fn paint(&self) -> tiny_skia::Paint<'static> {
        let mut paint = tiny_skia::Paint::default();
        let [r, g, b, a] = self.colour;
        paint.set_color_rgba8(r, g, b, a);
        paint.anti_alias = true;
        paint
    }

    fn raster_line(&self, x: i64, y: i64, length: f32, stroke_width: f32) -> Option<Raster> {
        use tiny_skia::{FillRule, LineCap, PathBuilder, Pixmap, Stroke, Transform};
        let angle = f32::from(self.angle).to_radians();
        let (sin, cos) = angle.sin_cos();
        let (dx, dy) = (cos * length, sin * length);
        let head = (stroke_width * 4.0).min(length * 0.52);
        let padding = (head + stroke_width).ceil() + 2.0;
        let (x0, y0) = (dx.min(0.0).floor() - padding, dy.min(0.0).floor() - padding);
        let mut pixmap = Pixmap::new(
            (dx.abs() + 2.0 * padding).ceil() as u32,
            (dy.abs() + 2.0 * padding).ceil() as u32,
        )?;
        let paint = self.paint();
        let (tip_x, tip_y) = (dx - x0, dy - y0);
        let (end_x, end_y) = if self.kind == Kind::Arrow {
            (tip_x - cos * head * 0.75, tip_y - sin * head * 0.75)
        } else {
            (tip_x, tip_y)
        };
        let mut line = PathBuilder::new();
        line.move_to(-x0, -y0);
        line.line_to(end_x, end_y);
        pixmap.stroke_path(
            &line.finish()?,
            &paint,
            &Stroke {
                width: stroke_width,
                line_cap: LineCap::Round,
                ..Default::default()
            },
            Transform::identity(),
            None,
        );
        if self.kind == Kind::Arrow {
            let mut arrow = PathBuilder::new();
            let (back_x, back_y) = (tip_x - cos * head, tip_y - sin * head);
            arrow.move_to(tip_x, tip_y);
            arrow.line_to(back_x - sin * head * 0.52, back_y + cos * head * 0.52);
            arrow.line_to(back_x + sin * head * 0.52, back_y - cos * head * 0.52);
            arrow.close();
            pixmap.fill_path(
                &arrow.finish()?,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        Some(Raster {
            x: x + x0 as i64,
            y: y + y0 as i64,
            pixels: demultiply(pixmap)?,
        })
    }
}

fn demultiply(pixmap: tiny_skia::Pixmap) -> Option<RgbaImage> {
    let (w, h) = (pixmap.width(), pixmap.height());
    let mut data = pixmap.take();
    for channel in data.chunks_exact_mut(4) {
        let alpha = u16::from(channel[3]);
        if alpha > 0 && alpha < 255 {
            for code in &mut channel[..3] {
                *code = ((u16::from(*code) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    RgbaImage::from_raw(w, h, data)
}

impl AnnotationSet {
    /// Overlay art onto an export after geometric edits, resizing and sharpening.
    pub(crate) fn composite(self, photo: &mut Rgb16, target: &Target, hdr: bool) {
        if self.is_empty() {
            return;
        }
        for layer in self.get().iter().filter(|layer| layer.visible) {
            if let Some(mut raster) = layer.raster(photo.width(), photo.height()) {
                let w = raster.pixels.width() as usize;
                target.convert_rgba(&mut raster.pixels, w);
                output::composite_at(photo, &raster.pixels, raster.x, raster.y, 1.0, hdr);
            }
        }
    }

    /// Same artwork over a Develop or Library preview already in the display colour space.
    pub(crate) fn composite_preview(self, photo: &mut Developed, target: &Target) {
        if self.is_empty() {
            return;
        }
        let (width, height) = (photo.width, photo.height);
        for layer in self.get().iter().filter(|layer| layer.visible) {
            let Some(mut raster) = layer.raster(width, height) else {
                continue;
            };
            let w = raster.pixels.width() as usize;
            target.convert_rgba(&mut raster.pixels, w);
            for (x, y, rgba) in raster.pixels.enumerate_pixels() {
                let (x, y) = (raster.x + i64::from(x), raster.y + i64::from(y));
                if x < 0 || y < 0 || x >= i64::from(width) || y >= i64::from(height) || rgba[3] == 0
                {
                    continue;
                }
                let i = (y as usize * width as usize + x as usize) * 4;
                let alpha = u16::from(rgba[3]);
                for channel in 0..3 {
                    photo.bgra[i + channel] = ((u16::from(photo.bgra[i + channel]) * (255 - alpha)
                        + u16::from(rgba[2 - channel]) * alpha
                        + 127)
                        / 255) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Catalog, Origin};
    use crate::export::{self, ExportSettings, FileType, Item};
    use crate::imaging::Crop;
    use crate::imaging::output::Resize;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn placed_art_round_trips_and_copies_after_the_original_asset_is_removed() {
        let folder = tempfile::tempdir().unwrap();
        let logo = folder.path().join("logo.png");
        RgbaImage::from_pixel(20, 10, image::Rgba([90, 170, 210, 180]))
            .save(&logo)
            .unwrap();
        let mut layer = Layer::new(Kind::Image, lettering::DEFAULT_FONT, 60, [255; 4]);
        layer.image = Some(PlacedImage::load(&logo).unwrap());
        std::fs::remove_file(logo).unwrap();

        let set = AnnotationSet::of(vec![layer]);
        let mut catalog = Catalog::sample();
        catalog.photo_mut(0).settings.annotations = set;
        let json = crate::db::settings_to_json(&catalog.photo(0).settings);
        let reopened = crate::db::settings_from_json(&json);
        assert_eq!(reopened.annotations, set);
        let copied = crate::sync_settings::Copied::of(catalog.photo(0));
        let merged = crate::sync_settings::merge(
            catalog.photo(1),
            &copied,
            &[crate::sync_settings::Group::Annotations],
        );
        assert_eq!(merged.annotations, set);
        assert_ne!(catalog.photo(1).settings.annotations, set);
        let mut pixels = Rgb16::new(100, 80);
        reopened
            .annotations
            .composite(&mut pixels, &Target::SRGB, false);
        assert!(pixels.pixels().any(|pixel| pixel[2] > 30000));
    }

    #[test]
    fn export_rasterises_text_at_output_resolution_after_crop_and_resize() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("stage.png");
        image::RgbImage::from_pixel(720, 440, image::Rgb([26, 36, 42]))
            .save(&source)
            .unwrap();
        let mut photo = Catalog::sample().photos()[0].clone();
        photo.origin = Origin::File { path: source };
        photo.settings = Default::default();
        let mut title = Layer::new(Kind::Text, lettering::DEFAULT_FONT, 125, [255, 32, 18, 255]);
        title.text = "Title".into();
        title.shadow = true;
        let mut ellipse = Layer::new(
            Kind::Ellipse,
            lettering::DEFAULT_FONT,
            30,
            [26, 255, 170, 255],
        );
        ellipse.frame = [600, 510, 200, 310];
        let mut arrow = Layer::new(
            Kind::Arrow,
            lettering::DEFAULT_FONT,
            30,
            [36, 120, 255, 255],
        );
        arrow.frame = [100, 640, 300, 10];
        arrow.angle = -30;
        photo.settings.annotations = AnnotationSet::of(vec![title, ellipse, arrow]);
        let recipe = ExportSettings {
            file_type: FileType::Png,
            ..Default::default()
        };
        let full = export::render(&Item::of(&photo), &recipe, &AtomicBool::new(false)).unwrap();
        assert_eq!(full.dimensions(), (720, 440));
        photo.settings.crop = Crop {
            left: 0.24,
            right: 0.83,
            top: 0.12,
            bottom: 0.83,
            angle: 0.0,
        };
        let recipe = ExportSettings {
            resize: Some(Resize::LongEdge(320)),
            ..recipe
        };
        let bytes = export::produce(&Item::of(&photo), &recipe, &AtomicBool::new(false)).unwrap();
        let cropped = image::load_from_memory(&bytes).unwrap().into_rgb16();
        assert_eq!(cropped.width(), 320);
        for raster in [&full, &cropped] {
            let reds = raster
                .enumerate_pixels()
                .filter(|(_, _, pixel)| pixel[0] > 62000 && pixel[1] < 16000)
                .collect::<Vec<_>>();
            assert!(reds.len() > 30);
            assert!(reds.iter().map(|(x, ..)| *x).min().unwrap() >= raster.width() / 10 - 2);
            assert!(raster.pixels().any(|p| p[1] > 62000 && p[0] < 10000));
            assert!(raster.pixels().any(|p| p[2] > 62000 && p[1] < 45000));
        }

        let framed_recipe = ExportSettings {
            framing: frame::Framing {
                border: frame::Trim {
                    width: 12,
                    colour: frame::Colour([12, 14, 16]),
                },
                mat: frame::Trim {
                    width: 8,
                    colour: frame::Colour([230, 220, 210]),
                },
                ..Default::default()
            },
            ..recipe.clone()
        };
        let item = Item::of(&photo);
        let framed = export::render(&item, &framed_recipe, &AtomicBool::new(false)).unwrap();
        let plain = export::render(&item, &recipe, &AtomicBool::new(false)).unwrap();
        assert_eq!(framed.dimensions(), (plain.width() + 40, plain.height() + 40));
        assert_eq!(
            image::imageops::crop_imm(&framed, 20, 20, plain.width(), plain.height()).to_image(),
            plain
        );
    }

    #[test]
    fn bundled_watermark_has_antialiasing_and_does_not_use_a_system_font() {
        let mark = crate::imaging::encode::render_text("© Studio", 38.0).unwrap();
        let repeat = crate::imaging::encode::render_text("© Studio", 38.0).unwrap();
        assert_eq!(mark, repeat);
        assert!(mark.width() > 80);
        assert!(mark.pixels().any(|pixel| pixel.0 == [255; 4]));
        assert!(mark.pixels().any(|pixel| pixel[3] > 0 && pixel[3] < 255));
        assert!(mark.pixels().any(|pixel| pixel[3] == 0));
    }
}
