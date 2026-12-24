//! Save the active photo through the desktop's save dialog.

#[cfg(all(target_os = "macos", not(test)))]
mod macos;
#[cfg(not(target_os = "macos"))]
mod options;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use gpui_pre::Context;

use crate::app::{Laika, Module};
use crate::export::{self, ExportSettings, FileType, Item, PresetPurpose, Presets};
use crate::settings::{SAVE_COPY_FOLDER, SAVE_COPY_FORMAT, SAVE_COPY_QUALITY};

struct Choice {
    path: PathBuf,
    format: FileType,
    quality: u8,
}

impl Laika {
    pub(crate) fn can_save_copy(&self) -> bool {
        !self.save_copy_open
            && self.export_dialog.is_none()
            && self.module != Module::Album
            && self.catalog.contains(self.selected)
            && self.photo().exif.video.is_none()
    }

    pub(crate) fn save_copy(&mut self, cx: &mut Context<Self>) {
        if !self.can_save_copy() {
            return;
        }
        let item = Item::from_app(self, self.selected);
        let settings = self.save_copy_settings(&Presets::load(&export::presets_path()));
        self.save_copy_open = true;
        #[cfg(target_os = "macos")]
        self.choose_save_copy_path(item, settings, self.generation, cx);
        #[cfg(not(target_os = "macos"))]
        self.open_save_copy_options(item, settings, cx);
    }

    fn save_copy_settings(&self, presets: &Presets) -> ExportSettings {
        let mut settings = self.copy_render_settings(PresetPurpose::SaveCopy, presets);
        if let Some(format) = self
            .catalog_setting(&SAVE_COPY_FORMAT)
            .map(|id| FileType::from_id(&id))
            .filter(|format| FileType::rendered_formats().any(|offered| offered == *format))
        {
            settings.file_type = format;
        }
        if let Some(quality) = self.catalog_setting(&SAVE_COPY_QUALITY) {
            settings.quality = quality;
            settings.size_limit_kb = None;
        }
        settings
    }

    fn choose_save_copy_path(
        &mut self,
        item: Item,
        mut settings: ExportSettings,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let folder = self
            .catalog_setting(&SAVE_COPY_FOLDER)
            .filter(|folder| folder.is_dir())
            .or_else(|| {
                item.original_path()
                    .and_then(Path::parent)
                    .filter(|folder| folder.is_dir())
                    .map(Path::to_owned)
            })
            .unwrap_or_else(|| {
                let home = crate::app_paths::user_dir();
                let pictures = home.join("Pictures");
                if pictures.is_dir() { pictures } else { home }
            });
        let stem = export::file_stem("{name}", "", &item, 1);
        let stem = if stem.is_empty() { "Photo" } else { &stem };
        let stem = format!("{stem} copy");
        let format = settings.file_type;
        let quality = settings.quality;
        #[cfg(all(target_os = "macos", not(test)))]
        let choose = {
            let lossless = settings.lossless;
            async move { macos::choose(&folder, &stem, format, quality, lossless).await }
        };
        #[cfg(any(test, not(target_os = "macos")))]
        let choose = {
            let name = format!("{stem}.{}", format.extensions()[0]);
            let answer = cx.prompt_for_new_path(&folder, Some(&name));
            async move {
                answer
                    .await
                    .map_err(|error| error.to_string())?
                    .map_err(|error| error.to_string())
                    .map(|path| {
                        path.map(|path| Choice {
                            path,
                            format,
                            quality,
                        })
                    })
            }
        };
        cx.spawn(async move |app, cx| {
            let selected = choose.await;
            if app
                .update(cx, |app, _| app.generation != generation)
                .unwrap_or(true)
            {
                app.update(cx, |app, cx| app.finish_save_copy(None, cx))
                    .ok();
                return;
            }
            let result = match selected {
                Ok(None) => None,
                Err(error) => Some(Err(error)),
                Ok(Some(choice)) => {
                    if choice.format != settings.file_type || choice.quality != settings.quality {
                        settings.size_limit_kb = None;
                    }
                    settings.file_type = choice.format;
                    settings.quality = choice.quality;
                    Some(match Destination::new(choice.path, choice.format) {
                        Ok(destination) => {
                            cx.background_executor()
                                .spawn(async move { destination.write(&item, &settings) })
                                .await
                        }
                        Err(error) => Err(error),
                    })
                }
            };
            app.update(cx, |app, cx| app.finish_save_copy(result, cx))
                .ok();
        })
        .detach();
    }

