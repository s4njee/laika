//! The desktop welcome screen and its disposable sample catalog.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, atomic::AtomicBool};

use gpui_pre::{Context, FontWeight, IntoElement, PathPromptOptions, div, prelude::*, px};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};

use crate::app::{Laika, Module};
use crate::assets::Icon;
use crate::catalog::Catalog;
use crate::db::Db;
use crate::ingest::{self, Known, Mode, Naming, Plan, Report};
use crate::save::Store;
use crate::ui::{self, MONO, icon, palette, theme};

const SAMPLE_CATALOG: &str = "Sample photos.laika";
const SAMPLE_FILES: [(&str, &[u8]); 3] = [
    (
        "Frozen-harbor.nef",
        include_bytes!("../assets/welcome-samples/Frozen-harbor.nef"),
    ),
    (
        "Canal-light.jpg",
        include_bytes!("../assets/welcome-samples/Canal-light.jpg"),
    ),
    (
        "Winter-rooftops.jpg",
        include_bytes!("../assets/welcome-samples/Winter-rooftops.jpg"),
    ),
];

pub(crate) struct SampleSession {
    directory: tempfile::TempDir,
    pub(crate) return_path: PathBuf,
    return_store: Store,
}

impl SampleSession {
    pub(crate) fn contains_catalog(&self, path: &std::path::Path) -> bool {
        path == self.directory.path().join(SAMPLE_CATALOG)
    }
}

impl Laika {
    pub(crate) fn on_welcome_screen(&self) -> bool {
        self.db.is_some() && !self.welcome_dismissed && self.sample_session.is_none()
            && (self.welcome_startup || self.welcome_when_empty && !self.has_photos())
    }

