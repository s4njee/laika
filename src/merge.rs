//! Photo → Merge, from the catalog selection to an editable DNG.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering::Relaxed},
};

use gpui_pre::{Context, PromptButton, PromptLevel, Window};

use crate::{
    activity::{Failure, Meter},
    app::Laika,
    catalog::{Exif, Origin, PhotoId},
    export::{self, Progress},
    imaging::{
        self, Prepared, Settings, SourceImage,
        merge::{Frame, Options},
    },
    settings::{
        MERGE_ALIGN, MERGE_AUTO_TONE, MERGE_BOUNDARY_WARP, MERGE_DEGHOST, MERGE_FILL_EDGES,
        MERGE_PROJECTION, MERGE_STACK,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Hdr,
    Panorama,
    HdrPanorama,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Self::Hdr => "HDR",
            Self::Panorama => "Panorama",
            Self::HdrPanorama => "HDR Panorama",
        }
    }
}

struct Input {
    path: PathBuf,
    exif: Exif,
}

struct Job {
    mode: Mode,
    groups: Vec<Vec<Input>>,
    beside: PathBuf,
    claimed: HashSet<PathBuf>,
    options: Options,
    auto_tone: bool,
}

struct Output {
    path: PathBuf,
    dimensions: String,
    length: u64,
    settings: Settings,
}

fn exposure(path: &Path, fallback: &Exif) -> Option<f32> {
    #[cfg(target_os = "macos")]
    let exact = imaging::macos::camera_info(path).map(|e| (e.exposure_time, e.f_number, e.iso));
    #[cfg(target_os = "linux")]
    let exact = imaging::exif::read_file(path).map(|e| (e.exposure_time, e.f_number, e.iso));
    let (time, aperture, iso) = exact.unwrap_or_default();
    let shutter = fallback.shutter.trim_end_matches(" s");
    let approximate = shutter
        .strip_prefix("1/")
        .and_then(|s| s.parse::<f64>().ok())
        .map(f64::recip)
        .or_else(|| shutter.parse().ok());
    let metadata_weight = time.or(approximate)?
        * iso
            .or_else(|| fallback.iso.trim_start_matches("ISO ").parse().ok())
            .unwrap_or(100.0)
        / aperture
            .or_else(|| fallback.aperture.trim_start_matches("ƒ/").parse().ok())
            .unwrap_or(1.0)
            .powi(2);
    let value = metadata_weight as f32;
    (value.is_finite() && value > 0.0).then_some(value)
}

impl Job {
    fn run(self, meter: &Progress) -> Result<Output, String> {
        let check = |portion: f32| {
            if meter.cancelled() {
                return Err("Merge cancelled.".into());
            }
            meter
                .done
                .store((portion * 100.0).round() as usize, Relaxed);
            Ok(())
        };
        check(0.0)?;
        let total: usize = self.groups.iter().map(Vec::len).sum();
        let mut loaded = 0;
        let group_count = self.groups.len() as f32;
        let mut panorama = Vec::new();
        let mut merged = None;
        for (index, group) in self.groups.into_iter().enumerate() {
            let mut frames = Vec::new();
            let start = index as f32 * 0.55 / group_count;
            let count = group.len() as f32;
            for (i, input) in group.into_iter().enumerate() {
                check(if self.mode == Mode::HdrPanorama {
                    start + (i as f32 / count) * 0.12 / group_count
                } else {
                    0.20 * loaded as f32 / total as f32
                })?;
                let exposure = exposure(&input.path, &input.exif);
                let source = imaging::decode::decode_file(&input.path, None)?;
                frames.push(Frame { source, exposure });
                loaded += 1;
            }
            match self.mode {
                Mode::Hdr => {
                    merged = Some(imaging::merge::hdr(&frames, self.options, |p| {
                        check(0.20 + p * 0.70)
                    })?)
                }
                Mode::Panorama => panorama = frames,
                Mode::HdrPanorama => {
                    let hdr = imaging::merge::hdr(&frames, self.options, |p| {
                        check(start + (0.12 + p * 0.43) / group_count)
                    })?;
                    let shot = frames[0].source.shot.clone();
                    let source =
                        SourceImage::from_wide(hdr.width, hdr.height, hdr.linear).with_shot(shot);
                    panorama.push(Frame {
                        source,
                        exposure: None,
                    });
                }
            }
        }
        let merge = if let Some(merge) = merged {
            merge
        } else {
            let start = if self.mode == Mode::HdrPanorama {
                0.55
            } else {
                0.20
            };
            imaging::merge::panorama(&panorama, self.options, |p| {
                check(start + p * (0.90 - start))
            })?
        };
        drop(panorama);
        check(0.90)?;
        let folder = self
            .beside
            .parent()
            .ok_or("Choose originals with an output folder.")?;
        let mut file = tempfile::NamedTempFile::new_in(folder).map_err(|e| e.to_string())?;
        imaging::tiff_xmp::write_merged_dng(
            file.as_file_mut(),
            merge.width,
            merge.height,
            &merge.linear,
        )?;
        let dimensions = format!("{} × {}", merge.width, merge.height);
        let length = file.as_file().metadata().map_err(|e| e.to_string())?.len();
        file.as_file().sync_all().map_err(|e| e.to_string())?;
        drop(merge);
        let suffix = format!("-{}", self.mode.label().replace(' ', "-"));
        let path = loop {
            check(0.97)?;
            let path = crate::external::handoff_path(&self.beside, "dng", &suffix, |path| {
                self.claimed.contains(path) || path.symlink_metadata().is_ok()
            });
            match file.persist_noclobber(&path) {
                Ok(_) => break path,
                Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    file = error.file
                }
                Err(error) => return Err(error.error.to_string()),
            }
        };
        let mut settings = Settings::default();
        if self.auto_tone
            && let Ok(source) = imaging::decode::decode_file(&path, Some(640))
        {
            settings = imaging::auto_tone(&Prepared::for_one_develop(Arc::new(source)), &settings);
        }
        meter.done.store(100, Relaxed);
        Ok(Output {
            path,
            dimensions,
            length,
            settings,
        })
    }
}

