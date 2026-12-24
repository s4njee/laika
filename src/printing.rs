//! Shared page composition for print, PDF, JPEG and the layout preview.

mod dialog;
mod files;
mod system;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::export::{self, ExportSettings, Item};
use crate::imaging::{
    lettering::{self, Alignment, Style},
    output::{self, ColorSpace, Resize, Rgb16, SharpenAmount, SharpenFor},
    proof::{Intent, PrintProfile, Space},
    space::{self, Reader},
};

const DPI: u16 = 300;
const PREVIEW_DPI: u16 = 72;
const POINTS_PER_MM: f64 = 72.0 / 25.4;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Paper {
    #[default]
    Letter,
    A4,
    Legal,
    A3,
}

impl Paper {
    pub(crate) const OPTIONS: &[(&str, &str)] = &[
        ("letter", "US Letter"),
        ("a4", "A4"),
        ("legal", "US Legal"),
        ("a3", "A3"),
    ];

    fn from_id(id: &str) -> Self {
        match id {
            "a4" => Self::A4,
            "legal" => Self::Legal,
            "a3" => Self::A3,
            _ => Self::Letter,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Letter => "letter",
            Self::A4 => "a4",
            Self::Legal => "legal",
            Self::A3 => "a3",
        }
    }

    fn points(self) -> (f64, f64) {
        match self {
            Self::Letter => (612.0, 792.0),
            Self::Legal => (612.0, 1008.0),
            Self::A4 => (210.0 * POINTS_PER_MM, 297.0 * POINTS_PER_MM),
            Self::A3 => (297.0 * POINTS_PER_MM, 420.0 * POINTS_PER_MM),
        }
    }
}

pub(crate) const PAPER_OPTIONS: &[(&str, &str)] = Paper::OPTIONS;
pub(crate) const SHARPEN_OPTIONS: &[(&str, &str)] = &[
    ("none", "Off"),
    ("matte", "Matte Paper"),
    ("glossy", "Glossy Paper"),
];
pub(crate) const INTENT_OPTIONS: &[(&str, &str)] = &[
    ("perceptual", "Perceptual"),
    ("relative", "Relative Colorimetric"),
];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Caption {
    #[default]
    Photo,
    FileName,
    None,
}

