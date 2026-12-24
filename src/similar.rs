//! Find Similar builds local features off the UI thread and shows an ephemeral ranked source.

use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, atomic::Ordering::Relaxed},
};

use gpui_pre::{
    AnyElement, Context, IntoElement, PromptButton, PromptLevel, Window, div, prelude::*, px,
};
use mkit::button::{Button, Size, Variant};

use crate::{
    activity::Meter,
    app::{Laika, LibraryView},
    catalog::{Origin, PhotoId, Source, load_source_with_proxies},
    db::SimilarMatches,
    export::Progress,
    imaging::{detect::ImageEncoder, models::Model},
    save::{Store as CatalogStore, lock},
    settings::{MODEL_DOWNLOADS, SIMILAR_INDEX, WORK_OFFLINE},
    smart_preview::Proxies,
    storage::Store,
    ui,
};

#[derive(Default)]
pub(crate) struct State {
    work: Option<Arc<Progress>>,
    request: Option<PhotoId>,
    import: BTreeSet<PhotoId>,
    result: Option<SearchResult>,
    asking: bool,
}

struct SearchResult {
    anchor: PhotoId,
    title: String,
    duplicates: Vec<(PhotoId, f32)>,
}

struct Job {
    store: CatalogStore,
    path: PathBuf,
    proxies: Option<Proxies>,
    candidates: Vec<(PhotoId, Origin)>,
    anchor: Option<PhotoId>,
    progress: Arc<Progress>,
}

struct Done {
    search: Option<SimilarMatches>,
    built: usize,
    skipped: usize,
}

impl Job {
    fn run(self, model_folder: PathBuf) -> Result<Done, String> {
        let reader = crate::db::SimilarityReader::open(&self.path)?;
        let mut candidates = self.candidates;
        if !candidates.is_empty() {
            let known = reader.indexed_photos()?;
            candidates.retain(|(id, _)| !known.contains(id));
        }
        let (mut built, mut skipped) = (0, 0);
        if !candidates.is_empty()
            && !self.progress.cancelled()
            && Model::MobileNet.installed(&model_folder)
        {
            self.progress.total.store(candidates.len(), Relaxed);
            let encoder = ImageEncoder::load(&model_folder)?;
            let mut batch = Vec::new();
            for (id, origin) in candidates {
                if self.progress.cancelled() {
                    break;
                }
                match load_source_with_proxies(&origin, Some(512), self.proxies.as_ref())
                    .and_then(|(source, _)| encoder.encode(source))
                {
                    Ok(features) => {
                        batch.push((id, features));
                        built += 1;
                    }
                    Err(error) => {
                        log::debug!("Similarity indexing skipped photo {id}: {error}");
                        skipped += 1;
                    }
                }
                self.progress.done.fetch_add(1, Relaxed);
                if batch.len() == 24 {
                    lock(&self.store).store_similar_photos(&batch)?;
                    batch.clear();
                }
            }
            if !batch.is_empty() && !self.progress.cancelled() {
                lock(&self.store).store_similar_photos(&batch)?;
            }
        }
        let search = if let Some(anchor) = self.anchor {
            reader.photos_like(anchor, &self.progress.cancel)?
        } else {
            None
        };
        Ok(Done {
            search,
            built,
            skipped,
        })
    }
}

impl Laika {
    fn similarity_enabled(&self) -> bool {
        self.db.is_some() && !self.safe_mode && self.catalog_setting(&SIMILAR_INDEX) != "never"
    }

    pub(crate) fn reset_similarity(&mut self, _: &mut Context<Self>) {
        if let Some(progress) = self.similarity.work.take() {
            progress.cancel.store(true, Relaxed);
        }
        self.similarity = State::default();
    }

    pub(crate) fn similarity_settings_changed(&mut self, cx: &mut Context<Self>) {
        if !self.similarity_enabled() {
            self.reset_similarity(cx);
            if !self.catalog.similar.is_empty() {
                self.catalog.similar.clear();
                self.catalog.similar_revision += 1;
            }
            if self.source == Source::Similar {
                self.set_source(Source::All, cx);
            }
        }
    }