    pub(crate) fn render_welcome(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let busy = self.welcome_pending;
        let card = |action: Button, description: &'static str| {
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(t.spacing.medium))
                .p(px(t.spacing.large))
                .rounded(px(t.radii.large))
                .border_1()
                .border_color(p.border)
                .bg(p.surface)
                .child(action.size(ButtonSize::Large).disabled(busy))
                .child(div().text_color(p.text_muted).child(description))
        };
        let folder = card(
            Button::new("Add a folder")
                .id(ui::id("welcome-folder"))
                .variant(ButtonVariant::Outline)
                .leading(icon(Icon::Folder, 16.0, p.text))
                .on_click(cx.listener(|this, _, _, cx| this.pick_welcome_path(true, cx))),
            "Keep files in their folders and review what to add.",
        );
        let photo = card(
            Button::new("Open one photo")
                .id(ui::id("welcome-photo"))
                .variant(ButtonVariant::Outline)
                .leading(icon(Icon::ViewLoupe, 16.0, p.text))
                .on_click(cx.listener(|this, _, _, cx| this.pick_welcome_path(false, cx))),
            "Choose a file and start editing in Develop.",
        );
        let samples = card(
            Button::new("Look around")
                .id(ui::id("welcome-samples"))
                .variant(ButtonVariant::Outline)
                .leading(icon(Icon::Gallery, 16.0, p.text))
                .on_click(cx.listener(|this, _, _, cx| this.open_sample_catalog(cx))),
            "Try editing real photos in a temporary sample catalog.",
        );
        let apple = crate::host::PHOTOS_LIBRARY.then(|| {
            card(
                Button::new("Apple Photos")
                    .id(ui::id("welcome-apple-photos"))
                    .variant(ButtonVariant::Outline)
                    .leading(icon(Icon::Aperture, 16.0, p.text))
                    .on_click(cx.listener(|this, _, _, cx| this.open_welcome_apple_photos(cx))),
                "Import from your library. macOS may require Full Disk Access.",
            )
        });
        div()
            .id(ui::id("welcome-screen"))
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.background)
            .px(px(32.0))
            .child(
                div()
                    .w_full()
                    .max_w(px(940.0))
                    .flex()
                    .flex_col()
                    .gap(px(24.0))
                    .child(
                        div()
                            .text_size(px(34.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .debug_selector(|| "welcome-heading".into())
                            .child("Welcome to Laika"),
                    )
                    .child(div().debug_selector(|| "welcome-continue".into()).child(
                        Button::new("Continue to catalog")
                            .id(ui::id("welcome-continue"))
                            .variant(ButtonVariant::Secondary)
                            .disabled(busy)
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.welcome_startup = false;
                                app.welcome_dismissed = true;
                                cx.notify();
                            })),
                    ))
                    .child(div().flex().gap(px(t.spacing.medium)).child(folder).child(photo).child(samples).children(apple))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(t.spacing.small))
                            .rounded(px(t.radii.medium))
                            .border_1()
                            .border_color(p.border)
                            .py(px(t.spacing.large))
                            .text_color(p.text_muted)
                            .child(icon(Icon::Upload, 16.0, p.text_muted))
                            .child(if busy { "Getting your workspace ready…" } else { "Or drop photos or folders here" }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(t.spacing.xsmall))
                            .text_color(p.text_muted)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(t.spacing.small))
                                    .child("Catalog location")
                                    .child(div().font_family(MONO).min_w(px(0.0)).child(self.catalog_path.display().to_string()))
                                    .child(
                                        Button::new("Change location…")
                                            .id(ui::id("welcome-change-catalog"))
                                            .variant(ButtonVariant::Ghost)
                                            .size(ButtonSize::Small)
                                            .disabled(busy)
                                            .on_click(cx.listener(|this, _, _, cx| this.choose_welcome_catalog(cx))),
                                    ),
                            )
                            .child("Develop edits are stored in the catalog. Your originals stay untouched."),
                    ),
            )
    }

    fn choose_welcome_catalog(&mut self, cx: &mut Context<Self>) {
        let directory = self
            .catalog_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let target = cx.prompt_for_new_path(directory, Some("Laika Catalog.laika"));
        let generation = self.generation;
        cx.spawn(async move |app, cx| {
            let Ok(Ok(Some(path))) = target.await else {
                return;
            };
            app.update(cx, |app, cx| {
                if app.generation == generation && app.on_welcome_screen() && !app.welcome_pending {
                    app.open_catalog_at(path, true, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn pick_welcome_path(&mut self, folder: bool, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some(if folder { "Add folder" } else { "Open photo" }.into()),
        });
        let generation = self.generation;
        cx.spawn(async move |app, cx| {
            let picked = picked.await;
            app.update(cx, |app, cx| {
                if app.generation != generation || !app.on_welcome_screen() {
                    return;
                }
                match picked {
                    Ok(Ok(Some(paths))) => app.open_paths(paths, cx),
                    Ok(Err(error)) => {
                        app.show_notice(format!("Couldn't open the file chooser: {error}"), cx)
                    }
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
    }

    fn open_sample_catalog(&mut self, cx: &mut Context<Self>) {
        let Some(return_store) = self.db.clone() else {
            return;
        };
        if self.welcome_pending || self.import_dialog.is_some() {
            return;
        }
        if let Err(error) = self.flush_blocking() {
            self.show_notice(error, cx);
            return;
        }
        self.welcome_pending = true;
        cx.notify();
        let generation = self.generation;
        let job = cx.background_executor().spawn(async { prepare_samples() });
        cx.spawn(async move |app, cx| {
            let result = job.await;
            app.update(cx, |app, cx| {
                if app.generation != generation {
                    return;
                }
                app.welcome_pending = false;
                if !app.on_welcome_screen() || app.import_dialog.is_some() {
                    cx.notify();
                    return;
                }
                let (directory, path, db, catalog, report) = match result {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        app.show_notice(format!("Couldn't open the sample photos: {error}"), cx);
                        return;
                    }
                };
                app.sample_session = Some(SampleSession {
                    directory,
                    return_path: app.catalog_path.clone(),
                    return_store,
                });
                app.replace_catalog(Arc::new(Mutex::new(db)), catalog, path, cx);
                if let Err(error) = app.commit_file_import(&report, crate::importer::ImportEdits::default(), Module::Library, cx) {
                    app.close_sample_catalog(cx);
                    app.show_notice(format!("Couldn't open the sample photos: {error}"), cx);
                } else {
                    if let Some(first) = app.catalog.photos().first() {
                        app.select(first.id, cx);
                    }
                    app.set_module(Module::Develop, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn close_sample_catalog(&mut self, cx: &mut Context<Self>) {
        let Some(session) = &self.sample_session else {
            return;
        };
        let store = session.return_store.clone();
        let path = session.return_path.clone();
        let original = crate::save::lock(&store).load();
        match original {
            Ok(Some(catalog)) => {
                self.replace_catalog(store, catalog, path, cx);
                self.catalog_dialog = None;
            }
            Ok(None) => self.show_notice("Couldn't reopen your catalog.", cx),
            Err(error) => self.show_notice(error, cx),
        }
    }
}

fn read_for_reference(paths: &[PathBuf]) -> Report {
    let cancel = AtomicBool::new(false);
    let mut candidates = ingest::scan(paths, &cancel);
    // Present the RAW first when exploring the sample catalog.
    candidates.sort_by_key(|candidate| !crate::imaging::raw::is_raw(&candidate.path));
    let plan = Plan {
        mode: Mode::Add,
        destination: None,
        dated_folders: false,
        naming: Naming::Original,
        ..Default::default()
    };
    ingest::run(&candidates, &plan, &Known::default(), &cancel, &|_| {})
}

fn import_failure(report: &Report) -> String {
    report.failed.first().map_or_else(
        || "Couldn't open the photo. Check that the file is accessible, then try again.".into(),
        |(path, reason)| ingest::import_failure(path, reason),
    )
}

fn prepare_samples() -> Result<(tempfile::TempDir, PathBuf, Db, Catalog, Report), String> {
    let directory = tempfile::Builder::new()
        .prefix("laika-samples-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let photos = directory.path().join("Photos");
    std::fs::create_dir(&photos).map_err(|e| e.to_string())?;
    let paths = SAMPLE_FILES.map(|(name, _)| photos.join(name));
    for (path, (_, bytes)) in paths.iter().zip(SAMPLE_FILES) {
        std::fs::write(path, bytes).map_err(|e| e.to_string())?;
    }
    let report = read_for_reference(&paths);
    if report.imported.len() != SAMPLE_FILES.len() {
        return Err(import_failure(&report));
    }
    let path = directory.path().join(SAMPLE_CATALOG);
    let (db, catalog) = Db::create(&path, "Sample photos")?;
    Ok((directory, path, db, catalog, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_samples_include_a_readable_raw_and_live_in_a_temporary_catalog() {
        let (directory, path, db, catalog, report) = prepare_samples().unwrap();
        assert!(path.starts_with(directory.path()));
        assert!(catalog.photos().is_empty());
        assert_eq!(report.imported.len(), SAMPLE_FILES.len());
        let raw = &report.imported[0];
        assert!(crate::imaging::raw::is_raw(&raw.path));
        assert!(raw.info.exif.camera.contains("D70s"));
        assert!(raw.info.as_shot.is_some());
        assert!(
            report
                .imported
                .iter()
                .all(|photo| photo.path.starts_with(directory.path()))
        );
        assert!(
            report
                .imported
                .iter()
                .all(|photo| !photo.created && photo.source == photo.path)
        );
        drop(db);
        directory.close().unwrap();
        assert!(!path.exists());
    }
}
