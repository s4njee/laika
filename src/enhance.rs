//! Enhance creates physical derivatives and adds them to the catalog that started the job.

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, atomic::Ordering::Relaxed},
};

use gpui_pre::{Context, PromptButton, PromptLevel, Window};

use crate::{
    activity::{Failure, Meter, file_size},
    app::Laika,
    catalog::{Origin, Photo, PhotoId},
    export::{self, ExportSettings, Item, Progress},
    imaging::enhance::{Enhancer, Mode, write_linear_tiff},
    network::Network,
    settings::{ENHANCE_FOLDER, ENHANCE_STACK, MODEL_DOWNLOADS, WORK_OFFLINE},
    storage::Store,
};

struct Job {
    id: PhotoId,
    item: Item,
    beside: PathBuf,
}

struct ResultFile {
    of: PhotoId,
    path: PathBuf,
    dimensions: String,
    bytes: u64,
}

impl Job {
    fn run(
        self,
        model: &Enhancer,
        claimed: &HashSet<PathBuf>,
        progress: &Progress,
        advanced: impl FnMut(usize, usize),
    ) -> Result<ResultFile, String> {
        let (source, _) = export::render_pixels_with_proxies(
            &self.item,
            &ExportSettings::default(),
            &progress.cancel,
            None,
        )?;
        let image = model.process(&source, progress, advanced)?;
        drop(source);
        if progress.cancelled() {
            return Err("Enhance cancelled.".into());
        }
        let folder = self
            .beside
            .parent()
            .ok_or("Choose an Enhance output folder.")?;
        let mut file = tempfile::NamedTempFile::new_in(folder).map_err(|e| e.to_string())?;
        write_linear_tiff(&image, file.as_file_mut())?;
        file.as_file().sync_all().map_err(|e| e.to_string())?;
        let dimensions = format!("{} × {}", image.width(), image.height());
        let bytes = file.as_file().metadata().map_err(|e| e.to_string())?.len();
        loop {
            if progress.cancelled() {
                return Err("Enhance cancelled.".into());
            }
            let path = crate::external::handoff_path(&self.beside, "tif", "-Enhanced", |path| {
                claimed.contains(path) || path.symlink_metadata().is_ok()
            });
            match file.persist_noclobber(&path) {
                Ok(_) => {
                    return Ok(ResultFile {
                        of: self.id,
                        path,
                        dimensions,
                        bytes,
                    });
                }
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => file = e.file,
                Err(e) => return Err(e.error.to_string()),
            }
        }
    }
}

fn eligible(photo: &Photo) -> bool {
    photo.origin.path().is_some() && photo.exif.video.is_none()
}

fn run(
    jobs: Vec<Job>,
    mut claimed: HashSet<PathBuf>,
    network: Network,
    mode: Mode,
    download: bool,
    progress: &Progress,
) -> Result<(Vec<ResultFile>, Vec<Failure>), String> {
    if download {
        mode.model().download(&network, &progress.cancel)?;
    }
    if progress.cancelled() {
        return Ok((Vec::new(), Vec::new()));
    }
    let model = Enhancer::load(mode, &Store::Models.app_dir())?;
    let mut done = Vec::new();
    let mut failures = Vec::new();
    // Leave the final five percent of each photo for encoding and installing its TIFF.
    progress.total.store(jobs.len() * 100, Relaxed);
    for (i, job) in jobs.into_iter().enumerate() {
        if progress.cancelled() {
            break;
        }
        let failure = Failure::file(
            job.item
                .origin
                .path()
                .expect("eligible original")
                .to_path_buf(),
            "",
        );
        match job.run(&model, &claimed, progress, |tiles, total| {
            progress.done.store(i * 100 + tiles * 95 / total, Relaxed);
        }) {
            Ok(file) => {
                claimed.insert(file.path.clone());
                done.push(file);
            }
            Err(_) if progress.cancelled() => break,
            Err(reason) => failures.push(Failure { reason, ..failure }),
        }
        progress.done.store((i + 1) * 100, Relaxed);
    }
    Ok((done, failures))
}

impl Laika {
    pub(crate) fn can_enhance(&self) -> bool {
        self.db.is_some()
            && !self.activity.running("Enhance")
            && self
                .targets()
                .into_iter()
                .any(|id| self.catalog.contains(id) && eligible(self.catalog.photo(id)))
    }