    pub(crate) fn index_similar_import(&mut self, ids: &[PhotoId], cx: &mut Context<Self>) {
        if self.similarity_enabled()
            && self.catalog_setting(&SIMILAR_INDEX) == "on-import"
            && !crate::storage::background_paused()
            && Model::MobileNet.installed(&Store::Models.app_dir())
        {
            self.similarity.import.extend(ids.iter().copied());
            self.start_similarity(cx);
        }
    }

    pub(crate) fn find_similar(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        if !self.catalog.contains(id) || self.catalog.photo(id).exif.video.is_some() {
            return;
        }
        if self.catalog_setting(&SIMILAR_INDEX) == "never" {
            self.show_settings_notice(
                "Find Similar is off. Change the similarity indexing setting to use it.",
                SIMILAR_INDEX.definition,
                cx,
            );
            return;
        }
        if !self.similarity_enabled() {
            self.show_notice("Open a writable catalog to use Find Similar.", cx);
            return;
        }
        let id = self.catalog.photo(id).master_id();
        self.similarity.request = Some(id);
        self.start_similarity(cx);
    }

    fn request_similarity_model(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        if self.network.work_offline() {
            self.show_settings_notice(
                "Work offline is on. Turn it off to download the similarity model.",
                WORK_OFFLINE.definition,
                cx,
            );
            return;
        }
        if !self.prefs.value(&MODEL_DOWNLOADS) {
            self.show_settings_notice(
                "Allow Model downloads in Privacy to set up Find Similar.",
                MODEL_DOWNLOADS.definition,
                cx,
            );
            return;
        }
        if self.similarity.asking {
            return;
        }
        self.similarity.asking = true;
        let generation = self.generation;
        let main = self.main_window;
        cx.defer(move |cx| {
            let _ = main.update(cx, |app, window, cx| {
                if app.generation == generation && app.similarity_enabled() {
                    app.confirm_similarity_model(id, window, cx);
                }
            });
        });
    }

    fn confirm_similarity_model(
        &mut self,
        id: PhotoId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let model = Model::MobileNet;
        let detail = format!(
            "Download {} ({:.1} MB, {}) from {}? Photo analysis stays on this device.",
            model.label(),
            model.bytes() as f64 / 1_000_000.0,
            model.license(),
            crate::imaging::models::HOST
        );
        let generation = self.generation;
        let prompt = window.prompt(
            PromptLevel::Info,
            "Download the similarity model?",
            Some(&detail),
            &[PromptButton::ok("Download"), PromptButton::cancel("Cancel")],
            cx,
        );
        cx.spawn(async move |app, cx| {
            let answer = prompt.await.ok();
            let _ = app.update(cx, |app, cx| {
                if app.generation != generation {
                    return;
                }
                app.similarity.asking = false;
                if answer == Some(0) && app.similarity_enabled() && app.catalog.contains(id) {
                    app.similarity.request = Some(id);
                    app.download_similarity(cx);
                }
            });
        })
        .detach();
    }

    fn download_similarity(&mut self, cx: &mut Context<Self>) {
        if self.similarity.work.is_some() {
            return;
        }
        let progress = Arc::new(Progress::default());
        self.similarity.work = Some(progress.clone());
        let meter = self.start_activity(
            "Download the similarity model",
            Meter::Files(progress.clone()),
            cx,
        );
        let generation = self.generation;
        let network = self.network.clone();
        let cancel = progress.clone();
        let task = cx
            .background_executor()
            .spawn(async move { Model::MobileNet.download(&network, &cancel.cancel) });
        cx.spawn(async move |app, cx| {
            let result = task.await;
            let _ = app.update(cx, |app, cx| {
                let status = match &result {
                    Ok(()) => "Similarity model installed.".into(),
                    Err(_) if progress.cancelled() => "Model download cancelled.".into(),
                    Err(error) => error.clone(),
                };
                app.finish_activity(meter, status.clone(), Vec::new(), None, cx);
                if !app.similarity_owns(generation, &progress) {
                    return;
                }
                app.similarity.work = None;
                if result.is_ok() && !progress.cancelled() {
                    app.start_similarity(cx);
                } else {
                    app.similarity.request = None;
                    app.show_notice(status, cx);
                }
            });
        })
        .detach();
    }

