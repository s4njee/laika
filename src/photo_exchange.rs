//! Exchange developed photos with other applications using the clipboard or a native file drag.

mod clipboard;

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_pre::{Context, ExternalDragPayload, FileDragPaths, Image, ImageFormat, Task};

use crate::app::{Laika, LibraryView, Module};
use crate::catalog::PhotoId;
use crate::export::{self, DragPhotoAs, ExportSettings, Item, PresetPurpose, Presets};
use crate::importer::ImportEdits;
use crate::{ingest, settings};

impl Laika {
    fn clipboard_render_settings(&self) -> ExportSettings {
        self.copy_render_settings(
            PresetPurpose::Clipboard,
            &Presets::load(&export::presets_path()),
        )
    }

    pub(crate) fn can_copy_photo(&self) -> bool {
        (self.module == Module::Develop
            || self.module == Module::Library && self.library_view == LibraryView::Loupe)
            && self.catalog.contains(self.selected)
            && self.catalog.photo(self.selected).exif.video.is_none()
    }

    pub(crate) fn can_paste_photo(&self) -> bool {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.sample_session.is_some() {
            return false;
        }
        self.db.is_some() && self.module != Module::Album && !self.importing
    }

    pub(crate) fn copy_photo(&mut self, cx: &mut Context<Self>) {
        if !self.can_copy_photo() {
            return;
        }
        let item = Item::from_app(self, self.selected);
        let settings = self.clipboard_render_settings();
        let generation = self.generation;
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(previous) = self.clipboard_photo_cancel.replace(cancel.clone()) {
            previous.store(true, Ordering::Relaxed);
        }
        let render_cancel = cancel.clone();
        let job = cx.background_executor().spawn(async move {
            export::clipboard_rendition(&item, &settings, clipboard::png_fallback(settings.file_type), &render_cancel)
        });
        cx.spawn(async move |app, cx| {
            let result = job.await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let Some(delivery) = app
                .update(cx, |app, cx| {
                    if app.generation != generation {
                        return None;
                    }
                    match result {
                        Ok((format, bytes, fallback)) => Some(clipboard::write(
                            cx,
                            format,
                            bytes,
                            fallback,
                            cancel.clone(),
                        )),
                        Err(error) => Some(Task::ready(Err(error))),
                    }
                })
                .ok()
                .flatten()
            else {
                return;
            };
            let result = delivery.await;
            app.update(cx, |app, cx| {
                if app.generation == generation && !cancel.load(Ordering::Relaxed) {
                    app.clipboard_photo_cancel = None;
                    match result {
                        Ok(()) => app.show_notice("Copied photo to clipboard", cx),
                        Err(error) => app.show_notice(format!("Couldn’t copy photo. {error}"), cx),
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn paste_photo(&mut self, cx: &mut Context<Self>) {
        if !self.can_paste_photo() {
            return;
        }
        let folder = self.catalog_path.with_file_name("Clipboard");
        let generation = self.generation;
        let clipboard = clipboard::read(cx);
        cx.spawn(async move |app, cx| {
            let result = match clipboard.await {
                Ok(image) => {
                    cx.background_executor()
                        .spawn(async move { stage_paste(&folder, image) })
                        .await
                }
                Err(error) => Err(error),
            };
            app.update(cx, |app, cx| {
                if app.generation != generation || !app.can_paste_photo() {
                    return;
                }
                let result = result.and_then(|(mut file, report)| {
                    app.commit_file_import(&report, ImportEdits::default(), app.module, cx)?;
                    file.disable_cleanup(true);
                    Ok(())
                });
                match result {
                    Ok(()) => app.show_notice("Pasted photo into catalog", cx),
                    Err(error) => app.show_notice(format!("Couldn’t paste photo. {error}"), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn drag_photo_out(
        &mut self,
        id: PhotoId,
        alt: bool,
        cx: &mut Context<Self>,
    ) -> Option<ExternalDragPayload> {
        if !self.catalog.contains(id) || self.catalog.photo(id).exif.video.is_some() {
            return None;
        }
        let setting = if alt {
            &settings::DRAG_PHOTO_ALT
        } else {
            &settings::DRAG_PHOTO
        };
        let action = self.catalog_setting(setting);
        let item = Item::from_app(self, id);
        let recipe = self.clipboard_render_settings();
        let protect_original = self
            .catalog_setting(&settings::EXPORT_STRIP_LOCATION)
            .unwrap_or(false);
        let cache = crate::app_paths::cache_dir().join("drag-out");
        match drag_file(&item, &recipe, action, protect_original, &cache) {
            Ok(path) => Some(ExternalDragPayload::Files(FileDragPaths::new([(
                path, false,
            )]))),
            Err(error) => {
                self.show_notice(format!("Couldn’t drag photo out. {error}"), cx);
                None
            }
        }
    }
}

fn stage_paste(
    folder: &Path,
    image: Image,
) -> Result<(tempfile::NamedTempFile, ingest::Report), String> {
    let format = match image.format {
        ImageFormat::Png => image::ImageFormat::Png,
        ImageFormat::Jpeg => image::ImageFormat::Jpeg,
        ImageFormat::Tiff => image::ImageFormat::Tiff,
        ImageFormat::Webp => image::ImageFormat::WebP,
        ImageFormat::Bmp => image::ImageFormat::Bmp,
        ImageFormat::Gif => image::ImageFormat::Gif,
        ImageFormat::Ico => image::ImageFormat::Ico,
        ImageFormat::Pnm => image::ImageFormat::Pnm,
        ImageFormat::Svg => return Err("Copy a raster image and try again.".into()),
    };
    let decoded = image::load_from_memory_with_format(&image.bytes, format)
        .map_err(|error| format!("The clipboard image could not be decoded. {error}"))?;
    let (bytes, extension) = match image.format {
        ImageFormat::Png => (image.bytes, ".png"),
        ImageFormat::Jpeg => (image.bytes, ".jpg"),
        ImageFormat::Tiff => (image.bytes, ".tif"),
        ImageFormat::Webp => (image.bytes, ".webp"),
        _ => {
            let mut output = Cursor::new(Vec::new());
            decoded
                .write_to(&mut output, image::ImageFormat::Png)
                .map_err(|error| error.to_string())?;
            (output.into_inner(), ".png")
        }
    };
    std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let mut file = tempfile::Builder::new()
        .prefix("Clipboard-")
        .suffix(extension)
        .tempfile_in(folder)
        .map_err(|error| error.to_string())?;
    file.write_all(&bytes).map_err(|error| error.to_string())?;
    let candidate = ingest::Candidate {
        path: file.path().into(),
        name: file
            .path()
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        size: bytes.len() as u64,
    };
    let plan = ingest::Plan {
        skip_duplicates: false,
        ..Default::default()
    };
    let mut report = ingest::run(
        &[candidate],
        &plan,
        &Default::default(),
        &AtomicBool::new(false),
        &|_| {},
    );
    if report.imported.is_empty() {
        return Err(report
            .failed
            .pop()
            .map(|(_, error)| error)
            .unwrap_or_else(|| "No photo was imported.".into()));
    }
    Ok((file, report))
}

fn drag_file(
    item: &Item,
    recipe: &ExportSettings,
    action: DragPhotoAs,
    protect_original: bool,
    cache: &Path,
) -> Result<PathBuf, String> {
    let original = if action == DragPhotoAs::Original && !item.private_location && !protect_original
    {
        let path = item
            .original_path()
            .filter(|path| path.is_file())
            .ok_or("The original is unavailable.")?;
        Some(path)
    } else {
        None
    };
    std::fs::create_dir_all(cache).map_err(|error| error.to_string())?;
    prune_drag_files(cache);
    // Receivers can open the path after the drag session has ended.
    let stage = tempfile::Builder::new()
        .prefix("photo-")
        .tempdir_in(cache)
        .map_err(|error| error.to_string())?;
    if let Some(path) = original {
        // Wayland lets recipients request a move. Only hand out a disposable copy.
        let name = path.file_name().ok_or("The original has no filename.")?;
        std::fs::copy(path, stage.path().join(name)).map_err(|error| error.to_string())?;
        return Ok(stage.keep().join(name));
    }
    let stem = Path::new(&item.name)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    let stem = crate::filename::segment(&stem);
    let stem = if stem.is_empty() { "Photo" } else { &stem };
    let extension = item.file_type(recipe).extension(&item.name);
    let name = format!("{stem}.{extension}");
    export::write_new(item, recipe, &stage.path().join(&name))?;
    Ok(stage.keep().join(name))
}

fn prune_drag_files(cache: &Path) {
    let Ok(entries) = std::fs::read_dir(cache) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with("photo-")
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
            && entry
                .metadata()
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age >= Duration::from_secs(24 * 60 * 60))
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Catalog, Origin};
    use crate::export::FileType;
    use crate::imaging::output::{ColorSpace, Resize};

    #[test]
    fn photo_drag_renders_the_preset_and_protects_originals_with_private_locations() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("scene.png");
        image::RgbImage::from_pixel(96, 48, image::Rgb([46, 90, 126]))
            .save(&source)
            .unwrap();
        let mut photo = Catalog::sample().photos()[0].clone();
        photo.name = "scene.png".into();
        photo.origin = Origin::File {
            path: source.clone(),
        };
        photo.settings = Default::default();
        let mut item = Item::of(&photo);
        let cache = dir.path().join("drag-out");
        let recipe = ExportSettings {
            file_type: FileType::Png,
            color_space: ColorSpace::AdobeRgb,
            resize: Some(Resize::LongEdge(48)),
            strip_location: true,
            ..Default::default()
        };
        let original = drag_file(&item, &recipe, DragPhotoAs::Original, false, &cache).unwrap();
        assert!(original.starts_with(&cache));
        assert_eq!(original.file_name(), source.file_name());
        assert_eq!(
            std::fs::read(&original).unwrap(),
            std::fs::read(&source).unwrap()
        );
        std::fs::rename(&original, dir.path().join("received.png")).unwrap();
        assert!(source.is_file());
        let staged = drag_file(&item, &recipe, DragPhotoAs::Rendition, false, &cache).unwrap();
        assert_eq!(staged.file_name().unwrap(), "scene.png");
        assert!(staged.starts_with(&cache));
        assert_eq!(image::image_dimensions(&staged).unwrap(), (48, 24));
        use image::ImageDecoder;
        let mut decoder = image::ImageReader::open(&staged)
            .unwrap()
            .into_decoder()
            .unwrap();
        assert!(decoder.icc_profile().unwrap().is_some());

        item.private_location = true;
        let protected = drag_file(&item, &recipe, DragPhotoAs::Original, false, &cache).unwrap();
        assert_ne!(protected, staged);
        assert!(protected.starts_with(&cache));
        assert_eq!(image::image_dimensions(&protected).unwrap(), (48, 24));
        assert_eq!(image::image_dimensions(&source).unwrap(), (96, 48));
    }

    #[test]
    fn invalid_clipboard_image_never_creates_a_photo_file() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Clipboard");
        let invalid = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
        assert!(stage_paste(&folder, invalid).is_err());
        assert!(!folder.exists());
    }
}