    pub(crate) fn confirm_enhance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .enabled_commands(cx)
            .contains(&crate::shortcuts::Command::Enhance)
        {
            return;
        }
        let folder = self.prefs.get(&ENHANCE_FOLDER);
        let jobs: Vec<_> = self
            .targets()
            .into_iter()
            .filter(|&id| self.catalog.contains(id))
            .filter_map(|id| {
                let photo = self.catalog.photo(id);
                if !eligible(photo) {
                    return None;
                }
                let path = photo.origin.path()?;
                let name = path.file_name()?;
                let beside = if let Some(folder) = folder {
                    folder.join(name)
                } else if matches!(photo.origin, Origin::ApplePhotos { .. }) {
                    export::default_folder().join(name)
                } else {
                    path.to_owned()
                };
                Some(Job {
                    id,
                    item: Item::of(photo),
                    beside,
                })
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        let main = self.main_window;
        let generation = self.generation;
        let prompt = window.prompt(
            PromptLevel::Info,
            "Enhance",
            Some("Create a 16-bit linear TIFF for each selected photo. Super Resolution doubles the width and height. Denoise reduces image noise. Both run on this device."),
            &[
                PromptButton::ok("Super Resolution (2×)"),
                PromptButton::new("Denoise"),
                PromptButton::cancel("Cancel"),
            ],
            cx,
        );
        cx.spawn(async move |_, cx| {
            let mode = match prompt.await {
                Ok(0) => Mode::SuperResolution,
                Ok(1) => Mode::Denoise,
                _ => return,
            };
            main.update(cx, |app, window, cx| {
                if app.generation == generation && app.db.is_some() {
                    app.prepare_enhance(jobs, mode, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn prepare_enhance(
        &mut self,
        jobs: Vec<Job>,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let model = mode.model();
        if model.installed(&Store::Models.app_dir()) {
            self.launch_enhance(jobs, mode, false, cx);
            return;
        }
        if self.network.work_offline() {
            self.show_settings_notice(
                "Turn off Work offline to download the Enhance model.",
                WORK_OFFLINE.definition,
                cx,
            );
            return;
        }
        if !self.prefs.value(&MODEL_DOWNLOADS) {
            self.show_settings_notice(
                "Allow Model downloads to set up Enhance.",
                MODEL_DOWNLOADS.definition,
                cx,
            );
            return;
        }
        let detail = format!(
            "Download {} from GitHub ({}, {})? Photos are processed on this device.",
            model.label(),
            file_size(model.bytes() as u64),
            model.license(),
        );
        let prompt = window.prompt(
            PromptLevel::Info,
            "Download the Enhance model?",
            Some(&detail),
            &[
                PromptButton::ok("Download and Enhance"),
                PromptButton::cancel("Cancel"),
            ],
            cx,
        );
        let generation = self.generation;
        cx.spawn(async move |app, cx| {
            if prompt.await == Ok(0) {
                app.update(cx, |app, cx| {
                    if app.generation == generation && app.db.is_some() {
                        app.launch_enhance(jobs, mode, true, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn launch_enhance(
        &mut self,
        jobs: Vec<Job>,
        mode: Mode,
        download: bool,
        cx: &mut Context<Self>,
    ) {
        if self.activity.running("Enhance") {
            return;
        }
        let claimed = self
            .catalog
            .photos()
            .iter()
            .filter_map(|photo| photo.origin.path())
            .map(ToOwned::to_owned)
            .collect();
        let progress = Arc::new(Progress::default());
        let activity = self.start_activity("Enhance", Meter::Files(progress.clone()), cx);
        let generation = self.generation;
        let stack = self.prefs.value(&ENHANCE_STACK);
        let network = self.network.clone();
        let worker = progress.clone();
        let work = cx
            .background_executor()
            .spawn(async move { run(jobs, claimed, network, mode, download, &worker) });
        self.show_notice(
            format!("{} started. See Activity for progress.", mode.label()),
            cx,
        );
        cx.spawn(async move |app, cx| {
            let result = work.await;
            app.update(cx, |app, cx| {
                let (files, failures) = match result {
                    Ok(report) => report,
                    Err(_) if progress.cancelled() => (Vec::new(), Vec::new()),
                    Err(error) => (Vec::new(), vec![Failure::new(None, mode.label(), error)]),
                };
                let count = files.len();
                let first = files.first().map(|file| file.path.clone());
                let mut added = false;
                for file in files {
                    if app.generation != generation || !app.catalog.contains(file.of) {
                        continue;
                    }
                    let id = app.catalog.add_edit(
                        file.of,
                        &file.path,
                        Some(file.dimensions),
                        Some(file.bytes),
                        mode.label(),
                    );
                    let entry = &mut app.catalog.photo_mut(id).history[0];
                    entry.key = "enhance".into();
                    entry.label = "Enhance".into();
                    if stack {
                        app.catalog.stacks.stack_edit(file.of, id);
                    }
                    app.dirty.insert(id);
                    added = true;
                }
                if added {
                    app.catalog_dirty = true;
                    app.gallery = None;
                    app.timeline = None;
                    app.check_folders(cx);
                    app.save_now(cx);
                }
                let summary = if progress.cancelled() {
                    format!("Enhance cancelled. {count} TIFFs created.")
                } else if failures.is_empty() {
                    format!(
                        "Created {count} enhanced TIFF{}.",
                        if count == 1 { "" } else { "s" }
                    )
                } else {
                    format!("Enhance created {count} TIFFs. {} failed.", failures.len())
                };
                app.finish_activity(activity, &summary, failures, first, cx);
                app.show_notice(summary, cx);
            })
            .ok();
        })
        .detach();
    }
}