    fn similarity_owns(&self, generation: u64, progress: &Arc<Progress>) -> bool {
        self.generation == generation
            && self
                .similarity
                .work
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, progress))
    }

    fn start_similarity(&mut self, cx: &mut Context<Self>) {
        if self.similarity.work.is_some() || !self.similarity_enabled() {
            return;
        }
        let Some(store) = self.db.clone() else { return };
        let anchor = self.similarity.request.take();
        let import = std::mem::take(&mut self.similarity.import);
        if anchor.is_none() && import.is_empty() {
            return;
        }
        let folder = Store::Models.app_dir();
        let model_ready = Model::MobileNet.installed(&folder);
        let candidates = if model_ready {
            self.catalog
                .photos()
                .iter()
                .filter(|photo| {
                    !photo.is_virtual_copy()
                        && photo.exif.video.is_none()
                        && (anchor.is_some() || import.contains(&photo.id))
                })
                .map(|photo| (photo.id, photo.origin.clone()))
                .collect()
        } else {
            Vec::new()
        };
        let progress = Arc::new(Progress::default());
        self.similarity.work = Some(progress.clone());
        let meter = self.start_activity(
            if anchor.is_some() {
                "Find Similar"
            } else {
                "Index similar photos"
            },
            Meter::Files(progress.clone()),
            cx,
        );
        let generation = self.generation;
        let job = Job {
            store,
            path: self.catalog_path.clone(),
            proxies: Proxies::current(),
            candidates,
            anchor,
            progress: progress.clone(),
        };
        let priority = if anchor.is_some() {
            gpui_pre::Priority::High
        } else {
            gpui_pre::Priority::Low
        };
        let task = cx
            .background_executor()
            .spawn_with_priority(priority, async move { job.run(folder) });
        cx.spawn(async move |app, cx| {
            let result = task.await;
            let _ = app.update(cx, |app, cx| {
                let cancelled = progress.cancelled();
                let summary = match &result {
                    _ if cancelled => "Similarity work cancelled.".into(),
                    Ok(done) if done.skipped > 0 => format!(
                        "Indexed {} photos. Skipped {} unreadable photos.",
                        done.built, done.skipped
                    ),
                    Ok(done) if done.built > 0 => format!("Indexed {} photos.", done.built),
                    Ok(_) => "Searched indexed photos.".into(),
                    Err(error) => error.to_owned(),
                };
                app.finish_activity(meter, summary, Vec::new(), None, cx);
                if !app.similarity_owns(generation, &progress) {
                    return;
                }
                app.similarity.work = None;
                if !cancelled && app.similarity.request.is_none() {
                    match (anchor, result) {
                        (
                            Some(id),
                            Ok(Done {
                                search: Some(matches),
                                ..
                            }),
                        ) => app.show_similarity(id, matches, cx),
                        (Some(id), Ok(_))
                            if !Model::MobileNet.installed(&Store::Models.app_dir()) =>
                        {
                            app.request_similarity_model(id, cx);
                        }
                        (Some(_), Ok(_)) => app.show_notice(
                            "Couldn’t read the selected photo to find similar photos.",
                            cx,
                        ),
                        (_, Err(error)) => app.show_notice(error, cx),
                        _ => {}
                    }
                }
                app.start_similarity(cx);
                cx.notify();
            });
        })
        .detach();
        if anchor.is_some() {
            self.show_notice_with_action(
                "Looking for similar photos…",
                "View Activity",
                Laika::open_activity,
                cx,
            );
        }
    }

    fn show_similarity(
        &mut self,
        anchor: PhotoId,
        matches: SimilarMatches,
        cx: &mut Context<Self>,
    ) {
        if !self.catalog.contains(anchor) {
            return;
        }
        self.similarity.result = Some(SearchResult {
            anchor,
            title: self.catalog.photo(anchor).name.clone(),
            duplicates: matches.duplicates,
        });
        self.catalog.similar = matches.ranked;
        self.catalog.similar_revision += 1;
        let filter = self.filter.switched_off();
        self.set_source(Source::Similar, cx);
        self.set_filter(filter, cx);
        if self.module != crate::app::Module::Library || self.library_view != LibraryView::Grid {
            self.set_library_view(LibraryView::Grid, cx);
        }
        if let Some(id) = self.visible_order().first().copied()
            && id != self.selected
        {
            self.select(id, cx);
        }
    }

    pub(crate) fn has_similarity_result(&self) -> bool {
        self.similarity.result.is_some()
    }

    fn duplicate_stack_for(&self, result: &SearchResult) -> Vec<PhotoId> {
        let directory = |id| {
            self.catalog
                .contains(id)
                .then(|| self.catalog.photo(id))
                .and_then(|photo| photo.origin.path())
                .and_then(|file| file.parent())
        };
        let Some(anchor_folder) = directory(result.anchor) else {
            return Vec::new();
        };
        if self.catalog.stacks.containing(result.anchor).is_some() {
            return Vec::new();
        }
        result
            .duplicates
            .iter()
            .map(|&(id, _)| id)
            .filter(|&id| {
                (id == result.anchor || directory(id).is_some_and(|other| other != anchor_folder))
                    && self.catalog.stacks.containing(id).is_none()
            })
            .collect()
    }

    pub(crate) fn similarity_toolbar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let result = self
            .similarity
            .result
            .as_ref()
            .filter(|_| self.source == Source::Similar)?;
        let stack = self.duplicate_stack_for(result);
        let cover = stack
            .first()
            .filter(|_| stack.len() > 1)
            .map(|&id| self.catalog.photo(id).name.clone());
        Some(
            div()
                .debug_selector(|| "similar-results".into())
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .p(px(8.0))
                .border_b_1()
                .border_color(ui::palette(cx).border)
                .child(format!("Similar to {}", result.title))
                .child(
                    div()
                        .debug_selector(|| "save-similar-collection".into())
                        .child(
                            Button::new("Save as Collection…")
                                .id(ui::id("save-similar-collection"))
                                .size(Size::Small)
                                .variant(Variant::Outline)
                                .disabled(self.catalog.similar.is_empty())
                                .on_click(cx.listener(|app, _, _, cx| {
                                    let Some(result) = &app.similarity.result else {
                                        return;
                                    };
                                    app.new_collection_from_photos(
                                        format!("Similar to {}", result.title),
                                        app.catalog.similar.clone(),
                                        cx,
                                    );
                                })),
                        ),
                )
                .when_some(cover, |toolbar, name| {
                    toolbar.child(format!("Suggested cover: {name}")).child(
                        div()
                            .debug_selector(|| "stack-similar-photos".into())
                            .child(
                                Button::new(format!("Stack {} Near Duplicates", stack.len()))
                                    .id(ui::id("stack-similar-photos"))
                                    .size(Size::Small)
                                    .variant(Variant::Outline)
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        if let Some(result) = &app.similarity.result {
                                            let ids = app.duplicate_stack_for(result);
                                            app.stack_similarity_matches(ids, cx);
                                        }
                                    })),
                            ),
                    )
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::Catalog,
        db::Db,
        imaging::detect::{IMAGE_DIMENSIONS, ImageDescriptor},
    };
    use gpui_pre::{Modifiers, TestAppContext, VisualTestContext};

    fn feature(detail: f32) -> ImageDescriptor {
        ImageDescriptor {
            vector: [16; IMAGE_DIMENSIONS],
            norm: 16.0 * (IMAGE_DIMENSIONS as f32).sqrt(),
            horizontal: 546,
            vertical: 929,
            colour: [90; 48],
            aspect: 1.5,
            detail,
        }
    }

    #[gpui_pre::test]
    fn similarity_source_saves_a_collection_and_stacks_sharper_cross_folder_photos(
        cx: &mut TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("Similar.laika");
        let photos = Catalog::sample().photos()[..3].to_vec();
        let mut catalog = Catalog::new("Similarity fixture", photos, Vec::new(), 1);
        for id in [0, 1, 2] {
            let folder = if id == 0 { "Day One" } else { "Day Two" };
            let file = temp.path().join(folder).join(format!("{id}.jpg"));
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            image::RgbImage::from_pixel(60, 40, image::Rgb([90, 90, 90]))
                .save(&file)
                .unwrap();
            catalog.photo_mut(id).origin = Origin::File { path: file };
        }
        let mut db = Db::open(&path).unwrap();
        db.save_all(&catalog).unwrap();
        db.store_similar_photos(&[(0, feature(4.0)), (1, feature(12.0)), (2, feature(8.0))])
            .unwrap();
        drop(db);
        let db = Db::open(&path).unwrap();
        assert_eq!(db.indexed_similar_photos().unwrap().len(), 3);
        assert!(db.similarity_bytes().unwrap() > 3 * IMAGE_DIMENSIONS as u64);
        cx.update(crate::init);
        let (app, visual) = cx.add_window_view(|window, cx| {
            let mut app = Laika::with_test_catalog(catalog, path, window, cx);
            app.db = Some(Arc::new(std::sync::Mutex::new(db)));
            app.set_library_view(LibraryView::Grid, cx);
            app
        });
        fn settle(cx: &mut VisualTestContext) {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        }
        settle(visual);
        app.update(visual, |app, cx| {
            app.photo_menu_chosen(0, "find-similar", cx)
        });
        settle(visual);
        assert!(visual.debug_bounds("similar-results").is_some());
        app.read_with(visual, |app, _| {
            assert_eq!(app.visible_order().as_ref(), &[1, 2])
        });

        let save = visual.debug_bounds("save-similar-collection").unwrap();
        visual.simulate_click(save.center(), Modifiers::default());
        settle(visual);
        app.update(visual, |app, cx| {
            assert!(app.history_dialog.is_some());
            app.close_history_dialog(cx);
            app.finish_collection_name("Similar results", cx);
            let collection = app
                .catalog
                .collections
                .iter()
                .find(|item| item.name == "Similar results")
                .unwrap();
            assert_eq!(collection.members.len(), 2);
            assert!(collection.members.contains(&1) && collection.members.contains(&2));
        });
        settle(visual);
        let stack = visual.debug_bounds("stack-similar-photos").unwrap();
        visual.simulate_click(stack.center(), Modifiers::default());
        settle(visual);
        app.update(visual, |app, cx| {
            assert_eq!(app.catalog.stacks.containing(0).unwrap().members, [1, 2, 0]);
            app.undo(cx);
            assert!(app.catalog.stacks.containing(0).is_none());
            assert!(
                app.change_catalog_preferences(cx, |prefs| prefs
                    .set(&SIMILAR_INDEX, "never".into()))
            );
            assert_eq!(app.source, Source::All);
        });
    }

    #[test]
    #[ignore = "needs the pinned MobileNetV2 file in LAIKA_TEST_SIMILAR_MODELS"]
    fn similarity_model_ranks_real_photos_and_prefers_the_sharper_copy() {
        use crate::imaging::{SourceImage, decode::decode_file};

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/welcome-samples");
        let folder = PathBuf::from(std::env::var_os("LAIKA_TEST_SIMILAR_MODELS").unwrap());
        let net = ImageEncoder::load(&folder).unwrap();
        let original = decode_file(&root.join("Canal-light.jpg"), Some(512)).unwrap();
        let unrelated = decode_file(&root.join("Winter-rooftops.jpg"), Some(512)).unwrap();
        let rgb = image::RgbImage::from_raw(original.width, original.height, original.rgb.clone())
            .unwrap();
        let softened = image::imageops::blur(&rgb, 1.35);
        let anchored = net.encode(original).unwrap();
        let soft = net
            .encode(SourceImage::from_dynamic(
                &image::DynamicImage::ImageRgb8(softened),
                512,
            ))
            .unwrap();
        let other = net.encode(unrelated).unwrap();
        assert!(anchored.detail > soft.detail);
        let mut db = Db::open(std::path::Path::new(":memory:")).unwrap();
        db.save_all(&Catalog::sample()).unwrap();
        db.store_similar_photos(&[(0, soft), (1, other), (2, anchored)])
            .unwrap();
        let result = db
            .similar_photos(0, &std::sync::atomic::AtomicBool::new(false))
            .unwrap()
            .unwrap();
        assert_eq!(result.ranked.first(), Some(&2));
        assert_eq!(
            result
                .duplicates
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>(),
            [2, 0]
        );
        let mut copy = Catalog::sample().photo(2).clone();
        copy.copy_of = Some(0);
        db.insert_photos(&[copy]).unwrap();
        assert!(!db.indexed_similar_photos().unwrap().contains(&2));
    }
}
