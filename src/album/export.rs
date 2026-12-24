//! Disk export and browser preview for an Album. Both publish the same standalone document.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use gpui_pre::{
    AnyElement, Context, IntoElement, PathPromptOptions, PromptButton, PromptLevel, Window, div,
    prelude::*,
};
use mkit::button::{Button, Size, Variant};
use tempfile::TempDir;

mod estimate;
mod manifest;
pub(super) use estimate::{Estimate, estimate};
use manifest::{Entry, Manifest, Stamp};

use super::{
    Album, Cell, Exported, html,
    module::{TrayFilter, album_title},
    layout::Span,
    output::{FULL_JPEG_EDGE, Formats, FullSize, Names, Settings},
    page::{MetaPhoto, expand_meta},
};
use crate::{
    activity::{Failure, Meter, Note},
    app::{Laika, Module},
    catalog::Catalog,
    export::{self, ExportSettings, Item, Progress},
    imaging::{
        encode::Format,
        output::{self as pixels, Resize, Rgb16},
    },
    smart_preview::Proxies,
    ui,
    workspace::Edge,
};

#[derive(Default)]
pub(crate) struct Output {
    busy: bool,
    preview: Option<Arc<TempDir>>,
}

#[derive(Clone, Copy)]
enum Mode {
    Export,
    ReExport,
    SingleFile,
    Preview,
}

impl Mode {
    fn title(self) -> &'static str {
        match self {
            Self::Export => "Export Album",
            Self::ReExport => "Re-export Album",
            Self::SingleFile => "Export Single HTML File",
            Self::Preview => "Preview Album",
        }
    }
}

struct Photo {
    cell: Cell,
    item: Item,
    caption: String,
    aspect: f32,
    template_span: Span,
    meta: MetaPhoto,
}

pub(super) struct Request {
    album: Album,
    name: String,
    title: String,
    lang: String,
    photos: Vec<Photo>,
    proxies: Option<Proxies>,
}

impl Request {
    fn new(catalog: &Catalog, album: &Album, name: String, title: String, lang: String) -> Self {
        let photos = album
            .cells
            .iter()
            .filter(|cell| cell.placed && catalog.contains(cell.photo))
            .enumerate()
            .map(|(index, cell)| {
                let photo = catalog.photo(cell.photo);
                Photo {
                    cell: cell.clone(),
                    item: Item::from_catalog(catalog, cell.photo),
                    caption: album.caption(cell, photo).to_owned(),
                    aspect: photo.display_aspect(),
                    template_span: album.layout_template().span(index),
                    meta: MetaPhoto::new(
                        photo,
                        &catalog.saved_places,
                        album.page.meta.contains("{places}"),
                    ),
                }
            })
            .collect();
        Self {
            album: album.clone(),
            name,
            title,
            lang,
            photos,
            proxies: None,
        }
    }

    pub(super) fn from_app(app: &Laika) -> Option<Self> {
        let album = app.active_album()?;
        let name = app
            .catalog
            .collection(&album.collection)
            .map_or("Album", |collection| collection.name.as_str());
        let mut request = Self::new(
            &app.catalog,
            album,
            name.into(),
            album_title(album, app).into(),
            system_language(),
        );
        for photo in &mut request.photos {
            photo.item = Item::from_app(app, photo.cell.photo);
        }
        request.proxies = Some(Proxies::at(app.smart_preview_folder()));
        Some(request)
    }

    fn matches(&self, app: &Laika) -> bool {
        let Some(album) = app.catalog.albums.get(&self.album.collection) else {
            return false;
        };
        album == &self.album
            && app
                .catalog
                .collection(&album.collection)
                .is_some_and(|c| c.name == self.name)
            && self.photos.iter().all(|entry| {
                let id = entry.cell.photo;
                if !app.catalog.contains(id) {
                    return false;
                }
                let photo = app.catalog.photo(id);
                let current = Item::from_app(app, id);
                photo.origin == entry.item.origin
                    && photo.settings == entry.item.settings
                    && photo.white() == entry.item.white
                    && current.name == entry.item.name
                    && current.capture_date == entry.item.capture_date
                    && current.date_order == entry.item.date_order
                    && current.private_location == entry.item.private_location
                    && current.fields == entry.item.fields
                    && album.caption(&entry.cell, photo) == entry.caption
                    && photo.display_aspect() == entry.aspect
                    && MetaPhoto::new(
                        photo,
                        &app.catalog.saved_places,
                        album.page.meta.contains("{places}"),
                    ) == entry.meta
            })
    }
}

enum Destination {
    Export(PathBuf),
    ReExport(PathBuf),
    SingleFile(PathBuf),
    Preview(Arc<TempDir>),
}

impl Destination {
    fn parent(&self) -> &Path {
        match self {
            Self::Export(parent) => parent,
            Self::ReExport(folder) | Self::SingleFile(folder) => folder.parent().unwrap_or(folder),
            Self::Preview(folder) => folder.path(),
        }
    }

    fn mode(&self) -> Mode {
        match self {
            Self::Export(_) => Mode::Export,
            Self::ReExport(_) => Mode::ReExport,
            Self::SingleFile(_) => Mode::SingleFile,
            Self::Preview(_) => Mode::Preview,
        }
    }
}

struct Finished {
    folder: PathBuf,
    preview_notes: Vec<Note>,
    originals_replaced: usize,
    reused: usize,
    photos: usize,
    skipped: Vec<Failure>,
    files_written: usize,
    total_bytes: u64,
}

/// The publishing service uses the same staged folder and manifest as Re-export.
pub(crate) struct PublishAlbum(Request);

impl PublishAlbum {
    pub(crate) fn from_app(app: &Laika) -> Option<Self> {
        let request = Request::from_app(app)?;
        (!request.photos.is_empty()).then_some(Self(request))
    }

    pub(crate) fn prepare(
        &self,
        folder: PathBuf,
        progress: &Progress,
    ) -> std::result::Result<Option<(PathBuf, Vec<String>)>, Vec<Failure>> {
        progress.total.store(self.0.photos.len(), Ordering::Relaxed);
        let Some(finished) = run(&self.0, &Destination::ReExport(folder), progress).map_err(|error| error.0)? else {
            return Ok(None);
        };
        if !finished.skipped.is_empty() {
            return Err(finished.skipped);
        }
        let images = finished.folder.join("images");
        let assets = Manifest::read(&images)
            .map_err(|error| vec![destination_failure(images.clone(), error)])?
            .ok_or_else(|| vec![Failure::file(images, "The prepared album has no image manifest.")])?;
        let mut files: Vec<String> = assets.photos.values()
            .flat_map(|entry| entry.files.keys().map(|name| format!("images/{name}")))
            .collect();
        files.sort_unstable();
        files.push("index.html".into());
        Ok(Some((finished.folder, files)))
    }
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct ImageFiles {
    sources: Vec<html::ImageSource>,
    dimensions: (u32, u32),
    full_image: Option<html::FullImage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    social_jpeg: Option<String>,
    original_replaced: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preview_edge: Option<u32>,
}

#[derive(Debug)]
struct ExportFailure(Vec<Failure>);

impl From<Failure> for ExportFailure {
    fn from(failure: Failure) -> Self {
        Self(vec![failure])
    }
}

type Result = std::result::Result<Option<Finished>, ExportFailure>;

enum PhotoError {
    Image(String),
    Output(io::Error),
}

impl From<String> for PhotoError {
    fn from(error: String) -> Self {
        Self::Image(error)
    }
}

enum AssetData<'a> {
    Encoded(&'a [u8]),
    Original(&'a Path),
}

fn destination_failure(path: PathBuf, error: io::Error) -> Failure {
    let reason = match error.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            "The export folder is not writable.".into()
        }
        io::ErrorKind::StorageFull => "The destination disk is full.".into(),
        io::ErrorKind::QuotaExceeded => "The destination disk quota was exceeded.".into(),
        io::ErrorKind::NotADirectory => "The export location is not a folder.".into(),
        _ => error.to_string(),
    };
    Failure::file(path, reason)
}