impl Laika {
    fn merge_selection(&self) -> Vec<PhotoId> {
        let mut ids = self.selected_photos();
        if ids.len() == 1
            && let Some(stack) = self.catalog.stacks.containing(ids[0])
        {
            ids = stack.members.clone();
        }
        self.merge_originals(ids)
    }

    fn merge_originals(&self, mut ids: Vec<PhotoId>) -> Vec<PhotoId> {
        let mut originals = HashSet::new();
        ids.retain(|&id| {
            self.catalog.contains(id) && {
                let photo = self.catalog.photo(id);
                photo.exif.video.is_none()
                    && photo
                        .origin
                        .path()
                        .is_some_and(|path| originals.insert(path))
            }
        });
        ids.sort_by_key(|&id| (self.catalog.photo(id).captured_at, id));
        ids
    }

    pub(crate) fn can_merge(&self) -> bool {
        self.db.is_some() && !self.activity.running("Merge") && self.merge_selection().len() >= 2
    }

    pub(crate) fn confirm_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_merge() {
            return;
        }
        let sources = self.merge_selection();
        let generation = self.generation;
        let prompt = window.prompt(
            PromptLevel::Info,
            "Merge Photos",
            Some("Create a new linear DNG. Choose HDR for an exposure bracket, Panorama for overlapping frames, or HDR Panorama for overlapping brackets grouped into stacks."),
            &[
                PromptButton::ok("HDR"),
                PromptButton::new("Panorama"),
                PromptButton::new("HDR Panorama"),
                PromptButton::cancel("Cancel"),
            ],
            cx,
        );
        cx.spawn(async move |app, cx| {
            let mode = match prompt.await {
                Ok(0) => Mode::Hdr,
                Ok(1) => Mode::Panorama,
                Ok(2) => Mode::HdrPanorama,
                _ => return,
            };
            app.update(cx, |app, cx| {
                if app.generation == generation {
                    app.launch_merge(sources, mode, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn merge_hdr_now(&mut self, cx: &mut Context<Self>) {
        if self.can_merge() {
            self.launch_merge(self.merge_selection(), Mode::Hdr, cx);
        }
    }

    fn launch_merge(&mut self, mut sources: Vec<PhotoId>, mode: Mode, cx: &mut Context<Self>) {
        if self.db.is_none() || self.activity.running("Merge") {
            return;
        }
        if mode == Mode::HdrPanorama {
            sources = sources
                .iter()
                .flat_map(|id| {
                    self.catalog
                        .stacks
                        .containing(*id)
                        .map(|group| group.members.as_slice())
                        .unwrap_or(std::slice::from_ref(id))
                        .iter()
                        .copied()
                })
                .collect();
        }
        sources = self.merge_originals(sources);
        if sources.len() < 2 {
            return;
        }
        let grouped = if mode == Mode::HdrPanorama {
            let mut groups: Vec<Vec<PhotoId>> = Vec::new();
            for &id in &sources {
                if let Some(group) = groups.iter_mut().find(|group| {
                    self.catalog
                        .stacks
                        .containing(group[0])
                        .is_some_and(|stack| stack.members.contains(&id))
                }) {
                    group.push(id);
                } else {
                    groups.push(vec![id]);
                }
            }
            if groups.len() < 2 || groups.iter().any(|frames| frames.len() < 2) {
                self.show_notice(
                    "For HDR Panorama, select the photos from at least two bracket stacks.",
                    cx,
                );
                return;
            }
            groups
        } else {
            vec![sources.clone()]
        };
        let first = self.catalog.photo(sources[0]);
        let original = first.origin.path().expect("selected original");
        let names = sources
            .iter()
            .map(|&id| self.catalog.photo(id).name.clone())
            .collect::<Vec<_>>();
        let job = Job {
            mode,
            groups: grouped
                .into_iter()
                .map(|ids| {
                    ids.into_iter()
                        .map(|id| {
                            let photo = self.catalog.photo(id);
                            Input {
                                path: photo.origin.path().expect("selected original").to_owned(),
                                exif: photo.exif.clone(),
                            }
                        })
                        .collect()
                })
                .collect(),
            beside: if matches!(first.origin, Origin::ApplePhotos { .. }) {
                export::default_folder().join(original.file_name().unwrap_or(original.as_os_str()))
            } else {
                original.to_owned()
            },
            claimed: self
                .catalog
                .photos()
                .iter()
                .filter_map(|p| p.origin.path())
                .map(ToOwned::to_owned)
                .collect(),
            options: Options {
                align: self.prefs.value(&MERGE_ALIGN),
                deghost: self.prefs.value(&MERGE_DEGHOST) as f32 / 100.0,
                projection: self.prefs.value(&MERGE_PROJECTION),
                boundary_warp: self.prefs.value(&MERGE_BOUNDARY_WARP) as f32 / 100.0,
                fill_edges: self.prefs.value(&MERGE_FILL_EDGES),
            },
            auto_tone: self.prefs.value(&MERGE_AUTO_TONE),
        };
        let meter = Arc::new(Progress::default());
        meter.total.store(100, Relaxed);
        let activity = self.start_activity("Merge", Meter::Files(meter.clone()), cx);
        let generation = self.generation;
        let stack = self.prefs.value(&MERGE_STACK);
        let worker = meter.clone();
        let work = cx
            .background_executor()
            .spawn(async move { job.run(&worker) });
        self.show_notice("Merge started. See Activity for progress.", cx);
        cx.spawn(async move |app, cx| {
            let result = work.await;
            app.update(cx, |app, cx| match result {
                Ok(file) => {
                    if app.generation == generation {
                        let selected: Vec<_> = sources
                            .iter()
                            .copied()
                            .filter(|id| app.catalog.contains(*id))
                            .collect();
                        if let Some(&from) = selected.first() {
                            // A watched folder may already have imported the finished file.
                            let existing = app
                                .catalog
                                .photos()
                                .iter()
                                .find(|photo| photo.origin.path() == Some(file.path.as_path()))
                                .map(|photo| photo.id);
                            let id = existing.unwrap_or_else(|| {
                                app.catalog.add_edit(
                                    from,
                                    &file.path,
                                    Some(file.dimensions),
                                    Some(file.length),
                                    mode.label(),
                                )
                            });
                            let photo = app.catalog.photo_mut(id);
                            let key = format!(
                                "merge:{}",
                                sources
                                    .iter()
                                    .map(ToString::to_string)
                                    .collect::<Vec<_>>()
                                    .join(",")
                            );
                            let label = format!("Merge to {}", mode.label());
                            let value = names.join(", ");
                            if existing.is_some() {
                                photo.record(key, label, value);
                            } else {
                                photo.settings = file.settings;
                                photo.history[0] = crate::catalog::HistoryEntry {
                                    key,
                                    label,
                                    value,
                                    settings: file.settings,
                                };
                            }
                            if stack {
                                app.catalog.stacks.stack_merge(&selected, id);
                            }
                            app.dirty.insert(id);
                            app.catalog_dirty = true;
                            app.gallery = None;
                            app.timeline = None;
                            app.check_folders(cx);
                            app.save_now(cx);
                        }
                    }
                    app.finish_activity(
                        activity,
                        format!("Created {} DNG.", mode.label()),
                        Vec::new(),
                        Some(file.path),
                        cx,
                    );
                }
                Err(_) if meter.cancelled() => {
                    app.finish_activity(activity, "Merge cancelled.", Vec::new(), None, cx)
                }
                Err(error) => {
                    app.show_notice(format!("Couldn't merge. {error}"), cx);
                    app.finish_activity(
                        activity,
                        "Merge failed.",
                        vec![Failure::new(None, mode.label(), error)],
                        None,
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }
}