impl Caption {
    fn text(self, item: &Item) -> &str {
        match self {
            Self::Photo if !item.fields.caption.trim().is_empty() => &item.fields.caption,
            Self::Photo if !item.fields.title.trim().is_empty() => &item.fields.title,
            Self::Photo | Self::FileName => &item.name,
            Self::None => "",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Spec {
    paper: Paper,
    landscape: bool,
    margin_mm: u16,
    columns: u8,
    rows: u8,
    caption: Caption,
    profile: Option<PathBuf>,
    intent: Intent,
    compensate: bool,
    sharpen: Option<SharpenFor>,
}

impl Spec {
    fn points(&self) -> (f64, f64) {
        let (w, h) = self.paper.points();
        if self.landscape { (h, w) } else { (w, h) }
    }

    fn per_page(&self) -> usize {
        usize::from(self.columns) * usize::from(self.rows)
    }

    fn pages(&self, photos: usize) -> usize {
        photos.div_ceil(self.per_page())
    }

    fn grid(&self, dpi: u16) -> Result<Grid, String> {
        let (w, h) = self.points();
        let margin = f64::from(self.margin_mm) * POINTS_PER_MM;
        let (cols, rows) = (f64::from(self.columns), f64::from(self.rows));
        let gutter = 3.0 * POINTS_PER_MM;
        let cell_w = (w - 2.0 * margin - (cols - 1.0) * gutter) / cols;
        let cell_h = (h - 2.0 * margin - (rows - 1.0) * gutter) / rows;
        let caption = if self.caption == Caption::None {
            0.0
        } else {
            26.0
        };
        if cell_w < 24.0 || cell_h - caption < 24.0 {
            return Err("There is too little space for the photos. Reduce the margins or the number of rows and columns.".into());
        }
        let px = |points: f64| (points * f64::from(dpi) / 72.0).round() as u32;
        Ok(Grid {
            size: (px(w), px(h)),
            caption_height: px(caption),
            cells: (0..self.per_page())
                .map(|index| {
                    let x = margin + (index % usize::from(self.columns)) as f64 * (cell_w + gutter);
                    let y = margin + (index / usize::from(self.columns)) as f64 * (cell_h + gutter);
                    Cell {
                        x: px(x),
                        y: px(y),
                        width: px(x + cell_w) - px(x),
                        height: px(y + cell_h) - px(y),
                    }
                })
                .collect(),
        })
    }
}

struct Grid {
    size: (u32, u32),
    caption_height: u32,
    cells: Vec<Cell>,
}

struct Cell {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

struct Job {
    spec: Spec,
    photos: Arc<[Item]>,
    colours: Colours,
}

impl Job {
    fn new(spec: Spec, photos: Arc<[Item]>) -> Result<Self, String> {
        spec.grid(DPI)?;
        let colours = Colours::new(&spec)?;
        Ok(Self {
            spec,
            photos,
            colours,
        })
    }

    fn pages(&self) -> usize {
        self.spec.pages(self.photos.len())
    }

    fn page(&self, page: usize, dpi: u16, cancel: &AtomicBool) -> Result<Rgb16, String> {
        let grid = self.spec.grid(dpi)?;
        let (width, height) = grid.size;
        let mut sheet = Rgb16::from_pixel(width, height, image::Rgb([u16::MAX; 3]));
        let working = self.colours.working();
        let start = page * self.spec.per_page();
        for (cell, item) in grid.cells.iter().zip(self.photos.iter().skip(start)) {
            check_cancel(cancel)?;
            let photo_height = cell.height - grid.caption_height;
            let settings = ExportSettings {
                color_space: working,
                resize: Some(Resize::Dimensions(cell.width, photo_height)),
                dont_enlarge: false,
                sharpen: self
                    .spec
                    .sharpen
                    .map(|target| (target, SharpenAmount::Standard)),
                ..Default::default()
            };
            let photo = if dpi == PREVIEW_DPI {
                export::render_preview(item, &settings, cancel, 1400)
            } else {
                export::render(item, &settings, cancel)
            }
            .map_err(|error| format!("Couldn’t lay out “{}”. {error}", item.name))?;
            let x = cell.x + cell.width.saturating_sub(photo.width()) / 2;
            let y = cell.y + photo_height.saturating_sub(photo.height()) / 2;
            image::imageops::replace(&mut sheet, &photo, i64::from(x), i64::from(y));

            if grid.caption_height != 0 {
                let top = if self.spec.per_page() == 1 {
                    y + photo.height()
                } else {
                    cell.y + photo_height
                };
                let gap = (f32::from(dpi) / 24.0).round() as u32;
                let style = Style {
                    family: lettering::DEFAULT_FONT,
                    size: 9.0 * f32::from(dpi) / 72.0,
                    colour: [38, 38, 38, 255],
                    alignment: Alignment::Centre,
                    shadow: false,
                };
                let caption = self
                    .spec
                    .caption
                    .text(item)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if let Some(mut label) = lettering::rasterise_caption(
                    &caption,
                    style,
                    (cell.width, grid.caption_height - gap),
                ) {
                    let label_width = label.width() as usize;
                    space::Target::of(working).convert_rgba(&mut label, label_width);
                    output::composite_at(
                        &mut sheet,
                        &label,
                        i64::from(cell.x),
                        i64::from(top + gap),
                        1.0,
                        false,
                    );
                }
            }
        }
        Ok(sheet)
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        Err("Cancelled.".into())
    } else {
        Ok(())
    }
}

struct Colours {
    printer: Option<(PrintProfile, Reader)>,
    srgb: Vec<u8>,
}

impl Colours {
    fn new(spec: &Spec) -> Result<Self, String> {
        let srgb = space::named_icc(ColorSpace::Srgb).ok_or("The sRGB profile is unavailable.")?;
        let printer = spec
            .profile
            .as_ref()
            .map(|path| {
                let profile =
                    PrintProfile::load(path, spec.intent, spec.compensate).map_err(|error| {
                        format!(
                            "Couldn’t use the printer profile “{}”. {error}",
                            path.display()
                        )
                    })?;
                let working = space::named_icc(ColorSpace::ProPhoto)
                    .and_then(|icc| Reader::of(&icc))
                    .ok_or("The print working profile is unavailable.")?;
                Ok::<_, String>((profile, working))
            })
            .transpose()?;
        Ok(Self { printer, srgb })
    }

    fn working(&self) -> ColorSpace {
        if self.printer.is_some() {
            ColorSpace::ProPhoto
        } else {
            ColorSpace::Srgb
        }
    }

    fn space(&self) -> Space {
        self.printer
            .as_ref()
            .map_or(Space::Rgb, |(profile, _)| profile.space())
    }

    fn channels(&self) -> usize {
        match self.space() {
            Space::Gray => 1,
            Space::Rgb => 3,
            Space::Cmyk => 4,
        }
    }

    fn icc(&self) -> &[u8] {
        self.printer
            .as_ref()
            .map_or(&self.srgb, |(profile, _)| &profile.icc)
    }

    fn device_samples(&self, page: Rgb16) -> Vec<u16> {
        let Some((profile, working)) = &self.printer else {
            return page.into_raw();
        };
        let channels = self.channels();
        let stride = page.width() as usize;
        let mut values = vec![0; stride * page.height() as usize * channels];
        crate::imaging::par_lines(&mut values, stride * channels, |row, out| {
            let source = &page.as_raw()[row * stride * 3..];
            for (rgb, samples) in source.chunks_exact(3).zip(out.chunks_exact_mut(channels)) {
                let pixel = [rgb[0], rgb[1], rgb[2]];
                let codes = if pixel == [u16::MAX; 3] {
                    // Unprinted margins are paper white, including no ink on CMYK devices.
                    [if channels == 4 { 0 } else { u16::MAX }; 4]
                } else {
                    profile.samples(working.linear(pixel))
                };
                samples.copy_from_slice(&codes[..channels]);
            }
        });
        values
    }

    fn screen_rgb(&self, page: Rgb16) -> Vec<u8> {
        let Some((profile, working)) = &self.printer else {
            return page
                .into_raw()
                .into_iter()
                .map(crate::imaging::encode::sample8)
                .collect();
        };
        let stride = page.width() as usize * 3;
        let mut bytes = vec![0; page.as_raw().len()];
        crate::imaging::par_lines(&mut bytes, stride, |row, out| {
            let source = &page.as_raw()[row * stride..];
            for (rgb, samples) in source.chunks_exact(3).zip(out.chunks_exact_mut(3)) {
                let pixel = [rgb[0], rgb[1], rgb[2]];
                let code = if pixel == [u16::MAX; 3] {
                    [255; 3]
                } else {
                    profile.preview(profile.samples(working.linear(pixel)))
                };
                samples.copy_from_slice(&code);
            }
        });
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Spec {
        Spec {
            paper: Paper::Letter,
            landscape: false,
            margin_mm: 12,
            columns: 4,
            rows: 5,
            caption: Caption::Photo,
            profile: None,
            intent: Intent::Relative,
            compensate: true,
            sharpen: None,
        }
    }

    fn fixture(path: &std::path::Path) -> Item {
        image::RgbImage::from_fn(160, 112, |x, y| {
            image::Rgb([30 + x as u8, 65, 80 + y as u8])
        })
        .save(path)
        .unwrap();
        let mut photo = crate::catalog::Catalog::sample().photos()[0].clone();
        photo.origin = crate::catalog::Origin::File { path: path.into() };
        photo.settings = Default::default();
        photo.caption = "A caption under each photo".into();
        Item::of(&photo)
    }

    #[test]
    fn print_contact_sheet_keeps_twenty_cells_inside_the_physical_margins() {
        let mut spec = spec();
        assert_eq!(spec.pages(20), 1);
        assert_eq!(spec.pages(21), 2);
        let preview = spec.grid(PREVIEW_DPI).unwrap();
        let full = spec.grid(DPI).unwrap();
        assert_eq!(preview.size, (612, 792));
        assert_eq!(full.size, (2550, 3300));
        assert_eq!(full.cells.len(), 20);
        for (index, (small, large)) in preview.cells.iter().zip(&full.cells).enumerate() {
            assert!((f64::from(small.x) * 300.0 / 72.0 - f64::from(large.x)).abs() < 3.0);
            assert!((f64::from(small.y) * 300.0 / 72.0 - f64::from(large.y)).abs() < 3.0);
            assert!(large.x >= 142 && large.x + large.width <= 2550 - 142);
            assert!(large.y >= 142 && large.y + large.height <= 3300 - 142);
            if index % 4 < 3 {
                assert!(large.x + large.width < full.cells[index + 1].x);
            }
        }
        spec.paper = Paper::A4;
        spec.landscape = true;
        assert_eq!(spec.grid(DPI).unwrap().size, (3508, 2480));
        spec.margin_mm = 60;
        spec.rows = 10;
        assert!(spec.grid(DPI).is_err());
    }

    #[test]
    fn print_pdf_and_jpeg_preserve_page_order_and_size() {
        use image::ImageDecoder;

        let dir = tempfile::tempdir().unwrap();
        let item = fixture(&dir.path().join("source.png"));
        let mut spec = spec();
        let icc_path = dir.path().join("Display P3.icc");
        let icc = space::named_icc(ColorSpace::DisplayP3).unwrap();
        std::fs::write(&icc_path, &icc).unwrap();
        spec.profile = Some(icc_path);
        let job = Job::new(spec, vec![item; 21].into()).unwrap();
        let cancel = AtomicBool::new(false);
        assert_eq!(job.pages(), 2);
        let first = job.page(0, PREVIEW_DPI, &cancel).unwrap();
        let final_page = job.page(1, PREVIEW_DPI, &cancel).unwrap();
        let grid = job.spec.grid(PREVIEW_DPI).unwrap();
        for (index, cell) in grid.cells.iter().enumerate() {
            let point = (
                cell.x + cell.width / 2,
                cell.y + (cell.height - grid.caption_height) / 2,
            );
            assert_ne!(first.get_pixel(point.0, point.1).0, [u16::MAX; 3]);
            assert_eq!(
                final_page.get_pixel(point.0, point.1).0 == [u16::MAX; 3],
                index > 0
            );
        }
        let pdf = files::pdf(&job, true, &cancel).unwrap();
        let has = |token: &[u8]| pdf.windows(token.len()).any(|chunk| chunk == token);
        assert!(pdf.starts_with(b"%PDF-1.7"));
        for token in [
            b"/Count 2".as_slice(),
            b"/MediaBox [0 0 612 792]",
            b"/BitsPerComponent 16",
            b"/ICCBased",
        ] {
            assert!(has(token), "missing {}", String::from_utf8_lossy(token));
        }
        let folder = files::Destination::JpegFolder(dir.path().into())
            .save(&job, &cancel)
            .unwrap();
        for name in ["Page 001.jpg", "Page 002.jpg"] {
            let file = std::io::BufReader::new(std::fs::File::open(folder.join(name)).unwrap());
            let mut jpeg = image::codecs::jpeg::JpegDecoder::new(file).unwrap();
            assert_eq!(jpeg.dimensions(), (2550, 3300));
            assert_eq!(jpeg.icc_profile().unwrap(), Some(icc.clone()));
        }
        cancel.store(true, Ordering::Relaxed);
        assert!(
            files::Destination::JpegFolder(dir.path().into())
                .save(&job, &cancel)
                .is_err()
        );
        assert!(!dir.path().join("Print Pages (2)").exists());
    }
}