fn run(request: &Request, destination: &Destination, progress: &Progress) -> Result {
    if progress.cancelled() {
        return Ok(None);
    }
    let parent = fs::canonicalize(destination.parent())
        .map_err(|error| destination_failure(destination.parent().to_owned(), error))?;
    let fail = |error: io::Error| destination_failure(parent.clone(), error);
    let single_file = match destination {
        Destination::SingleFile(path) => {
            let path = parent.join(path.file_name().ok_or_else(|| fail(io::Error::other("Invalid HTML filename")))?);
            match fs::symlink_metadata(&path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(destination_failure(path, error).into()),
                Ok(_) => return Err(destination_failure(path, io::Error::new(io::ErrorKind::AlreadyExists,
                    "An item with this name already exists. Export to a new filename.")).into()),
            }
            Some(path)
        }
        _ => None,
    };
    let selected = match destination {
        Destination::SingleFile(_) => None,
        Destination::Preview(_) => Some(parent.join("album")),
        Destination::ReExport(folder) => {
            let name = folder
                .file_name()
                .ok_or_else(|| fail(io::Error::other("Invalid album folder")))?;
            Some(parent.join(name))
        }
        Destination::Export(_) => request
            .album
            .exported
            .as_ref()
            .map(|export| &export.folder)
            .filter(|path| path.parent() == Some(parent.as_path()) && owned_album(path))
            .cloned(),
    };
    let existing = if let Some(folder) = &selected {
        match fs::symlink_metadata(folder) {
            Ok(_) if owned_album(folder) => Some(Existing::open(folder).map_err(fail)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(fail(error).into()),
            Ok(_) => {
                return Err(
                    Failure::file(folder.clone(), "The folder is no longer a Laika album").into(),
                );
            }
        }
    } else {
        None
    };
    let stage = tempfile::Builder::new()
        .prefix(".laika-album-")
        .tempdir_in(&parent)
        .map_err(fail)?;
    let staged_album = stage.path().join("album");
    let images = staged_album.join("images");
    fs::create_dir_all(&images).map_err(fail)?;
    let reserved = stage.path().join("names");
    fs::create_dir(&reserved).map_err(fail)?;

    let standalone_settings = single_file.as_ref().map(|_| {
        let mut settings = request.album.output.clone();
        settings.widths.clear();
        if settings.formats == Formats::Modern {
            settings.formats = Formats::Jpeg;
        }
        settings
    });
    let settings = standalone_settings.as_ref().unwrap_or(&request.album.output);
    let output_inputs = manifest::output_inputs(settings);
    let needs_social_jpeg = single_file.is_none()
        && html::published_url(&request.album.page.published_url).is_some()
        && !settings.formats.files().contains(&Format::Jpeg);
    let mut next = Manifest::default();
    let mut generated = Vec::new();
    let mut files = Vec::new();
    let mut stems = HashSet::new();
    if let Some(previous) = &existing {
        for entry in fs::read_dir(previous.images()).map_err(fail)? {
            let name = entry.map_err(fail)?.file_name();
            if let Some(stem) = name.to_str().and_then(manifest::stem) {
                stems.insert(stem.to_lowercase());
            }
        }
    }
    let mut preview_notes = Vec::new();
    let mut originals_replaced = 0;
    let mut skipped = Vec::new();
    for (index, photo) in request.photos.iter().enumerate() {
        if progress.cancelled() {
            return Ok(None);
        }
        let id = photo.cell.photo;
        let name = photo_stem(settings, &photo.item, index + 1);
        let proxies = request.proxies.as_ref();
        let (inputs, uses_preview) =
            manifest::photo_inputs(photo, settings, &output_inputs, &name, proxies);
        let social_jpeg = needs_social_jpeg && next.photos.is_empty();
        let cached = existing.as_ref().and_then(|previous| {
            let entry = previous.manifest.as_ref()?.photos.get(&id)?;
            (entry.images.preview_edge.is_some() == uses_preview
                && entry.images.social_jpeg.is_some() == social_jpeg
                && entry.reusable(&inputs, &previous.images()))
            .then_some(entry)
        });
        let entry = if let Some(entry) = cached {
            entry.clone()
        } else {
            let stem = unique_stem(&name, &reserved, &mut stems).map_err(fail)?;
            let mut names = Vec::new();
            let written = encode_photo(
                photo,
                settings,
                &stem,
                progress,
                proxies,
                social_jpeg,
                &mut |name, data| {
                    let target = images.join(name);
                    match data {
                        AssetData::Encoded(bytes) => fs::write(target, bytes)?,
                        AssetData::Original(path) => {
                            fs::copy(path, target)?;
                        }
                    }
                    names.push(name.to_owned());
                    Ok(())
                },
            );
            if progress.cancelled() {
                return Ok(None);
            }
            let written = match written {
                Ok(written) => written,
                Err(PhotoError::Image(error)) => {
                    for name in names {
                        fs::remove_file(images.join(name)).map_err(fail)?;
                    }
                    skipped.push(Failure::new(
                        photo.item.photo,
                        photo.item.name.clone(),
                        error,
                    ));
                    progress.done.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                Err(PhotoError::Output(error)) => return Err(fail(error).into()),
            };
            generated.push(id);
            Entry::new(inputs, written, names, &images).map_err(fail)?
        };
        originals_replaced += usize::from(entry.images.original_replaced);
        if let Some(edge) = entry.images.preview_edge {
            preview_notes.push(Note {
                subject: photo.item.name.clone(),
                detail: format!("Exported from a smart preview · maximum long edge {edge} px"),
            });
        }
        files.extend(entry.files.keys().cloned());
        next.photos.insert(id, entry);
        progress.done.fetch_add(1, Ordering::Relaxed);
    }

    if next.photos.is_empty() {
        return Err(ExportFailure(skipped));
    }
    let embedded = if single_file.is_some() {
        let mut assets = HashMap::new();
        for file in &files {
            if progress.cancelled() {
                return Ok(None);
            }
            let bytes = fs::read(images.join(file)).map_err(fail)?;
            let mime = match file.rsplit_once('.').map(|(_, extension)| extension) {
                Some("jpg" | "jpeg") => "image/jpeg",
                Some("png") => "image/png",
                Some("gif") => "image/gif",
                Some("webp") => "image/webp",
                Some("avif") => "image/avif",
                _ => "application/octet-stream",
            };
            assets.insert(file.clone(), format!("data:{mime};base64,{}", STANDARD.encode(bytes)));
        }
        Some(assets)
    } else {
        None
    };
    let document = render_document(request, &next, if single_file.is_some() { &[] } else { &files }, embedded.as_ref());
    drop(embedded);
    let image_bytes = next
        .photos
        .values()
        .flat_map(|entry| entry.files.values())
        .map(|asset| asset.stamp.bytes())
        .sum::<u64>();
    let files_generated: usize = generated.iter().map(|id| next.photos[id].files.len()).sum();
    let photos = next.photos.len();
    let pending_index = stage.path().join("index.html.tmp");
    let mut index = fs::File::create(&pending_index).map_err(fail)?;
    index.write_all(document.as_bytes()).map_err(fail)?;
    index.sync_all().map_err(fail)?;
    drop(index);
    if progress.cancelled() {
        return Ok(None);
    }

    if let Some(target) = single_file {
        // Publish the complete file without replacing a destination created during encoding.
        tempfile::TempPath::try_from_path(pending_index)
            .map_err(fail)?
            .persist_noclobber(&target)
            .map_err(|error| destination_failure(target.clone(), error.error))?;
        return Ok(Some(Finished {
            folder: target, preview_notes, originals_replaced,
            reused: 0, photos, skipped, files_written: 1,
            total_bytes: document.len() as u64,
        }));
    }

    let (target, manifest_bytes, manifest_written) = if let Some(previous) = existing {
        let (bytes, written) = previous
            .publish(&stage, &images, &pending_index, next, &generated)
            .map_err(|error| destination_failure(previous.folder.clone(), error))?;
        (previous.folder, bytes, written)
    } else {
        let manifest_bytes = next.write(&images.join(manifest::FILE)).map_err(fail)?;
        fs::rename(pending_index, staged_album.join("index.html")).map_err(fail)?;
        if progress.cancelled() {
            return Ok(None);
        }
        let target = match selected {
            Some(path) => {
                fs::create_dir(&path).map_err(fail)?;
                path
            }
            None => reserve_destination(&parent, &slug(&request.name)).map_err(fail)?,
        };
        if let Err(error) = fs::rename(staged_album, &target) {
            let _ = fs::remove_dir(&target);
            return Err(destination_failure(target, error).into());
        }
        (target, manifest_bytes, true)
    };
    Ok(Some(Finished {
        folder: target,
        preview_notes,
        originals_replaced,
        reused: photos - generated.len(),
        photos,
        skipped,
        files_written: files_generated + 1 + usize::from(manifest_written),
        total_bytes: image_bytes + document.len() as u64 + manifest_bytes,
    }))
}

fn album_document(request: &Request, manifest: &Manifest, files: &[String]) -> String {
    render_document(request, manifest, files, None)
}

fn render_document(
    request: &Request,
    manifest: &Manifest,
    files: &[String],
    embedded: Option<&HashMap<String, String>>,
) -> String {
    let settings = &request.album.output;
    let photos: Vec<_> = request
        .photos
        .iter()
        .filter_map(|photo| Some((photo, &manifest.photos.get(&photo.cell.photo)?.images)))
        .collect();
    let gallery_links: Vec<_> = photos
        .iter()
        .map(|(photo, images)| {
            (photo.cell.open_full && settings.full_size() == FullSize::Gallery).then(|| {
                html::FullImage {
                    file: images
                        .sources
                        .last()
                        .expect("at least one format")
                        .primary
                        .file
                        .clone(),
                    download: false,
                }
            })
        })
        .collect();
    let figures: Vec<_> = photos
        .iter()
        .zip(&gallery_links)
        .map(|((photo, written), gallery)| html::Figure {
            cell: &photo.cell,
            caption: &photo.caption,
            aspect: photo.aspect,
            span: photo.cell.span.unwrap_or(photo.template_span),
            sources: &written.sources,
            dimensions: written.dimensions,
            social_jpeg: written.social_jpeg.as_deref(),
            full_image: gallery.as_ref().or(written.full_image.as_ref()),
        })
        .collect();
    let mut page = request.album.page.clone();
    page.title.clone_from(&request.title);
    page.meta = expand_meta(&page.meta, photos.iter().map(|(photo, _)| &photo.meta));
    html::document(
        &page,
        &request.album,
        &request.lang,
        &figures,
        files,
        settings.embed_fonts,
        embedded,
    )
}

fn encode_photo(
    photo: &Photo,
    options: &Settings,
    stem: &str,
    progress: &Progress,
    proxies: Option<&Proxies>,
    make_social_jpeg: bool,
    save: &mut impl FnMut(&str, AssetData<'_>) -> io::Result<()>,
) -> std::result::Result<ImageFiles, PhotoError> {
    let item = &photo.item;
    let settings = options.develop_settings();
    let (original, preview_edge) =
        export::render_pixels_with_proxies(item, &settings, &progress.cancel, proxies).map_err(
            |error| {
                let reason = if item.original_path().is_some_and(|path| !path.exists()) {
                    format!(
                        "Original is offline and no readable smart preview is available. {error}"
                    )
                } else {
                    format!("Couldn't develop the photo. {error}")
                };
                PhotoError::Image(reason)
            },
        )?;
    let original_size = original.dimensions();
    let mut dimensions = settings.resize.map_or(original_size, |resize| {
        resize.size(original_size.0, original_size.1, true)
    });
    if let Some(edge) = preview_edge {
        dimensions = Resize::LongEdge(edge).size(dimensions.0, dimensions.1, true);
    }
    // Smaller versions share the largest gallery raster before output sharpening and
    // watermarks, which still run at the size of each file.
    let gallery = if dimensions == original_size {
        Cow::Borrowed(&original)
    } else {
        Cow::Owned(pixels::resize(&original, dimensions.0, dimensions.1))
    };
    let gallery_settings = ExportSettings {
        resize: None,
        ..settings.clone()
    };
    let document_image = export::finish_render(gallery.as_ref().clone(), &gallery_settings, item.settings.annotations)?;
    let primary_edge = options
        .edge
        .pixels()
        .unwrap_or(dimensions.0.max(dimensions.1));
    let formats = options.formats.files();
    let primary = write_images(
        item,
        options,
        &gallery_settings,
        &document_image,
        &format!("{stem}-{primary_edge}"),
        formats,
        progress,
        save,
    )?;
    let social_jpeg = if make_social_jpeg {
        let preview_size = Resize::LongEdge(1200).size(dimensions.0, dimensions.1, true);
        let image = if preview_size == dimensions {
            Cow::Borrowed(&document_image)
        } else {
            Cow::Owned(pixels::resize(&document_image, preview_size.0, preview_size.1))
        };
        Some(
            write_images(
                item, options, &gallery_settings, &image, &format!("{stem}-social"),
                &[Format::Jpeg], progress, save,
            )?
            .pop().expect("social preview JPEG").file
        )
    } else {
        None
    };
    drop(document_image);
    let mut sources: Vec<_> = formats
        .iter()
        .copied()
        .zip(primary)
        .map(|(format, primary)| html::ImageSource {
            format,
            primary,
            smaller: Vec::new(),
        })
        .collect();

    for &width in options.widths.iter().filter(|width| **width < dimensions.0) {
        check_cancel(progress)?;
        let (width, height) =
            Resize::Dimensions(width, original_size.1).size(original_size.0, original_size.1, true);
        let image =
            export::finish_render(pixels::resize(&gallery, width, height), &gallery_settings, item.settings.annotations)?;
        let variant = write_images(
            item,
            options,
            &gallery_settings,
            &image,
            &format!("{stem}-{width}"),
            formats,
            progress,
            save,
        )?;
        for (source, file) in sources.iter_mut().zip(variant) {
            source.smaller.push(file);
        }
    }
    drop(gallery);

    let fallback = sources.last().expect("at least one format");
    let mut original_replaced = false;
    let full_image = if photo.cell.open_full && options.full_size() != FullSize::Gallery {
        let file = if let Some(path) = preview_edge
            .is_none()
            .then(|| original_to_copy(photo, options))
            .flatten()
        {
            check_cancel(progress)?;
            let extension = path
                .extension()
                .and_then(|ext| ext.to_str())
                .filter(|ext| {
                    !ext.is_empty()
                        && ext.len() <= 12
                        && ext.bytes().all(|byte| byte.is_ascii_alphanumeric())
                })
                .unwrap_or("bin")
                .to_ascii_lowercase();
            let file = format!("{stem}-original.{extension}");
            save(&file, AssetData::Original(path)).map_err(PhotoError::Output)?;
            let download = !matches!(
                extension.as_str(),
                "jpg" | "jpeg" | "png" | "gif" | "avif" | "webp"
            );
            html::FullImage { file, download }
        } else {
            original_replaced = options.full_size == FullSize::Original;
            let long_edge = dimensions
                .0
                .max(dimensions.1)
                .max(FULL_JPEG_EDGE)
                .min(preview_edge.unwrap_or(u32::MAX));
            let full_settings = ExportSettings {
                resize: Some(Resize::LongEdge(long_edge)),
                ..settings.clone()
            };
            let size = Resize::LongEdge(long_edge).size(original_size.0, original_size.1, true);
            let file = if size == dimensions && fallback.format == Format::Jpeg {
                fallback.primary.file.clone()
            } else {
                let image = export::finish_render(original, &full_settings, item.settings.annotations)?;
                write_images(
                    item,
                    options,
                    &full_settings,
                    &image,
                    &format!("{stem}-full"),
                    &[Format::Jpeg],
                    progress,
                    save,
                )?
                .pop()
                .expect("the full-size JPEG")
                .file
            };
            html::FullImage {
                file,
                download: false,
            }
        };
        Some(file)
    } else {
        None
    };
    Ok(ImageFiles {
        sources,
        dimensions,
        full_image,
        social_jpeg,
        original_replaced,
        preview_edge,
    })
}

fn original_to_copy<'a>(photo: &'a Photo, options: &Settings) -> Option<&'a Path> {
    (photo.cell.open_full
        && options.full_size() == FullSize::Original
        && !photo.item.private_location)
        .then(|| photo.item.original_path())
        .flatten()
        .filter(|path| path.is_file())
}

fn check_cancel(progress: &Progress) -> std::result::Result<(), String> {
    if progress.cancelled() {
        Err("cancelled".into())
    } else {
        Ok(())
    }
}

fn write_images(
    item: &Item,
    options: &Settings,
    settings: &ExportSettings,
    image: &Rgb16,
    stem: &str,
    formats: &[Format],
    progress: &Progress,
    save: &mut impl FnMut(&str, AssetData<'_>) -> io::Result<()>,
) -> std::result::Result<Vec<html::ImageFile>, PhotoError> {
    let mut encoder = settings.clone();
    let mut sources = Vec::with_capacity(formats.len());
    for &format in formats {
        check_cancel(progress)?;
        options.set_format(&mut encoder, format);
        let bytes = export::encode_rendered(item, &encoder, image, format)?;
        check_cancel(progress)?;
        let file = format!("{stem}.{}", format.extension());
        save(&file, AssetData::Encoded(&bytes)).map_err(PhotoError::Output)?;
        sources.push(html::ImageFile {
            file,
            width: image.width(),
        });
    }
    Ok(sources)
}

fn photo_stem(settings: &Settings, item: &Item, index: usize) -> String {
    let safe_stem = match settings.names {
        Names::Sequence => format!("{index:03}"),
        names => {
            let template = match names {
                Names::Title => "{title}",
                Names::Original => "{name}",
                Names::Custom => &settings.export.template,
                Names::Sequence => unreachable!(),
            };
            let stem = export::file_stem(template, &settings.export.custom_text, item, index);
            stem.chars()
                .map(|ch| {
                    if ch.is_control() || matches!(ch, '<' | '>' | '"' | '|' | '?' | '*') {
                        '-'
                    } else {
                        ch
                    }
                })
                .scan(0, |bytes, ch| {
                    *bytes += ch.len_utf8();
                    (*bytes <= 180).then_some(ch)
                })
                .collect::<String>()
        }
    };
    let base = safe_stem.trim_matches(|ch: char| ch == '.' || ch.is_whitespace());
    if base.is_empty() {
        format!("{index:03}")
    } else {
        base.to_owned()
    }
}

fn unique_stem(base: &str, reserved: &Path, stems: &mut HashSet<String>) -> io::Result<String> {
    for copy in 1.. {
        let stem = if copy == 1 {
            base.to_owned()
        } else {
            format!("{base}-{copy}")
        };
        let folded = stem.to_lowercase();
        if stems.contains(&folded) {
            continue;
        }
        // The same volume will also catch equivalent spellings on filesystems that
        // normalize Unicode. These reservations only exist in the private staging folder.
        match fs::create_dir(reserved.join(&stem)) {
            Ok(()) => {
                stems.insert(folded);
                return Ok(stem);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

fn slug(name: &str) -> String {
    let mut slug = String::new();
    let mut separator = false;
    for ch in name.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            if slug.len() + ch.len_utf8() + usize::from(separator) > 100 {
                break;
            }
            if separator {
                slug.push('-');
            }
            slug.push(ch);
            separator = false;
        } else {
            separator = !slug.is_empty();
        }
    }
    if slug.is_empty() {
        "album".into()
    } else {
        slug
    }
}

fn reserve_destination(parent: &Path, slug: &str) -> io::Result<PathBuf> {
    for copy in 1.. {
        let path = parent.join(if copy == 1 {
            slug.to_owned()
        } else {
            format!("{slug}-{copy}")
        });
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

/// Recognize the page and its image directory while allowing other files in both locations.
fn owned_album(folder: &Path) -> bool {
    let directory = |path: &Path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    let index = folder.join("index.html");
    if !directory(folder) || !directory(&folder.join("images")) || Stamp::output(&index).is_err() {
        return false;
    }
    let mut signature = [0; html::SIGNATURE.len()];
    fs::File::open(index)
        .and_then(|mut file| file.read_exact(&mut signature))
        .is_ok()
        && signature == html::SIGNATURE.as_bytes()
}

struct Existing {
    folder: PathBuf,
    _lock: fs::File,
    index_stamp: Stamp,
    manifest_stamp: Option<Stamp>,
    manifest: Option<Manifest>,
}

impl Existing {
    fn open(folder: &Path) -> io::Result<Self> {
        let lock = fs::File::open(folder)?;
        lock.try_lock().map_err(io::Error::from)?;
        let index_stamp = Stamp::output(&folder.join("index.html"))?;
        let images = folder.join("images");
        let manifest = Manifest::read(&images)?;
        let manifest_stamp = manifest
            .as_ref()
            .map(|_| Stamp::output(&images.join(manifest::FILE)))
            .transpose()?;
        Ok(Self {
            folder: folder.to_owned(),
            _lock: lock,
            index_stamp,
            manifest_stamp,
            manifest,
        })
    }

    fn images(&self) -> PathBuf {
        self.folder.join("images")
    }

    fn publish(
        &self,
        stage: &TempDir,
        staged_images: &Path,
        pending_index: &Path,
        mut next: Manifest,
        generated: &[crate::catalog::PhotoId],
    ) -> io::Result<(u64, bool)> {
        let target_index = self.folder.join("index.html");
        let images = self.images();
        let target_manifest = images.join(manifest::FILE);
        let same_manifest = match self.manifest_stamp {
            Some(stamp) => stamp.matches(&target_manifest),
            None => {
                matches!(fs::symlink_metadata(&target_manifest), Err(error) if error.kind() == io::ErrorKind::NotFound)
            }
        };
        if !owned_album(&self.folder) || !self.index_stamp.matches(&target_index) || !same_manifest
        {
            return Err(io::Error::other("The album changed on disk during export"));
        }

        let mut created = Vec::new();
        let mut manifest_installed = false;
        let mut manifest_bytes = self.manifest_stamp.map_or(0, Stamp::bytes);
        let backup = stage.path().join("previous-manifest");
        let result = (|| {
            for id in generated {
                for (name, asset) in &mut next.photos.get_mut(id).expect("new photo").files {
                    let mut source = fs::File::open(staged_images.join(name))?;
                    let target = images.join(name);
                    let mut output = fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&target)?;
                    let copied = io::copy(&mut source, &mut output).and_then(|_| output.sync_all());
                    if let Ok(stamp) = output.metadata().map(Stamp::new) {
                        created.push((target, stamp));
                        asset.stamp = stamp;
                    }
                    copied?;
                }
            }
            if self.manifest.as_ref() != Some(&next) {
                if self.manifest.is_some() {
                    fs::copy(&target_manifest, &backup)?;
                }
                let pending = stage.path().join("next-manifest");
                manifest_bytes = next.write(&pending)?;
                fs::rename(pending, &target_manifest)?;
                manifest_installed = true;
            }
            // Keep the old page and its images in place until the new page is complete.
            fs::rename(pending_index, target_index)
        })();
        if let Err(error) = result {
            if manifest_installed {
                if self.manifest.is_some() {
                    fs::rename(backup, &target_manifest)?;
                } else {
                    fs::remove_file(&target_manifest)?;
                }
            }
            for (path, stamp) in created {
                if stamp.matches(&path) {
                    let _ = fs::remove_file(path);
                }
            }
            return Err(error);
        }

        if let Some(previous) = &self.manifest {
            let live: HashSet<_> = next
                .photos
                .values()
                .flat_map(|entry| entry.files.keys())
                .collect();
            for (name, asset) in previous.photos.values().flat_map(|entry| &entry.files) {
                let old = images.join(name);
                if !live.contains(name) && asset.stamp.matches(&old) {
                    let _ = fs::remove_file(old);
                }
            }
        }
        Ok((manifest_bytes, manifest_installed))
    }
}

fn system_language() -> String {
    #[cfg(target_os = "macos")]
    let locale = objc2_foundation::NSLocale::preferredLanguages()
        .firstObject()
        .map(|locale| locale.to_string());
    #[cfg(target_os = "linux")]
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty());
    language_tag(locale.as_deref().unwrap_or("en"))
}

fn language_tag(locale: &str) -> String {
    let tag = locale
        .split(['.', '@'])
        .next()
        .unwrap_or_default()
        .replace('_', "-");
    let mut parts = tag.split('-');
    if parts.next().is_some_and(|language| {
        (2..=8).contains(&language.len()) && language.bytes().all(|ch| ch.is_ascii_alphabetic())
    }) && parts.all(|part| {
        (1..=8).contains(&part.len()) && part.bytes().all(|ch| ch.is_ascii_alphanumeric())
    }) {
        tag
    } else {
        "en".into()
    }
}

impl Laika {
    pub(super) fn album_output_buttons(&self, cx: &mut Context<Self>) -> [AnyElement; 4] {
        let disabled = !self.can_export_album();
        let can_reexport = self
            .active_album()
            .is_some_and(|album| album.exported.is_some());
        [
            div()
                .debug_selector(|| "album-browser-preview".into())
                .child(
                    Button::new("Preview in Browser")
                        .id(ui::id("album-browser-preview"))
                        .size(Size::Small)
                        .variant(Variant::Outline)
                        .disabled(disabled)
                        .on_click(cx.listener(|app, _, _, cx| app.preview_album(cx))),
                )
                .into_any_element(),
            div()
                .debug_selector(|| "album-export".into())
                .child(
                    Button::new("Export Album…")
                        .id(ui::id("album-export"))
                        .size(Size::Small)
                        .disabled(disabled)
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.request_album_export(false, window, cx)
                        })),
                )
                .into_any_element(),
            div()
                .debug_selector(|| "album-export-single-html".into())
                .child(
                    Button::new("Export Single HTML…")
                        .id(ui::id("album-export-single-html"))
                        .size(Size::Small)
                        .variant(Variant::Outline)
                        .disabled(disabled)
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.request_album_output(Mode::SingleFile, window, cx)
                        })),
                )
                .into_any_element(),
            div()
                .debug_selector(|| "album-reexport".into())
                .child(
                    Button::new("Re-export")
                        .id(ui::id("album-reexport"))
                        .size(Size::Small)
                        .variant(Variant::Outline)
                        .disabled(disabled || !can_reexport)
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.request_album_export(true, window, cx)
                        })),
                )
                .into_any_element(),
        ]
    }

    pub(crate) fn can_export_album(&self) -> bool {
        crate::host::FILES
            && self.module == Module::Album
            && !self.album_output.busy
            && self
                .active_album()
                .is_some_and(|album| album.placed_count() > 0)
    }

    pub(crate) fn request_album_export(
        &mut self,
        reexport: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = if reexport { Mode::ReExport } else { Mode::Export };
        self.request_album_output(mode, window, cx);
    }

    fn request_album_output(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_export_album() {
            return;
        }
        let album = self.active_album().expect("exportable album");
        let missing = album
            .cells
            .iter()
            .filter(|cell| self.catalog.contains(cell.photo) && cell.needs_alt_text())
            .count();
        if missing == 0 {
            return self.continue_album_export(mode, window, cx);
        }

        let message = if missing == 1 {
            "1 photo has no alt text.".to_owned()
        } else {
            format!("{missing} photos have no alt text.")
        };
        let prompt = window.prompt(
            PromptLevel::Warning,
            &message,
            Some("Describe these photos for screen readers or mark them as decorative."),
            &[
                PromptButton::ok("Review"),
                PromptButton::new("Export Anyway"),
                PromptButton::cancel("Cancel"),
            ],
            cx,
        );
        let scope = (self.generation, album.collection.clone());
        let window = window.window_handle();
        self.album_output.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let choice = prompt.await.ok();
            window
                .update(cx, |_, window, cx| {
                    this.update(cx, |app, cx| {
                        app.album_output.busy = false;
                        cx.notify();
                        if app.generation != scope.0
                            || !app.can_export_album()
                            || !app
                                .active_album()
                                .is_some_and(|album| album.collection == scope.1)
                        {
                            return;
                        }
                        match choice {
                            Some(0) => app.review_album_alt_text(window, cx),
                            Some(1) => app.continue_album_export(mode, window, cx),
                            _ => {}
                        }
                    })
                    .ok();
                })
                .ok();
        })
        .detach();
    }

    fn review_album_alt_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.album_workspace.filter = TrayFilter::MissingAlt;
        if let Some(&photo) = self.album_tray_order().first() {
            self.select(photo, cx);
        }
        if !self.workspace.shown(Module::Album, Edge::Bottom) {
            self.toggle_workspace_edge(Edge::Bottom, window, cx);
        }
        if !self.workspace.shown(Module::Album, Edge::Right) {
            self.toggle_workspace_edge(Edge::Right, window, cx);
        }
        window.focus(&self.focus, cx);
    }

    fn continue_album_export(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        match mode {
            Mode::Export => self.choose_album_export(window, cx),
            Mode::SingleFile => self.choose_album_html(cx),
            Mode::ReExport => {
                if let Some(export) = self.active_album().and_then(|album| album.exported.as_ref()) {
                    self.start_album_output(Destination::ReExport(export.folder.clone()), cx);
                }
            }
            Mode::Preview => self.preview_album(cx),
        }
    }

    fn choose_album_html(&mut self, cx: &mut Context<Self>) {
        let Some(album) = self.active_album() else { return };
        let scope = (self.generation, album.collection.clone());
        let folder = album.exported.as_ref().and_then(|export| export.folder.parent())
            .map_or_else(crate::export::default_folder, Path::to_owned);
        let name = self.catalog.collection(&album.collection).map_or("Album", |value| value.name.as_str());
        let picker = cx.prompt_for_new_path(&folder, Some(&format!("{}.html", slug(name))));
        self.album_output.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let picked = picker.await;
            this.update(cx, |app, cx| {
                app.album_output.busy = false;
                if app.generation == scope.0
                    && app.active_album().is_some_and(|album| album.collection == scope.1)
                {
                    match picked {
                        Ok(Ok(Some(mut path))) => {
                            if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm")) {
                                path.set_extension("html");
                            }
                            app.start_album_output(Destination::SingleFile(path), cx);
                        }
                        Ok(Err(error)) => app.show_notice(format!("Couldn’t choose the HTML file: {error}"), cx),
                        _ => {}
                    }
                }
                cx.notify();
            }).ok();
        }).detach();
    }

    fn choose_album_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_export_album() {
            return;
        }
        let album = self.active_album().expect("exportable album");
        let scope = (self.generation, album.collection.clone());
        let remembered = album
            .exported
            .as_ref()
            .and_then(|export| export.folder.parent())
            .map(Path::to_owned);
        let confirmation = remembered.as_ref().map(|parent| {
            window.prompt(
                PromptLevel::Info,
                "Export Album",
                Some(&format!("Export into {}?", parent.display())),
                &[
                    PromptButton::ok("Export Here"),
                    PromptButton::new("Choose Folder…"),
                    PromptButton::cancel("Cancel"),
                ],
                cx,
            )
        });
        self.album_output.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let choice = match confirmation {
                Some(prompt) => prompt.await.ok(),
                None => Some(1),
            };
            let picked = match choice {
                Some(0) => Ok(remembered),
                Some(1) => {
                    let picker = cx.update(|cx| {
                        cx.prompt_for_paths(PathPromptOptions {
                            files: false,
                            directories: true,
                            multiple: false,
                            prompt: Some("Choose Album Export Folder".into()),
                        })
                    });
                    match picker.await {
                        Ok(Ok(paths)) => Ok(paths.and_then(|paths| paths.into_iter().next())),
                        Ok(Err(error)) => Err(error.to_string()),
                        Err(_) => Ok(None),
                    }
                }
                _ => Ok(None),
            };
            this.update(cx, |app, cx| {
                app.album_output.busy = false;
                if app.generation == scope.0
                    && app.active_album().is_some_and(|a| a.collection == scope.1)
                {
                    match picked {
                        Ok(Some(parent)) => app.start_album_output(Destination::Export(parent), cx),
                        Ok(None) => {}
                        Err(error) => app
                            .show_notice(format!("Couldn’t choose the album folder: {error}"), cx),
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn preview_album(&mut self, cx: &mut Context<Self>) {
        if !self.can_export_album() {
            return;
        }
        let folder = match self.album_output.preview.clone() {
            Some(folder) => folder,
            None => match tempfile::Builder::new()
                .prefix("laika-album-preview-")
                .tempdir()
            {
                Ok(folder) => {
                    let folder = Arc::new(folder);
                    self.album_output.preview = Some(folder.clone());
                    folder
                }
                Err(error) => {
                    self.show_notice(
                        format!("Couldn’t make the album preview folder: {error}"),
                        cx,
                    );
                    return;
                }
            },
        };
        self.start_album_output(Destination::Preview(folder), cx);
    }

    fn start_album_output(&mut self, destination: Destination, cx: &mut Context<Self>) {
        if !self.can_export_album() {
            return;
        }
        let album = self.active_album().expect("exportable album");
        if matches!(&album.output.export.watermark, export::Watermark::Image(path) if path.as_os_str().is_empty())
        {
            self.show_notice("Choose a watermark image in Output before exporting", cx);
            return;
        }
        let request = Request::from_app(self).expect("exportable album");
        if request.photos.is_empty() {
            self.show_notice("Place a photo on the page before exporting", cx);
            return;
        }
        let generation = self.generation;
        let mode = destination.mode();
        let progress = Arc::new(Progress::default());
        progress
            .total
            .store(request.photos.len(), Ordering::Relaxed);
        let activity = self.start_activity(mode.title(), Meter::Files(progress.clone()), cx);
        self.album_output.busy = true;
        let job = cx.background_executor().spawn(async move {
            let result = run(&request, &destination, &progress);
            (request, result)
        });
        cx.spawn(async move |this, cx| {
            let (request, result) = job.await;
            this.update(cx, |app, cx| {
                app.album_output.busy = false;
                let current = app.generation == generation;
                match result {
                    Ok(Some(finished)) => {
                        let verb = match mode {
                            Mode::Preview => "Previewed",
                            Mode::Export | Mode::ReExport | Mode::SingleFile => "Exported",
                        };
                        let photos = if finished.photos == 1 { "photo" } else { "photos" };
                        let files = if finished.files_written == 1 { "file" } else { "files" };
                        let mut summary = format!(
                            "{verb} {} {photos} · {} {files} written · {} total · {} from smart previews · {} skipped",
                            finished.photos, finished.files_written, crate::activity::file_size(finished.total_bytes),
                            finished.preview_notes.len(), finished.skipped.len(),
                        );
                        if finished.reused > 0 {
                            summary.push_str(&format!(" · {} unchanged photos reused", finished.reused));
                        }
                        if finished.originals_replaced > 0 {
                            summary.push_str(&format!(
                                " · {} originals replaced with JPEGs because originals were unavailable or metadata needed filtering",
                                finished.originals_replaced
                            ));
                        }
                        let skipped = !finished.skipped.is_empty();
                        let mut failures = finished.skipped;
                        if current {
                            match mode {
                                Mode::Export | Mode::ReExport => {
                                    let unchanged = request.matches(app);
                                    if let Some(album) =
                                        app.catalog.albums.get_mut(&request.album.collection)
                                    {
                                        album.exported = Some(Exported {
                                            folder: finished.folder.clone(),
                                            at: chrono::Utc::now().timestamp(),
                                        });
                                        album.changed = !unchanged || !failures.is_empty();
                                        app.catalog_dirty = true;
                                        app.save_now(cx);
                                    }
                                }
                                Mode::SingleFile => {}
                                Mode::Preview => {
                                    let index = finished.folder.join("index.html");
                                    if let Err(error) = crate::file_manager::show(
                                        std::slice::from_ref(&index),
                                        false,
                                    ) {
                                        failures
                                            .push(Failure::file(index.clone(), error.to_string()));
                                    }
                                }
                            }
                        }
                        if current && !failures.is_empty() {
                            let notice = if skipped {
                                "Some album photos couldn't be exported"
                            } else {
                                "Couldn't open the album preview"
                            };
                            app.show_notice_with_action(notice, "View report", Laika::open_activity, cx);
                        } else if current && !finished.preview_notes.is_empty() {
                            let notice = match mode {
                                Mode::Preview => "Album preview uses smart previews",
                                Mode::Export | Mode::ReExport | Mode::SingleFile => "Album exported using smart previews",
                            };
                            app.show_notice_with_action(notice, "View report", Laika::open_activity, cx);
                        }
                        app.activity_notes(activity, finished.preview_notes);
                        app.finish_activity(activity, summary, failures, Some(finished.folder), cx);
                    }
                    Ok(None) => app.finish_activity(
                        activity,
                        format!("{} cancelled", mode.title()),
                        Vec::new(),
                        None,
                        cx,
                    ),
                    Err(error) => app.report_album_output_failure(activity, mode, error, current, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn report_album_output_failure(
        &mut self,
        activity: Option<crate::activity::Id>,
        mode: Mode,
        ExportFailure(failures): ExportFailure,
        current: bool,
        cx: &mut Context<Self>,
    ) {
        let summary = format!("{} failed", mode.title());
        if current {
            self.show_notice_with_action(summary.clone(), "View report", Laika::open_activity, cx);
        }
        self.finish_activity(activity, summary, failures, None, cx);
    }

    #[cfg(test)]
    pub(crate) fn simulate_album_destination_failure(
        &mut self,
        folder: PathBuf,
        kind: io::ErrorKind,
        cx: &mut Context<Self>,
    ) {
        let mode = Mode::Export;
        let activity = self.start_activity(mode.title(), Meter::ReadOnly, cx);
        let failure = destination_failure(folder, kind.into());
        self.report_album_output_failure(activity, mode, failure.into(), true, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{album::layout::Span, catalog::Origin};
    use std::{
        io::BufReader,
        time::{Duration, Instant},
    };

    fn album_from_files(sources: &Path, count: usize) -> Request {
        let (catalog, album) = album_fixture(sources, count);
        Request::new(
            &catalog,
            &album,
            "Field notes".into(),
            "Field notes <2026>".into(),
            "en-GB".into(),
        )
    }

    pub(super) fn album_fixture(sources: &Path, count: usize) -> (Catalog, Album) {
        let mut catalog = Catalog::sample();
        let first = catalog.next_id();
        let prototype = catalog.photo(0).clone();
        let ids: Vec<_> = (first..first + count).collect();
        catalog.add_photos(ids.iter().enumerate().map(|(index, &id)| {
            let (w, h) = if index % 3 == 1 { (64, 96) } else { (96, 64) };
            let source = sources.join(format!("original-{index}.png"));
            image::RgbImage::from_fn(w, h, |x, y| {
                image::Rgb([(x * 2 + index as u32 * 5) as u8, (y * 2) as u8, 110])
            })
            .save(&source)
            .unwrap();
            let mut photo = prototype.clone();
            photo.id = id;
            photo.origin = Origin::File { path: source };
            photo.settings = Default::default();
            photo.name = format!("original-{index}.png");
            photo.exif.dimensions = format!("{w} × {h}");
            photo
        }));
        let name = "Field notes";
        let id = catalog.create_album(name, None, &ids);
        let mut album = catalog.albums.get(&id).unwrap().clone();
        album.page.eyebrow = "WINTER & SPRING".into();
        album.page.lede = "A set of photographs, arranged in the studio.".into();
        album.page.meta = format!("{count} photos");
        album.page.back_label = "A deliberately unsafe link".into();
        album.page.back_url = "javascript:alert('unexpected')".into();
        album.cells[0].span = Some(Span::new(2, 2));
        album.cells[0].focal = (0.3, 0.8);
        album.cells[0].caption = Some("</figcaption><script>alert('unexpected')</script>".into());
        album.cells[0].alt = "A \"quoted\" & <described> photo".into();
        if let Some(cell) = album.cells.get_mut(1) {
            cell.fit = super::super::Fit::Fit;
            cell.open_full = false;
        }
        (catalog, album)
    }

    #[test]
    fn album_exports_48_photos_as_a_self_contained_page() {
        let temp = tempfile::tempdir().unwrap();
        let mut request = album_from_files(temp.path(), 48);
        request.photos[1].cell.alt = "  ".into();
        request.photos[2].cell.decorative = true;
        request.photos[2].cell.alt = "Retained but unpublished description".into();
        let parent = std::env::var_os("LAIKA_ALBUM_BROWSER_FIXTURE")
            .map_or_else(|| temp.path().join("export"), PathBuf::from);
        fs::create_dir_all(&parent).unwrap();
        let progress = Progress::default();
        let output = run(&request, &Destination::Export(parent), &progress)
            .unwrap()
            .unwrap();
        assert_eq!(progress.done.load(Ordering::Relaxed), 48);
        let images = output.folder.join("images");
        assert_eq!(fs::read_dir(&images).unwrap().count(), 145);
        assert_eq!(
            image::image_dimensions(images.join("001-2048.jpg")).unwrap(),
            (96, 64)
        );
        assert!(images.join("048-2048.avif").is_file());
        assert_eq!(fs::read_dir(&output.folder).unwrap().count(), 2);
        assert!(owned_album(&output.folder));

        let html = fs::read_to_string(output.folder.join("index.html")).unwrap();
        assert!(html.contains("<html lang=\"en-GB\">"));
        assert!(html.contains("<h1>Field notes &lt;2026&gt;</h1>"));
        assert!(html.contains("alt=\"A &quot;quoted&quot; &amp; &lt;described&gt; photo\""));
        assert!(html.contains("alt=\"Photo 2\""));
        let decorative = html
            .split("<figure id=\"photo-3\"")
            .nth(1)
            .unwrap()
            .split("</figure>")
            .next()
            .unwrap();
        assert!(decorative.contains("alt=\"\""));
        assert!(!html.contains("Retained but unpublished description"));
        assert!(html.contains("&lt;/figcaption&gt;&lt;script&gt;alert"));
        assert!(html.contains("<dialog id=\"full-size\""));
        assert_eq!(html.matches("<script>").count(), 1);
        assert!(html.contains("<a class=\"photo\" href=\"images/001-2048.jpg\""));
        assert!(html.contains("<figure id=\"photo-2\">\n<div class=\"photo\">"));
        assert!(!html.contains("javascript:"));
        assert!(!html.contains("<script>alert"));
        assert!(html.contains("data:font/woff2;base64,"));
        assert!(html.contains("object-position:30.000% 80.000%"));
        assert!(html.contains("object-fit:contain;object-position:50.000% 50.000%"));
        assert!(html.contains("loading=\"lazy\""));
        assert_eq!(html.matches("<figure ").count(), 48);
        for breakpoint in super::super::layout::Breakpoint::ALL {
            for (index, placed) in super::super::layout::layout(
                request.album.grid,
                &request
                    .photos
                    .iter()
                    .map(|photo| {
                        super::super::layout::Item::new(
                            photo.cell.photo,
                            photo.cell.span.unwrap_or(Span::ONE),
                            photo.aspect,
                            !photo.caption.is_empty(),
                        )
                    })
                    .collect::<Vec<_>>(),
                breakpoint,
            )
            .placed
            .iter()
            .enumerate()
            {
                assert!(html.contains(&format!(
                    "#photo-{} {{ grid-column: {} / span {}; grid-row: {} / span {}; }}",
                    index + 1,
                    placed.column + 1,
                    placed.columns,
                    placed.row + 1,
                    placed.rows,
                )));
            }
        }
        eprintln!("Album browser fixture: {}", output.folder.display());
    }

    #[test]
    fn album_layout_templates_export_the_shared_geometry() {
        use super::super::{
            layout::{Breakpoint, Flow},
            output::Formats,
            page::STUDIO,
            templates::Template,
        };

        let sources = tempfile::tempdir().unwrap();
        let fixture = std::env::var_os("LAIKA_ALBUM_LAYOUT_FIXTURE").map(PathBuf::from);
        let parent = fixture.as_deref().unwrap_or(sources.path());
        let (catalog, mut album) = album_fixture(sources.path(), 48);
        album.output.formats = Formats::Jpeg;
        album.output.embed_fonts = false;
        album.page.site_name = "AnUnbrokenPhotographySiteName".repeat(3);
        album.page.back_label = "AnUnbrokenBackLinkLabel".repeat(3);
        for template in Template::ALL {
            assert!(album.apply_template(template));
            let request = Request::new(
                &catalog,
                &album,
                template.id().into(),
                template.name().into(),
                "en".into(),
            );
            let exported = run(
                &request,
                &Destination::Export(parent.into()),
                &Progress::default(),
            )
            .unwrap()
            .unwrap();
            let page = fs::read_to_string(exported.folder.join("index.html")).unwrap();
            assert_eq!(page.matches("<figure ").count(), 48);
            if template == Template::Contact {
                assert!(page.contains("<figcaption><span>original-1.png</span></figcaption>"));
                assert!(page.contains("&lt;/figcaption&gt;"));
            }
            let mut expected = serde_json::Map::new();
            for bp in Breakpoint::ALL {
                let width = STUDIO.content_width(bp);
                let layout = album.layout(&catalog, bp);
                let mut frames = Vec::new();
                let mut matching: Vec<super::super::layout::Rect> = Vec::new();
                for (index, placed) in layout.placed.iter().enumerate() {
                    let rect = layout.rect(placed, width);
                    assert!(
                        matching.iter().all(|other| !rect.intersects(*other)),
                        "{template:?} {bp:?} {rect:?}"
                    );
                    if bp == Breakpoint::Phone {
                        assert_eq!(rect.x, 0.0, "{template:?}");
                        assert!((rect.width - width).abs() < 0.001, "{template:?}");
                        assert!(
                            matching.last().is_none_or(|previous| previous.y < rect.y),
                            "{template:?}"
                        );
                    }
                    matching.push(rect);
                    frames.push(serde_json::json!([rect.x, rect.y, rect.width, rect.height]));
                    if placed.frame.is_some() {
                        assert!(page.contains(&format!("#photo-{} {{ left:", index + 1)));
                    } else {
                        assert!(page.contains(&format!(
                            "#photo-{} {{ grid-column: {} / span {}; grid-row: {} / span {}; }}",
                            index + 1,
                            placed.column + 1,
                            placed.columns,
                            placed.row + 1,
                            placed.rows
                        )));
                    }
                    if matches!(layout.flow, Flow::Masonry | Flow::Filmstrip | Flow::Square) {
                        let photo = catalog.photo(placed.photo);
                        let caption = !album
                            .caption(album.cell(placed.photo).unwrap(), photo)
                            .trim()
                            .is_empty();
                        let photo_height = rect.height
                            - layout
                                .flow
                                .caption_space(rect.height, caption, layout.caption_band);
                        let ratio = if layout.flow == Flow::Square {
                            1.0
                        } else {
                            photo.display_aspect()
                        };
                        assert!((rect.width / photo_height - ratio).abs() < 0.001);
                    }
                }
                expected.insert(
                    bp.preview_width().to_string(),
                    serde_json::Value::Array(frames),
                );
            }
            if fixture.is_some() {
                fs::write(
                    exported.folder.join("expected.json"),
                    serde_json::to_vec(&expected).unwrap(),
                )
                .unwrap();
            }
        }
    }

    #[test]
    fn album_theme_export_writes_the_shared_styles_without_losing_captions() {
        use super::super::output::Formats;
        use super::super::theme::{Pairing, Theme};
        let source = tempfile::tempdir().unwrap();
        let (catalog, mut album) = album_fixture(source.path(), 3);
        album.output.formats = Formats::Jpeg;
        album.cells[0].caption = Some("Fog on the harbour".into());
        let fixture = std::env::var_os("LAIKA_ALBUM_THEME_FIXTURE").map(PathBuf::from);
        let parent = fixture.as_deref().unwrap_or(source.path());
        let settings = [
            ("studio", Theme::default()),
            (
                "paper-mono",
                Theme::from_json(&serde_json::json!({
                    "page": 0xfffdf8, "surround": 0xede7db, "ink": 0x22262b, "accent": 0x080147,
                    "title_size": 56, "pairing": "mono", "radius": 0,
                })),
            ),
            (
                "laika-light",
                Theme::from_json(&serde_json::json!({
                    "page": 0x17191f, "surround": 0x20232b, "ink": 0xf1f3f7, "accent": 0xf1f3f7,
                    "title_size": 54, "pairing": "light", "show_captions": false, "radius": 16, "hover_zoom": true,
                })),
            ),
        ];
        for (name, theme) in settings {
            album.theme = theme;
            album.page.eyebrow = "Photo journal".into();
            let request = Request::new(
                &catalog,
                &album,
                name.into(),
                "Field notes".into(),
                "en".into(),
            );
            let exported = run(
                &request,
                &Destination::Export(parent.into()),
                &Progress::default(),
            )
            .unwrap()
            .unwrap();
            let html = fs::read_to_string(exported.folder.join("index.html")).unwrap();
            let page = theme.page();
            assert!(html.contains(&format!(
                "--background: #{:06x}; --surround: #{:06x}; --ink: #{:06x}",
                page.background, page.surround, page.ink
            )));
            assert!(html.contains(&format!("--accent: #{:06x}", page.accent)));
            assert!(html.contains(&format!("--radius: {}px;", page.radius)));
            assert!(html.contains(&format!(
                "--title-size: {}px; --title-line: {}px;",
                page.title_size, page.title_line
            )));
            assert!(html.contains(&format!("--title-weight: {};", page.title_weight.0)));
            assert_eq!(html.contains("Fog on the harbour"), theme.show_captions);
            assert_eq!(
                html.contains("family:\"Laika Album Mono\";font-weight:400"),
                theme.pairing == Pairing::Mono
            );
            assert_eq!(
                html.contains("family:\"Laika Album Sans\";font-weight:300"),
                theme.pairing == Pairing::Light
            );
            assert_eq!(html.contains("--hover-scale: 1.06"), theme.hover_zoom);
        }
        assert_eq!(
            album.cells[0].caption.as_deref(),
            Some("Fog on the harbour")
        );
    }

    #[test]
    fn album_page_text_resolves_placed_photos_and_escapes_the_export() {
        use super::super::{output::Formats, page::display_meta};
        use crate::{capture_time::CaptureTime, geo::Gps, places::SavedPlace};

        let temp = tempfile::tempdir().unwrap();
        let (mut catalog, mut album) = album_fixture(temp.path(), 4);
        let public = Gps::new(64.12, -21.91).unwrap();
        let private = Gps::new(64.29, -21.71).unwrap();
        catalog.saved_places.extend([
            SavedPlace {
                name: "Reef & cove {count}".into(),
                at: public,
                radius: 2.0,
                private: false,
            },
            SavedPlace {
                name: "Private house".into(),
                at: private,
                radius: 2.0,
                private: true,
            },
        ]);
        for (index, cell) in album.cells.iter().enumerate() {
            let photo = catalog.photo_mut(cell.photo);
            let at = if index == 2 { private } else { public };
            photo.exif.location = Some((at.lat, at.lon));
            photo.capture_time =
                CaptureTime::parse_metadata(&format!("2026-02-0{}T23:45:00-10:00", index + 1));
        }
        assert!(album.unplace(album.cells[3].photo));
        album.output.formats = Formats::Jpeg;
        album.page.meta = "{count} photographs · {places} · {dates} · {custom}".into();
        album.page.site_name = "Field & Shore".into();
        album.page.back_label = "See fieldwork".into();
        album.page.back_url = "https://example.test/?year=2026&name=Laika".into();
        assert_eq!(
            display_meta(&album, &catalog),
            "3 photographs · Reef & cove {count} · Feb 1, 2026 – Feb 3, 2026 · {custom}"
        );

        let parent = std::env::var_os("LAIKA_ALBUM_PAGE_FIXTURE")
            .map_or_else(|| temp.path().to_owned(), PathBuf::from);
        let destination = Destination::Export(parent);
        let request = Request::new(
            &catalog,
            &album,
            "Meta line".into(),
            "Field notes".into(),
            "en".into(),
        );
        let output = run(&request, &destination, &Progress::default())
            .unwrap()
            .unwrap();
        let html = fs::read_to_string(output.folder.join("index.html")).unwrap();
        assert!(html.contains(r#"<p class="meta">3 photographs · Reef &amp; cove {count} · Feb 1, 2026 – Feb 3, 2026 · {custom}</p>"#));
        assert!(!html.contains("Private house"));
        assert!(html.contains(r#"href="https://example.test/?year=2026&amp;name=Laika""#));
        assert!(html.contains("<span>Field &amp; Shore</span>"));

        fs::remove_file(catalog.photo(album.cells[2].photo).origin.path().unwrap()).unwrap();
        let partial = run(
            &request,
            &Destination::ReExport(output.folder),
            &Progress::default(),
        )
        .unwrap()
        .unwrap();
        let html = fs::read_to_string(partial.folder.join("index.html")).unwrap();
        assert!(
            html.contains("2 photographs · Reef &amp; cove {count} · Feb 1, 2026 – Feb 2, 2026")
        );
        assert_eq!(partial.skipped.len(), 1);
    }

    #[test]
    fn album_export_keeps_an_existing_page_on_failure_and_cancellation() {
        let temp = tempfile::tempdir().unwrap();
        let mut request = album_from_files(temp.path(), 2);
        let parent = temp.path().join("export");
        fs::create_dir(&parent).unwrap();
        let unrelated = parent.join("field-notes");
        fs::create_dir(&unrelated).unwrap();
        fs::write(unrelated.join("notes.txt"), "Keep").unwrap();
        let destination = Destination::Export(parent.clone());

        let output = run(&request, &destination, &Progress::default())
            .unwrap()
            .unwrap();
        assert_eq!(output.folder, parent.join("field-notes-2"));
        assert_eq!(
            fs::read_to_string(unrelated.join("notes.txt")).unwrap(),
            "Keep"
        );
        request.album.exported = Some(Exported {
            folder: output.folder.clone(),
            at: 0,
        });
        let old_index = fs::read(output.folder.join("index.html")).unwrap();

        let progress = Progress::default();
        progress.cancel.store(true, Ordering::Relaxed);
        assert!(run(&request, &destination, &progress).unwrap().is_none());
        assert_eq!(
            fs::read(output.folder.join("index.html")).unwrap(),
            old_index
        );

        let originals: Vec<_> = request
            .photos
            .iter()
            .map(|photo| photo.item.origin.clone())
            .collect();
        for photo in &mut request.photos {
            photo.item.origin = Origin::File {
                path: temp.path().join("missing.png"),
            };
        }
        let Err(ExportFailure(failures)) = run(&request, &destination, &Progress::default()) else {
            panic!("an album without any readable photos must fail");
        };
        assert_eq!(failures.len(), 2);
        assert_eq!(
            fs::read(output.folder.join("index.html")).unwrap(),
            old_index
        );
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 2);

        for (photo, original) in request.photos.iter_mut().zip(originals) {
            photo.item.origin = original;
        }
        request.photos.pop();
        let replacement = run(&request, &destination, &Progress::default())
            .unwrap()
            .unwrap();
        assert_eq!(replacement.folder, output.folder);
        assert_eq!(
            fs::read_dir(replacement.folder.join("images"))
                .unwrap()
                .count(),
            4
        );
        assert_ne!(
            fs::read(replacement.folder.join("index.html")).unwrap(),
            old_index
        );
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 2);
    }

    #[test]
    fn album_reexport_changes_only_the_page_then_one_photos_variants() {
        use crate::album::output::{Edge, Formats};
        use crate::imaging::Param;

        let temp = tempfile::tempdir().unwrap();
        let mut request = album_from_files(temp.path(), 200);
        request.album.output.formats = Formats::Jpeg;
        request.album.output.edge = Edge::Custom(96);
        request.album.output.widths = vec![32, 48];
        let first = run(
            &request,
            &Destination::Export(temp.path().into()),
            &Progress::default(),
        )
        .unwrap()
        .unwrap();
        let index = first.folder.join("index.html");
        let images = first.folder.join("images");
        let manifest_path = images.join(manifest::FILE);
        let manifest_stamp = Stamp::output(&manifest_path).unwrap();
        let index_stamp = Stamp::output(&index).unwrap();
        let previous = Manifest::read(&images).unwrap().unwrap();
        assert_eq!(previous.photos.len(), 200);
        let changed_id = request.photos[0].cell.photo;
        assert_eq!(previous.photos[&changed_id].files.len(), 3);
        let notes = images.join("notes.txt");
        fs::write(&notes, "Keep my notes").unwrap();
        let notes_stamp = Stamp::output(&notes).unwrap();

        request.photos[0].caption = "A new caption".into();
        let destination = Destination::ReExport(first.folder.clone());
        let start = Instant::now();
        let edit = run(&request, &destination, &Progress::default())
            .unwrap()
            .unwrap();
        let elapsed = start.elapsed();
        eprintln!("200-photo caption-only re-export: {elapsed:?}");
        assert!(elapsed < Duration::from_secs(2));
        assert_eq!(edit.reused, 200);
        assert_eq!(edit.files_written, 1);
        assert_eq!(
            edit.total_bytes,
            fs::read_dir(&images)
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    if entry.path() == notes {
                        0
                    } else {
                        entry.metadata().unwrap().len()
                    }
                })
                .sum::<u64>()
                + fs::metadata(&index).unwrap().len()
        );
        assert_eq!(edit.folder, first.folder);
        assert!(!index_stamp.matches(&index));
        assert!(
            fs::read_to_string(&index)
                .unwrap()
                .contains("A new caption")
        );
        assert!(manifest_stamp.matches(&manifest_path));
        assert!(notes_stamp.matches(&notes));
        for (name, asset) in previous.photos.values().flat_map(|entry| &entry.files) {
            assert!(asset.stamp.matches(&images.join(name)), "{name}");
        }

        request.photos[0].item.settings.set(Param::Exposure, 0.75);
        let edit = run(&request, &destination, &Progress::default())
            .unwrap()
            .unwrap();
        let developed = Manifest::read(&images).unwrap().unwrap();
        assert_eq!(edit.reused, 199);
        assert_eq!(developed.photos[&changed_id].files.len(), 3);
        for (id, entry) in &previous.photos {
            if *id == changed_id {
                assert!(entry.files.keys().all(|name| !images.join(name).exists()));
                assert!(
                    developed.photos[id]
                        .files
                        .iter()
                        .all(|(name, asset)| asset.stamp.matches(&images.join(name)))
                );
            } else {
                assert!(entry == &developed.photos[id]);
                assert!(
                    entry
                        .files
                        .iter()
                        .all(|(name, asset)| asset.stamp.matches(&images.join(name)))
                );
            }
        }
        assert_eq!(fs::read_to_string(&notes).unwrap(), "Keep my notes");
        assert!(notes_stamp.matches(&notes));
    }

    #[test]
    fn album_reexport_preserves_replaced_images_and_untracked_legacy_files() {
        let temp = tempfile::tempdir().unwrap();
        let mut request = album_from_files(temp.path(), 1);
        let first = run(
            &request,
            &Destination::Export(temp.path().into()),
            &Progress::default(),
        )
        .unwrap()
        .unwrap();
        let images = first.folder.join("images");
        let destination = Destination::ReExport(first.folder);
        let legacy = images.join("001-2048.jpg");
        fs::remove_file(images.join(manifest::FILE)).unwrap();
        let legacy_stamp = Stamp::output(&legacy).unwrap();
        let migrated = run(&request, &destination, &Progress::default())
            .unwrap()
            .unwrap();
        assert_eq!(migrated.reused, 0);
        assert!(legacy_stamp.matches(&legacy));

        let replacement = images.join("001-2-2048.jpg");
        fs::write(&replacement, "My replacement image").unwrap();
        let replacement_stamp = Stamp::output(&replacement).unwrap();
        request.photos[0].caption = "After migration".into();
        let edited = run(&request, &destination, &Progress::default())
            .unwrap()
            .unwrap();
        assert_eq!(edited.reused, 0);
        assert!(replacement_stamp.matches(&replacement));
        assert!(legacy_stamp.matches(&legacy));
        assert!(!images.join("001-2-2048.avif").exists());
        assert!(images.join("001-3-2048.jpg").is_file());
    }

    #[test]
    fn album_preview_reuses_the_same_folder() {
        let source = tempfile::tempdir().unwrap();
        let mut request = album_from_files(source.path(), 2);
        let preview = Arc::new(tempfile::tempdir().unwrap());
        let destination = Destination::Preview(preview.clone());

        let first = run(&request, &destination, &Progress::default())
            .unwrap()
            .unwrap();
        request.title = "Another title".into();
        let second = run(&request, &destination, &Progress::default())
            .unwrap()
            .unwrap();
        assert_eq!(first.folder, second.folder);
        assert_eq!(fs::read_dir(preview.path()).unwrap().count(), 1);
        assert!(
            fs::read_to_string(second.folder.join("index.html"))
                .unwrap()
                .contains("<h1>Another title</h1>")
        );
        assert_eq!(language_tag("pt_BR.UTF-8"), "pt-BR");
        assert_eq!(language_tag("C.UTF-8"), "en");
    }

    #[test]
    fn album_export_reports_skips_smart_previews_and_actual_output() {
        let temp = tempfile::tempdir().unwrap();
        let mut request = album_from_files(temp.path(), 3);
        let proxies = temp.path().join("Smart Previews");
        let origin = &request.photos[1].item.origin;
        let proxies = Proxies::at(proxies);
        proxies.build(origin).unwrap();
        fs::remove_file(origin.path().unwrap()).unwrap();
        fs::remove_file(request.photos[2].item.original_path().unwrap()).unwrap();
        request.proxies = Some(proxies);
        let export = run(
            &request,
            &Destination::Export(temp.path().into()),
            &Progress::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(export.preview_notes.len(), 1);
        assert_eq!(export.preview_notes[0].subject, "original-1.png");
        assert!(export.preview_notes[0].detail.contains("96 px"));
        assert_eq!(export.photos, 2);
        assert_eq!(export.skipped.len(), 1);
        assert_eq!(export.skipped[0].photo, Some(request.photos[2].cell.photo));
        assert!(export.skipped[0].reason.contains("Original is offline"));
        let images = export.folder.join("images");
        let bytes = fs::read_dir(images)
            .unwrap()
            .map(|entry| entry.unwrap().metadata().unwrap().len())
            .sum::<u64>();
        let document = fs::read_to_string(export.folder.join("index.html")).unwrap();
        assert_eq!(document.matches("<figure ").count(), 2);
        assert_eq!(export.files_written, 8);
        assert_eq!(export.total_bytes, bytes + document.len() as u64);
        let destination = Destination::ReExport(export.folder);
        let reused = run(&request, &destination, &Progress::default())
            .unwrap()
            .unwrap();
        assert_eq!(reused.reused, 2);
        assert_eq!(reused.preview_notes[0].subject, "original-1.png");

        image::RgbImage::new(240, 320)
            .save(request.photos[1].item.original_path().unwrap())
            .unwrap();
        let reconnected = run(&request, &destination, &Progress::default())
            .unwrap()
            .unwrap();
        assert_eq!(reconnected.reused, 1);
        assert!(reconnected.preview_notes.is_empty());
        let manifest = Manifest::read(&reconnected.folder.join("images"))
            .unwrap()
            .unwrap();
        let id = request.photos[1].cell.photo;
        assert_eq!(manifest.photos[&id].images.dimensions, (240, 320));
    }
    fn read_exif(path: &Path) -> Option<exif::Exif> {
        exif::Reader::new()
            .read_from_container(&mut BufReader::new(fs::File::open(path).unwrap()))
            .ok()
    }

    fn jpeg_icc(path: &Path) -> Vec<u8> {
        use image::ImageDecoder;
        image::codecs::jpeg::JpegDecoder::new(BufReader::new(fs::File::open(path).unwrap()))
            .unwrap()
            .icc_profile()
            .unwrap()
            .expect("JPEG colour profile")
    }

    #[test]
    fn album_built_in_presets_export_48_photos_with_the_expected_sizes_and_metadata() {
        use crate::{
            geo::{Gps, Location, Provenance},
            photo_metadata::Field,
        };

        let temp = tempfile::tempdir().unwrap();
        let wides: Vec<_> = (0..4)
            .map(|index| {
                let path = temp.path().join(format!("wide-{index}.png"));
                image::RgbImage::from_fn(2304, 96, |x, y| {
                    let detail = (x / (1 + index * 3) ^ y) as u8;
                    image::Rgb([
                        (x / 12) as u8,
                        (y * 2) as u8,
                        160_u8.wrapping_add(detail / (index + 1) as u8),
                    ])
                })
                .save(&path)
                .unwrap();
                path
            })
            .collect();
        let mut request = album_from_files(temp.path(), 48);
        for (photo, path) in request.photos.iter_mut().zip(wides.iter().cycle()) {
            photo.item.origin = Origin::File { path: path.clone() };
            photo.item.fields.title = "The scene title".into();
            photo
                .item
                .fields
                .details
                .insert(Field::Copyright, "Copyright Test Photographer".into());
            photo
                .item
                .fields
                .details
                .insert(Field::Creator, "Test Photographer".into());
            photo.item.fields.location = Some(Location {
                gps: Gps::new(37.4, -122.1),
                source: Provenance::User,
            });
        }
        let expected: [(&[u32], &[&str], bool); 4] = [
            (&[2048, 640, 1280], &["avif", "webp", "jpg"], true),
            (&[1600], &["webp"], false),
            (&[2048, 640, 1280], &["jpg"], true),
            (&[2304, 2048], &["jpg"], true),
        ];
        for (preset, (widths, formats, fonts)) in super::super::output::builtin_presets()
            .into_iter()
            .zip(expected)
        {
            request.album.output = preset.settings;
            let parent = temp.path().join(slug(&preset.name));
            fs::create_dir(&parent).unwrap();
            let progress = Progress::default();
            let output = run(&request, &Destination::Export(parent), &progress)
                .unwrap()
                .unwrap();
            let estimated = estimate(&request, &Progress::default()).unwrap();
            assert_eq!(estimated.photos, 48);
            let error =
                estimated.total.abs_diff(output.total_bytes) as f64 / output.total_bytes as f64;
            eprintln!(
                "{} estimate: {} bytes, actual: {} bytes ({:.2}% error)",
                preset.name,
                estimated.total,
                output.total_bytes,
                error * 100.0
            );
            assert!(error <= 0.15, "{}", preset.name);
            let images = output.folder.join("images");
            assert_eq!(progress.done.load(Ordering::Relaxed), 48, "{}", preset.name);
            assert_eq!(
                fs::read_dir(&images).unwrap().count(),
                48 * widths.len() * formats.len() + 1,
                "{}",
                preset.name
            );
            for &width in widths {
                for &format in formats {
                    let file = images.join(format!("001-{width}.{format}"));
                    let decoded = crate::imaging::decode::decode_file(&file, None).unwrap();
                    assert_eq!(
                        (decoded.width, decoded.height),
                        (width, width / 24 + u32::from(width % 24 >= 12))
                    );
                    let exif = read_exif(&file).expect("the file keeps copyright metadata");
                    assert!(
                        exif.get_field(exif::Tag::GPSLatitude, exif::In::PRIMARY)
                            .is_none(),
                        "{}",
                        preset.name
                    );
                    assert!(
                        exif.get_field(exif::Tag::Copyright, exif::In::PRIMARY)
                            .unwrap()
                            .display_value()
                            .to_string()
                            .contains("Copyright Test Photographer"),
                        "{}",
                        preset.name
                    );
                    if format == "jpg" {
                        assert!(!jpeg_icc(&file).is_empty());
                    } else if format == "webp" {
                        assert!(
                            webpx::get_icc_profile(&fs::read(&file).unwrap())
                                .unwrap()
                                .is_some()
                        );
                    }
                    if format != "avif" {
                        let xmp = crate::metadata::read_packet(&file).unwrap_or_default();
                        let title = xmp.get("dc:title");
                        assert_eq!(
                            title.as_deref(),
                            if preset.name == "Archive" {
                                Some("The scene title")
                            } else {
                                None
                            }
                        );
                    }
                }
            }
            let html = fs::read_to_string(output.folder.join("index.html")).unwrap();
            assert_eq!(
                html.contains("data:font/woff2;base64,"),
                fonts,
                "{}",
                preset.name
            );
            assert!(html.contains(&format!("width=\"{}\"", widths[0])));
            if preset.name == "Balanced" {
                let avif = html.find("<source type=\"image/avif\"").unwrap();
                let webp = html.find("<source type=\"image/webp\"").unwrap();
                let jpeg = html.find("<img src=\"images/001-2048.jpg\"").unwrap();
                assert!(avif < webp && webp < jpeg);
            }
        }
    }

    #[test]
    fn album_custom_encoding_protects_private_metadata_and_owns_custom_file_names() {
        use super::super::output::{Edge, Formats};
        use crate::{
            imaging::{encode::MetadataScope, output::ColorSpace},
            photo_metadata::Field,
        };

        let temp = tempfile::tempdir().unwrap();
        let mut request = album_from_files(temp.path(), 2);
        let original = request.photos[0].item.original_path().unwrap().to_owned();
        request.photos[0]
            .item
            .fields
            .details
            .insert(Field::Copyright, "Do not include".into());
        request.photos[1].item.private_location = true;
        let settings = &mut request.album.output;
        settings.formats = Formats::Jpeg;
        settings.export.color_space = ColorSpace::DisplayP3;
        settings.export.metadata = MetadataScope::None;
        settings.export.size_limit_kb = Some(12);
        settings.names = Names::Custom;
        settings.export.template = "Field #1 & {text}".into();
        settings.export.custom_text = "A/B".into();
        settings.edge = Edge::Custom(48);
        settings.full_size = FullSize::Original;

        let parent = temp.path().join("output");
        fs::create_dir(&parent).unwrap();
        let output = run(
            &request,
            &Destination::Export(parent.clone()),
            &Progress::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            output.originals_replaced, 1,
            "the first photo's original cannot be filtered"
        );
        let images = output.folder.join("images");
        let primary = images.join("Field #1 & A-B-48.jpg");
        let other = images.join("Field #1 & A-B-2-48.jpg");
        assert!(other.is_file(), "colliding custom names must be preserved");
        assert_eq!(image::image_dimensions(&primary).unwrap(), (48, 32));
        assert!(fs::metadata(&primary).unwrap().len() <= 12 * 1024);
        assert_ne!(
            jpeg_icc(&primary),
            crate::imaging::space::named_icc(ColorSpace::Srgb).unwrap()
        );
        assert!(read_exif(&primary).is_none_or(|exif| {
            exif.get_field(exif::Tag::Copyright, exif::In::PRIMARY)
                .is_none()
        }));
        let page = fs::read_to_string(output.folder.join("index.html")).unwrap();
        assert!(page.contains("images/Field%20%231%20%26%20A-B-48.jpg"));
        assert!(page.contains("href=\"images/Field%20%231%20%26%20A-B-full.jpg\""));
        assert!(owned_album(&output.folder));

        request.album.exported = Some(Exported {
            folder: output.folder.clone(),
            at: 0,
        });
        request.album.output.export.metadata = MetadataScope::All;
        request.album.output.export.strip_location = false;
        request.album.output.export.strip_personal = false;
        request.photos[1].cell.open_full = true;
        let output = run(&request, &Destination::Export(parent), &Progress::default())
            .unwrap()
            .unwrap();
        let images = output.folder.join("images");
        assert_eq!(
            output.originals_replaced, 1,
            "private originals must still be kept out of the export"
        );
        assert_eq!(
            fs::read(images.join("Field #1 & A-B-3-original.png")).unwrap(),
            fs::read(original).unwrap()
        );
        assert!(!images.join("Field #1 & A-B-4-original.png").exists());
        assert!(images.join("Field #1 & A-B-4-full.jpg").exists());
        assert!(!primary.exists());
        assert!(!other.exists());
    }

    #[test]
    fn album_quality_fixture_uses_the_bundled_sample_photos() {
        let Some(parent) = std::env::var_os("LAIKA_ALBUM_QUALITY_FIXTURE").map(PathBuf::from)
        else {
            return;
        };
        let temp = tempfile::tempdir().unwrap();
        let mut request = album_from_files(temp.path(), 2);
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/welcome-samples");
        for (entry, name) in request
            .photos
            .iter_mut()
            .zip(["Canal-light.jpg", "Winter-rooftops.jpg"])
        {
            entry.item.origin = Origin::File {
                path: source.join(name),
            };
            entry.caption = name.trim_end_matches(".jpg").replace('-', " ");
            entry.cell.span = Some(Span::ONE);
        }
        fs::create_dir_all(&parent).unwrap();
        let result = run(&request, &Destination::Export(parent), &Progress::default())
            .unwrap()
            .unwrap();
        eprintln!("Album quality fixture: {}", result.folder.display());
    }
    #[test]
    fn album_responsive_sources_match_breakpoints_and_encoded_widths() {
        use crate::album::layout::Span;

        let temp = tempfile::tempdir().unwrap();
        let mut request = album_from_files(temp.path(), 3);
        let landscape = temp.path().join("landscape.png");
        image::RgbImage::from_fn(2304, 96, |x, y| {
            image::Rgb([(x / 12) as u8, (y * 2) as u8, 160])
        })
        .save(&landscape)
        .unwrap();
        let portrait = temp.path().join("portrait.png");
        image::RgbImage::from_pixel(700, 2100, image::Rgb([40, 80, 120]))
            .save(&portrait)
            .unwrap();
        for (index, entry) in request.photos.iter_mut().enumerate() {
            entry.item.origin = Origin::File {
                path: if index < 2 {
                    landscape.clone()
                } else {
                    portrait.clone()
                },
            };
            entry.cell.span = Some(if index == 1 {
                Span::new(2, 1)
            } else {
                Span::ONE
            });
            entry.cell.open_full = true;
        }
        let parent = std::env::var_os("LAIKA_ALBUM_RESPONSIVE_FIXTURE")
            .map_or_else(|| temp.path().join("web"), PathBuf::from);
        fs::create_dir_all(&parent).unwrap();
        let output = run(&request, &Destination::Export(parent), &Progress::default())
            .unwrap()
            .unwrap();
        let images = output.folder.join("images");
        let html = fs::read_to_string(output.folder.join("index.html")).unwrap();
        let figure = |index: usize| {
            let start = html.find(&format!("<figure id=\"photo-{index}\"")).unwrap();
            html[start..].split_once("</figure>").unwrap().0
        };

        let first_sizes = "(min-width: 1200px) 376.000px, (min-width: 1024px) calc(33.333333vw - 24.000px), (min-width: 600px) calc(50.000000vw - 30.000px), calc(100.000000vw - 48.000px)";
        let wide_sizes = "(min-width: 1200px) 764.000px, (min-width: 1024px) calc(66.666667vw - 36.000px), (min-width: 600px) calc(100.000000vw - 48.000px), calc(100.000000vw - 48.000px)";
        assert_eq!(figure(1).matches(first_sizes).count(), 3);
        assert_eq!(figure(2).matches(wide_sizes).count(), 3);

        for (sequence, figure) in [("001", figure(1)), ("002", figure(2))] {
            let mut positions = Vec::new();
            for extension in ["avif", "webp", "jpg"] {
                let srcset = format!(
                    "srcset=\"images/{sequence}-640.{extension} 640w, images/{sequence}-1280.{extension} 1280w, images/{sequence}-2048.{extension} 2048w\""
                );
                positions.push(
                    figure
                        .find(&srcset)
                        .expect("each format has the full width ladder"),
                );
                for width in [640, 1280, 2048] {
                    let file = images.join(format!("{sequence}-{width}.{extension}"));
                    let decoded = crate::imaging::decode::decode_file(&file, None).unwrap();
                    assert_eq!(decoded.width, width);
                }
            }
            assert!(
                positions.windows(2).all(|pair| pair[0] < pair[1]),
                "AVIF, WebP, then JPEG"
            );
        }

        let portrait = figure(3);
        assert!(portrait.contains("images/003-640.jpg 640w, images/003-2048.jpg 683w"));
        assert!(
            !portrait.contains("003-1280"),
            "a width larger than the primary raster is skipped"
        );
        assert_eq!(
            image::image_dimensions(images.join("003-2048.jpg")).unwrap(),
            (683, 2048)
        );
        assert!(portrait.contains("width=\"683\" height=\"2048\""));
        assert!(
            figure(2).contains("href=\"images/002-2048.jpg\""),
            "the full-size link keeps the primary image"
        );
        assert_eq!(fs::read_dir(images).unwrap().count(), 25);
        eprintln!(
            "Album responsive browser fixture: {}",
            output.folder.display()
        );
    }
}

#[cfg(test)]
mod story_export_tests {
    use super::*;
    use crate::album::{
        layout::{Grid, Span},
        story::{Block, Kind},
    };

    #[test]
    fn album_story_exports_offline_and_with_hosted_link_previews() {
        let temp = tempfile::tempdir().unwrap();
        let (catalog, mut album) = super::tests::album_fixture(temp.path(), 5);
        let ids: Vec<_> = album.cells.iter().map(|cell| cell.photo).collect();
        album.output.formats = Formats::WebP;
        album.page.lede = "Seasons & trails".into();
        album.page.published_url = "https://example.org/albums/winter/index.html?ref=shared#old".into();
        album.responsive_grids[0] = Some(Grid { columns: 3, gutter: 20.0, ..Grid::default() });
        album.responsive_grids[1] = Some(Grid { columns: 2, gutter: 8.0, ..Grid::default() });
        album.cells[1].open_full = true;
        album.cells[2].responsive_spans[0] = Some(Span::full(1));
        album.story = vec![
            Block { id: 1, kind: Kind::Section, text: "Opening <view>".into(), before: Some(ids[0]) },
            Block { id: 2, kind: Kind::Heading, text: "Along the ridge".into(), before: Some(ids[2]) },
            Block { id: 3, kind: Kind::Paragraph, text: "Wind & ice\nLook <closely>.".into(), before: Some(ids[2]) },
            Block { id: 4, kind: Kind::Section, text: "Return".into(), before: Some(ids[4]) },
        ];
        let mut request = Request::new(&catalog, &album, "Field notes".into(), "Snow <2026>".into(), "en".into());
        request.photos[0].item.origin = crate::catalog::Origin::File { path: temp.path().join("offline.png") };
        let parent = std::env::var_os("LAIKA_ALBUM_A21_FIXTURE")
            .map_or_else(|| temp.path().join("output"), PathBuf::from);
        fs::create_dir_all(&parent).unwrap();

        let hosted = run(&request, &Destination::Export(parent.clone()), &Progress::default()).unwrap().unwrap();
        assert_eq!(hosted.skipped.len(), 1);
        let html = fs::read_to_string(hosted.folder.join("index.html")).unwrap();
        assert!(html.contains("property=\"og:title\" content=\"Snow &lt;2026&gt;\""));
        assert!(html.contains("property=\"og:description\" content=\"Seasons &amp; trails\""));
        assert!(html.contains("property=\"og:url\" content=\"https://example.org/albums/winter/index.html?ref=shared\""));
        assert!(html.contains("content=\"https://example.org/albums/winter/images/002-social.jpg\""));
        assert!(hosted.folder.join("images/002-social.jpg").is_file());
        assert!(html.contains("href=\"#section-4\">Return"));
        assert!(html.contains("id=\"section-1\" aria-labelledby=\"section-title-1\""));
        assert!(html.find("Opening &lt;view&gt;</h2>").unwrap() < html.find("<figure id=\"photo-1\"").unwrap());
        assert!(html.contains("<p>Wind &amp; ice\nLook &lt;closely&gt;.</p>"));
        assert!(html.contains("#gallery-2 { --gutter: 20px; }"));
        assert!(html.contains("#gallery-2 { --gutter: 8px; }"));
        assert!(html.contains("#photo-2 { grid-column: 1 / span 3;"));
        let reexport = run(&request, &Destination::ReExport(hosted.folder), &Progress::default()).unwrap().unwrap();
        assert_eq!(reexport.reused, 4);

        let independent = parent.join("single.html");
        let output = run(&request, &Destination::SingleFile(independent.clone()), &Progress::default()).unwrap().unwrap();
        assert_eq!(output.folder, independent.canonicalize().unwrap());
        assert_eq!(output.files_written, 1);
        let html = fs::read_to_string(&independent).unwrap();
        assert_eq!(html.matches("src=\"data:image/webp;base64,").count(), 4);
        assert!(!html.contains("src=\"images/") && !html.contains("srcset="));
        assert!(!html.contains("property=\"og:image\""));
        assert!(html.contains("data-lightbox=\"gallery\""));
        assert!(html.contains("href=\"#section-4\">Return"));
        assert_eq!(output.total_bytes, html.len() as u64);
        assert!(run(&request, &Destination::SingleFile(independent.clone()), &Progress::default()).is_err());
        assert_eq!(fs::read_to_string(independent).unwrap(), html);
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 2);
    }
}
