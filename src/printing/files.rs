use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use flate2::{Compression, write::ZlibEncoder};
use jpeg_encoder::{ColorType, Encoder, PixelDensity};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref};

use super::{DPI, Job, check_cancel};
use crate::export::Item;
use crate::imaging::proof::Space;
use crate::save_copy::ExistingFile;

pub(super) fn pdf(job: &Job, deep: bool, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    let mut next = Ref::new(1);
    let root = next.bump();
    let tree = next.bump();
    let profile_ref = next.bump();
    let mut pdf = Pdf::new();
    pdf.set_version(1, 7);
    pdf.catalog(root).pages(tree);
    let mut profile = pdf.icc_profile(profile_ref, job.colours.icc());
    profile.n(job.colours.channels() as i32);
    match job.colours.space() {
        Space::Gray => profile.alternate().device_gray(),
        Space::Rgb => profile.alternate().device_rgb(),
        Space::Cmyk => profile.alternate().device_cmyk(),
    }
    profile.finish();

    let (w, h) = job.spec.points();
    let (w, h) = (w as f32, h as f32);
    let name = Name(b"PageImage");
    let mut pages = Vec::with_capacity(job.pages());
    for index in 0..job.pages() {
        let sheet = job.page(index, DPI, cancel)?;
        let (width, height) = sheet.dimensions();
        let samples = job.colours.device_samples(sheet);
        let stride = width as usize * job.colours.channels();
        let mut zlib = ZlibEncoder::new(Vec::new(), Compression::fast());
        let mut row = Vec::with_capacity(stride * if deep { 2 } else { 1 });
        for values in samples.chunks_exact(stride) {
            check_cancel(cancel)?;
            if deep {
                row.extend(values.iter().flat_map(|v| v.to_be_bytes()));
            } else {
                row.extend(values.iter().copied().map(crate::imaging::encode::sample8));
            }
            zlib.write_all(&row).map_err(io)?;
            row.clear();
        }
        let data = zlib.finish().map_err(io)?;
        let image_id = next.bump();
        let content_id = next.bump();
        let page_id = next.bump();
        let mut image = pdf.image_xobject(image_id, &data);
        image.filter(Filter::FlateDecode);
        image.width(width as i32).height(height as i32);
        image.color_space().icc_based(profile_ref);
        image.bits_per_component(if deep { 16 } else { 8 });
        image.finish();

        let mut content = Content::new();
        content.transform([w, 0.0, 0.0, h, 0.0, 0.0]).x_object(name);
        pdf.stream(content_id, &content.finish());
        let mut page = pdf.page(page_id);
        page.parent(tree)
            .media_box(Rect::new(0.0, 0.0, w, h))
            .contents(content_id);
        page.resources().x_objects().pair(name, image_id);
        page.finish();
        pages.push(page_id);
    }
    pdf.pages(tree).count(pages.len() as i32).kids(pages);
    check_cancel(cancel)?;
    Ok(pdf.finish())
}

fn jpeg(job: &Job, index: usize, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    let page = job.page(index, DPI, cancel)?;
    let (width, height) = page.dimensions();
    let colour = match job.colours.space() {
        Space::Gray => ColorType::Luma,
        Space::Rgb => ColorType::Rgb,
        Space::Cmyk => ColorType::Cmyk,
    };
    let samples: Vec<u8> = job
        .colours
        .device_samples(page)
        .into_iter()
        .map(crate::imaging::encode::sample8)
        .collect();
    check_cancel(cancel)?;
    let mut output = Vec::new();
    let mut encoder = Encoder::new(&mut output, 96);
    encoder.set_density(PixelDensity::dpi(DPI));
    encoder
        .add_icc_profile(job.colours.icc())
        .map_err(|error| error.to_string())?;
    encoder
        .encode(&samples, width as u16, height as u16, colour)
        .map_err(|error| error.to_string())?;
    Ok(output)
}

pub(super) struct FileTarget {
    path: PathBuf,
    replacement: Option<ExistingFile>,
}

impl FileTarget {
    pub(super) fn new(mut path: PathBuf, is_pdf: bool, items: &[Item]) -> Result<Self, String> {
        let extensions: &[&str] = if is_pdf { &["pdf"] } else { &["jpg", "jpeg"] };
        let replacement = match path.extension() {
            Some(ext)
                if extensions
                    .iter()
                    .any(|suffix| ext.eq_ignore_ascii_case(suffix)) =>
            {
                ExistingFile::at(&path)?
            }
            None => {
                path.set_extension(extensions[0]);
                None
            }
            _ => {
                return Err(format!(
                    "Use the .{} extension for these pages.",
                    extensions[0]
                ));
            }
        };
        let destination = path.canonicalize().ok();
        if items
            .iter()
            .filter_map(Item::original_path)
            .any(|original| {
                original == path
                    || destination.is_some() && original.canonicalize().ok() == destination
            })
        {
            return Err("Choose a different name or folder to keep the original photo.".into());
        }
        Ok(Self { path, replacement })
    }

    fn write(self, bytes: &[u8], cancel: &AtomicBool) -> Result<PathBuf, String> {
        let folder = self.path.parent().ok_or("Choose a destination folder.")?;
        let mut file = tempfile::NamedTempFile::new_in(folder).map_err(io)?;
        file.write_all(bytes).map_err(io)?;
        check_cancel(cancel)?;
        ExistingFile::persist(&self.path, self.replacement, file)?;
        Ok(self.path)
    }
}

pub(super) enum Destination {
    Pdf(FileTarget, bool),
    Jpeg(FileTarget),
    JpegFolder(PathBuf),
}

impl Destination {
    pub(super) fn save(self, job: &Job, cancel: &AtomicBool) -> Result<PathBuf, String> {
        match self {
            Self::Pdf(target, deep) => target.write(&pdf(job, deep, cancel)?, cancel),
            Self::Jpeg(target) => target.write(&jpeg(job, 0, cancel)?, cancel),
            Self::JpegFolder(folder) => jpeg_pages(job, &folder, cancel),
        }
    }
}

fn jpeg_pages(job: &Job, folder: &Path, cancel: &AtomicBool) -> Result<PathBuf, String> {
    let staging = tempfile::Builder::new()
        .prefix(".laika-print-")
        .tempdir_in(folder)
        .map_err(io)?;
    let mut names = Vec::with_capacity(job.pages());
    for index in 0..job.pages() {
        let name = format!("Page {:03}.jpg", index + 1);
        std::fs::write(staging.path().join(&name), jpeg(job, index, cancel)?).map_err(io)?;
        names.push(name);
    }
    check_cancel(cancel)?;
    let mut count = 1;
    let destination = loop {
        let name = if count == 1 {
            "Print Pages".to_owned()
        } else {
            format!("Print Pages ({count})")
        };
        let path = folder.join(name);
        match std::fs::create_dir(&path) {
            Ok(()) => break path,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => count += 1,
            Err(error) => return Err(io(error)),
        }
    };
    for (index, name) in names.iter().enumerate() {
        let path = destination.join(name);
        let result = std::fs::File::open(staging.path().join(name)).and_then(|mut source| {
            let mut target = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            let result = std::io::copy(&mut source, &mut target);
            if result.is_err() {
                drop(target);
                let _ = std::fs::remove_file(&path);
            }
            result
        });
        if let Err(error) = result {
            for own in &names[..index] {
                let _ = std::fs::remove_file(destination.join(own));
            }
            let _ = std::fs::remove_dir(&destination);
            return Err(io(error));
        }
    }
    Ok(destination)
}

fn io(error: std::io::Error) -> String {
    error.to_string()
}