    fn finish_save_copy(
        &mut self,
        result: Option<Result<PathBuf, String>>,
        cx: &mut Context<Self>,
    ) {
        self.save_copy_open = false;
        match result {
            Some(Ok(path)) => self.show_notice(format!("Saved a copy to {}", path.display()), cx),
            Some(Err(error)) => self.show_notice(format!("Couldn’t save a copy. {error}"), cx),
            None => cx.notify(),
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct ExistingFile {
    modified: SystemTime,
    len: u64,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl ExistingFile {
    pub(crate) fn at(path: &Path) -> Result<Option<Self>, String> {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() => metadata,
            Ok(_) => return Err("Choose a regular file as the destination.".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Some(Self {
            modified: metadata.modified().map_err(|error| error.to_string())?,
            len: metadata.len(),
            #[cfg(unix)]
            identity: (metadata.dev(), metadata.ino()),
        }))
    }

    pub(crate) fn persist(path: &Path, expected: Option<Self>, temp: tempfile::NamedTempFile) -> Result<(), String> {
        if let Some(expected) = expected {
            if Self::at(path)? != Some(expected) {
                return Err("The destination changed while the file was prepared. Choose it again to replace it.".into());
            }
            temp.persist(path)
        } else {
            temp.persist_noclobber(path)
        }.map(|_| ()).map_err(|error| error.error.to_string())
    }
}

struct Destination {
    path: PathBuf,
    replacement: Option<ExistingFile>,
}

impl Destination {
    fn new(mut path: PathBuf, format: FileType) -> Result<Self, String> {
        let extensions = format.extensions();
        let replacement = match path.extension() {
            None => {
                path.set_extension(extensions[0]);
                None
            }
            Some(extension)
                if extensions
                    .iter()
                    .any(|suffix| extension.eq_ignore_ascii_case(suffix)) =>
            {
                ExistingFile::at(&path)?
            }
            Some(_) => {
                return Err(format!(
                    "Use the .{} extension for a {} copy.",
                    extensions[0],
                    format.label()
                ));
            }
        };
        Ok(Self { path, replacement })
    }

    fn write(self, item: &Item, settings: &ExportSettings) -> Result<PathBuf, String> {
        let source = item.original_path();
        let original = source.and_then(|path| path.canonicalize().ok());
        if source == Some(self.path.as_path())
            || original.is_some() && self.path.canonicalize().ok() == original
        {
            return Err("Choose a different name or folder to keep the original photo.".into());
        }
        let bytes = export::produce(item, settings, &AtomicBool::new(false))?;
        let folder = self.path.parent().ok_or("Choose a destination folder.")?;
        let mut temp =
            tempfile::NamedTempFile::new_in(folder).map_err(|error| error.to_string())?;
        temp.write_all(&bytes).map_err(|error| error.to_string())?;
        ExistingFile::persist(&self.path, self.replacement, temp)?;
        Ok(self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Origin;

    #[test]
    fn save_copy_preserves_the_source_and_a_file_created_after_the_dialog() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("original.png");
        image::RgbImage::from_pixel(12, 8, image::Rgb([80, 100, 120]))
            .save(&source)
            .unwrap();
        let bytes = std::fs::read(&source).unwrap();
        let mut photo = crate::catalog::Catalog::sample().photos()[0].clone();
        photo.origin = Origin::File {
            path: source.clone(),
        };
        photo.settings = Default::default();
        let item = Item::of(&photo);
        let settings = ExportSettings {
            file_type: FileType::Png,
            ..Default::default()
        };
        assert!(
            Destination::new(source.clone(), FileType::Png)
                .unwrap()
                .write(&item, &settings)
                .is_err()
        );
        assert_eq!(std::fs::read(&source).unwrap(), bytes);

        let adjacent = folder.path().join("copy");
        let target = adjacent.with_extension("png");
        let destination = Destination::new(adjacent, FileType::Png).unwrap();
        std::fs::write(&target, b"another writer arrived").unwrap();
        assert!(destination.write(&item, &settings).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"another writer arrived");

        let replacement = Destination::new(target.clone(), FileType::Png).unwrap();
        replacement.write(&item, &settings).unwrap();
        assert_eq!(image::image_dimensions(target).unwrap(), (12, 8));
    }
}
