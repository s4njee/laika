//! Opt-in, on-device face review for a single open catalog.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gpui_pre::{
    AnyElement, Context, Entity, IntoElement, PromptButton, PromptLevel, RenderImage, Window, div,
    img, prelude::*, px,
};
use mkit::{
    button::{Button, Size, Variant},
    text_field::TextField,
};

use crate::{
    app::{Laika, LibraryView},
    catalog::{PhotoId, Source},
    filter::{Column, ColumnKind, LibraryFilter},
    imaging::{
        decode::decode_file,
        detect::{DIMENSIONS, PeopleDetector},
        models::Model,
    },
    save::{Store as CatalogStore, lock},
    settings::{
        MODEL_DOWNLOADS, PEOPLE_ENABLED, PEOPLE_SCAN_IMPORT, PEOPLE_WRITE_XMP, WORK_OFFLINE,
    },
    storage::Store,
    ui,
};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct FaceId {
    pub photo: PhotoId,
    pub ordinal: u32,
}

pub(crate) struct Face {
    pub id: FaceId,
    pub bounds: [f32; 4],
    pub embedding: [f32; DIMENSIONS],
    pub thumbnail: Vec<u8>,
    pub name: Option<String>,
}

impl Face {
    pub(crate) fn encode_embedding(&self) -> Vec<u8> {
        self.embedding
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect()
    }

    pub(crate) fn decode_embedding(bytes: &[u8]) -> Option<[f32; DIMENSIONS]> {
        if bytes.len() != DIMENSIONS * 4 {
            return None;
        }
        let values =
            std::array::from_fn(|i| f32::from_le_bytes(bytes[i * 4..][..4].try_into().unwrap()));
        values.iter().all(|v| v.is_finite()).then_some(values)
    }
}

#[derive(Default)]
pub(crate) struct State {
    loaded: bool,
    faces: Vec<Face>,
    suggestions: BTreeMap<FaceId, String>,
    pending: BTreeSet<PhotoId>,
    job: Option<Arc<AtomicBool>>,
    status: Option<String>,
    page: usize,
    group: Group,
    naming: Option<(FaceId, Entity<TextField>)>,
    previews: BTreeMap<FaceId, Arc<RenderImage>>,
}

#[derive(Clone, Default, PartialEq, Eq)]
enum Group {
    #[default]
    Unnamed,
    Suggested,
    Person(String),
    Similar(FaceId),
}

impl State {
    fn set_faces(&mut self, faces: Vec<Face>) {
        self.faces = faces;
        let mut anchors = BTreeMap::<&str, Vec<&Face>>::new();
        for face in &self.faces {
            if let Some(name) = face.name.as_deref() {
                let list = anchors.entry(name).or_default();
                if list.len() < 24 && list.iter().all(|anchor| anchor.id.photo != face.id.photo) {
                    list.push(face);
                }
            }
        }
        self.suggestions = self
            .faces
            .iter()
            .filter(|face| face.name.is_none())
            .filter_map(|face| suggest(face, &anchors).map(|name| (face.id, name.to_owned())))
            .collect();
        self.loaded = true;
    }

    fn cancel(&mut self) {
        if let Some(job) = self.job.take() {
            job.store(true, Ordering::Relaxed);
        }
        self.pending.clear();
    }
}

fn similarity(a: &Face, b: &Face) -> f32 {
    a.embedding
        .iter()
        .zip(b.embedding)
        .map(|(a, b)| a * b)
        .sum()
}

fn suggest<'a>(face: &Face, anchors: &BTreeMap<&'a str, Vec<&Face>>) -> Option<&'a str> {
    let (mut best, mut second) = ((0.0, ""), 0.0f32);
    for (&name, examples) in anchors {
        if examples
            .iter()
            .any(|example| example.id.photo == face.id.photo)
        {
            continue;
        }
        let score = examples
            .iter()
            .map(|example| similarity(face, example))
            .fold(0.0, f32::max);
        if score > best.0 {
            second = best.0;
            best = (score, name);
        } else {
            second = second.max(score);
        }
    }
    (best.0 >= 0.43 && best.0 - second >= 0.06).then_some(best.1)
}

fn scan(
    store: CatalogStore,
    folder: PathBuf,
    photos: Vec<(PhotoId, PathBuf)>,
    cancel: &AtomicBool,
) -> Result<(Vec<Face>, usize, usize), String> {
    let scanned = lock(&store).people_scanned()?;
    let mut photos = photos
        .into_iter()
        .filter(|(id, _)| !scanned.contains(id))
        .peekable();
    if photos.peek().is_none() || cancel.load(Ordering::Relaxed) {
        return Ok((lock(&store).read_people()?, 0, 0));
    }
    let detector = PeopleDetector::load(&folder)?;
    let (mut done, mut failed) = (0, 0);
    let mut batch = Vec::new();
    for (id, path) in photos {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        match decode_file(&path, Some(1200)).and_then(|source| detector.faces(source)) {
            Ok(found) => {
                let faces = found
                    .into_iter()
                    .enumerate()
                    .map(|(ordinal, face)| Face {
                        id: FaceId {
                            photo: id,
                            ordinal: ordinal as u32,
                        },
                        bounds: face.bounds,
                        embedding: face.embedding,
                        thumbnail: face.thumbnail,
                        name: None,
                    })
                    .collect();
                batch.push((id, faces));
                done += 1;
            }
            Err(error) => {
                log::debug!("People scan skipped photo {id}: {error}");
                failed += 1;
            }
        }
        if batch.len() == 12 {
            let mut db = lock(&store);
            if !cancel.load(Ordering::Relaxed) {
                db.store_people_scans(&batch)?;
            }
            batch.clear();
        }
    }
    let mut db = lock(&store);
    if !batch.is_empty() && !cancel.load(Ordering::Relaxed) {
        db.store_people_scans(&batch)?;
    }
    Ok((db.read_people()?, done, failed))
}

impl Laika {
    pub(crate) fn people_enabled(&self) -> bool {
        self.db.is_some()
            && !self.safe_mode
            && self.catalog.settings.override_value(&PEOPLE_ENABLED) == Some(true)
    }

    pub(crate) fn reset_people_view(&mut self, cx: &mut Context<Self>) {
        self.people.cancel();
        for (_, image) in std::mem::take(&mut self.people.previews) {
            cx.drop_image(image, None);
        }
        self.people = State::default();
    }

    pub(crate) fn stop_people_scan(&mut self) {
        self.people.cancel();
        self.people.loaded = false;
    }

    pub(crate) fn people_settings_changed(&mut self, cx: &mut Context<Self>) {
        if !self.people_enabled() {
            self.reset_people_view(cx);
            let named: Vec<_> = self
                .catalog
                .photos()
                .iter()
                .filter(|photo| !photo.people.is_empty())
                .map(|photo| photo.id)
                .collect();
            for id in named {
                self.catalog.photo_mut(id).people.clear();
            }
            let mut filter = self.filter.clone();
            for column in &mut filter.columns {
                if column.kind == ColumnKind::Person {
                    column.selected.clear();
                }
            }
            if self.filter != filter {
                self.set_filter(filter, cx);
            }
        }
    }

    pub(crate) fn confirm_delete_people(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let generation = self.generation;
        let prompt = window.prompt(PromptLevel::Warning, "Delete People data?",
            Some("This deletes face thumbnails, matches and names from this catalog. Keywords you have already written are kept."),
            &[PromptButton::ok("Delete People Data"), PromptButton::cancel("Cancel")], cx);
        cx.spawn(async move |app, cx| {
            if prompt.await.ok() != Some(0) {
                return;
            }
            app.update(cx, |app, cx| {
                if app.generation != generation {
                    return;
                }
                app.reset_people_view(cx);
                let result = app.db.as_ref().map(|store| lock(store).clear_people());
                match result {
                    Some(Ok(())) => {
                        let named: Vec<_> = app
                            .catalog
                            .photos()
                            .iter()
                            .filter(|photo| !photo.people.is_empty())
                            .map(|photo| photo.id)
                            .collect();
                        for id in named {
                            app.catalog.photo_mut(id).people.clear();
                        }
                        app.show_notice("People data deleted.", cx);
                    }
                    Some(Err(error)) => app.show_notice(error, cx),
                    None => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn missing_people_models() -> Vec<Model> {
        let folder = Store::Models.app_dir();
        Model::PEOPLE
            .into_iter()
            .filter(|model| !model.installed(&folder))
            .collect()
    }

    fn scan_people_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.people_enabled() || self.people.job.is_some() {
            return;
        }
        let missing = Self::missing_people_models();
        if missing.is_empty() {
            self.people
                .pending
                .extend(self.catalog.photos().iter().map(|photo| photo.id));
            self.launch_people_scan(cx);
            return;
        }
        if self.network.work_offline() {
            self.show_settings_notice(
                "Work offline is on. Turn it off to download the People models.",
                WORK_OFFLINE.definition,
                cx,
            );
            return;
        }
        if !self.prefs.value(&MODEL_DOWNLOADS) {
            self.show_settings_notice(
                "Allow Model downloads in Privacy before downloading the People models.",
                MODEL_DOWNLOADS.definition,
                cx,
            );
            return;
        }
        let size = missing.iter().map(|model| model.bytes()).sum::<usize>() as f64 / 1_000_000.0;
        let models = missing
            .iter()
            .map(|model| format!("{} ({})", model.label(), model.license()))
            .collect::<Vec<_>>()
            .join(" and ");
        let detail = format!(
            "Download {models} from {} ({size:.1} MB)? Photos and faces are processed on this device.",
            crate::imaging::models::HOST
        );
        let generation = self.generation;
        let prompt = window.prompt(
            PromptLevel::Info,
            "Download People models?",
            Some(&detail),
            &[PromptButton::ok("Download"), PromptButton::cancel("Cancel")],
            cx,
        );
        cx.spawn(async move |app, cx| {
            if prompt.await.ok() == Some(0) {
                app.update(cx, |app, cx| {
                    if app.generation == generation
                        && app.people_enabled()
                        && app.people.job.is_none()
                    {
                        app.download_people_models(missing, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn download_people_models(&mut self, missing: Vec<Model>, cx: &mut Context<Self>) {
        let generation = self.generation;
        let active = Arc::new(AtomicBool::new(false));
        self.people.job = Some(active.clone());
        self.people.status = Some("Downloading People models…".into());
        let network = self.network.clone();
        let cancel = active.clone();
        let worker = cx.background_executor().spawn(async move {
            for model in missing {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                model.download(&network, &cancel)?;
            }
            Ok::<_, String>(())
        });
        cx.spawn(async move |app, cx| {
            let result = worker.await;
            app.update(cx, |app, cx| {
                if app.generation != generation
                    || app
                        .people
                        .job
                        .as_ref()
                        .is_none_or(|job| !Arc::ptr_eq(job, &active))
                {
                    return;
                }
                app.people.job = None;
                match result {
                    Ok(()) => {
                        app.people
                            .pending
                            .extend(app.catalog.photos().iter().map(|photo| photo.id));
                        app.launch_people_scan(cx);
                    }
                    Err(error) => app.people.status = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn people_after_import(&mut self, ids: &[PhotoId], cx: &mut Context<Self>) {
        if self.people_enabled()
            && self.catalog_setting(&PEOPLE_SCAN_IMPORT)
            && Self::missing_people_models().is_empty()
        {
            self.people.pending.extend(ids.iter().copied());
            self.launch_people_scan(cx);
        }
    }

    fn launch_people_scan(&mut self, cx: &mut Context<Self>) {
        if self.people.job.is_some() || !self.people_enabled() {
            return;
        }
        let Some(store) = self.db.clone() else { return };
        let photos: Vec<_> = std::mem::take(&mut self.people.pending)
            .into_iter()
            .filter_map(|id| {
                if !self.catalog.contains(id) {
                    return None;
                }
                let photo = self.catalog.photo(id);
                if photo.is_virtual_copy() || photo.exif.video.is_some() {
                    return None;
                }
                Some((id, photo.origin.path()?.to_owned()))
            })
            .collect();
        if photos.is_empty() {
            self.people.status = Some("There are no original photo files to scan.".into());
            cx.notify();
            return;
        }
        if let Err(error) = self.flush_blocking() {
            self.people.status = Some(error);
            cx.notify();
            return;
        }
        let generation = self.generation;
        let active = Arc::new(AtomicBool::new(false));
        self.people.job = Some(active.clone());
        self.people.status = Some("Scanning photos on this device…".into());
        let folder = Store::Models.app_dir();
        let cancel = active.clone();
        let worker = cx
            .background_executor()
            .spawn(async move { scan(store, folder, photos, &cancel) });
        cx.spawn(async move |app, cx| {
            let result = worker.await;
            app.update(cx, |app, cx| {
                if app.generation != generation
                    || app
                        .people
                        .job
                        .as_ref()
                        .is_none_or(|job| !Arc::ptr_eq(job, &active))
                {
                    return;
                }
                app.people.job = None;
                match result {
                    Ok((faces, done, failed)) => {
                        app.people.set_faces(faces);
                        app.people.status = Some(if failed == 0 {
                            format!(
                                "Scanned {done} new photos. {} faces in this catalog.",
                                app.people.faces.len()
                            )
                        } else {
                            format!("Scanned {done} new photos. Couldn’t scan {failed} files.")
                        });
                    }
                    Err(error) => app.people.status = Some(error),
                }
                if !app.people.pending.is_empty() {
                    app.launch_people_scan(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn select_people_group(&mut self, group: Group, cx: &mut Context<Self>) {
        self.people.group = group;
        self.people.page = 0;
        self.people.naming = None;
        cx.notify();
    }

    fn set_face_name(&mut self, id: FaceId, name: Option<&str>, cx: &mut Context<Self>) {
        if !self.people_enabled() || self.people.job.is_some() || !self.catalog.contains(id.photo) {
            return;
        }
        let name = name.map(str::trim);
        if name.is_some_and(|name| {
            name.is_empty()
                || name.chars().count() > 120
                || name.starts_with(['[', '{'])
                || name.contains('|')
                || name.chars().any(char::is_control)
        }) {
            self.people.status =
                Some("Enter a name of up to 120 characters without a vertical bar.".into());
            cx.notify();
            return;
        }
        let Some(store) = &self.db else { return };
        let result = {
            let db = lock(store);
            db.name_face(id, name).and_then(|updated| {
                if updated {
                    db.read_people()
                } else {
                    Err("This face is no longer in the catalog.".into())
                }
            })
        };
        match result {
            Ok(faces) => self.people.set_faces(faces),
            Err(error) => {
                self.people.status = Some(error);
                cx.notify();
                return;
            }
        }
        let confirmed: BTreeSet<_> = self
            .people
            .faces
            .iter()
            .filter(|face| face.id.photo == id.photo)
            .filter_map(|face| face.name.clone())
            .collect();
        let photos: Vec<_> = self
            .catalog
            .photos()
            .iter()
            .filter(|photo| photo.master_id() == id.photo)
            .map(|photo| photo.id)
            .collect();
        for photo in photos {
            self.catalog.photo_mut(photo).people = confirmed.iter().cloned().collect();
        }
        self.people.naming = None;
        self.people.status =
            name.map(|name| format!("Confirmed {name}. Review any new suggestions."));
        if let Some(name) = name.filter(|_| self.catalog_setting(&PEOPLE_WRITE_XMP)) {
            self.write_person_keywords(vec![id.photo], name, cx);
        }
        cx.notify();
    }

    fn write_person_keywords(&mut self, ids: Vec<PhotoId>, name: &str, cx: &mut Context<Self>) {
        let word = format!("People|{name}");
        self.remember_keywords(std::slice::from_ref(&word));
        self.mark_photos(&ids, "write person keyword", None, cx, |photo| {
            if !photo.keywords.contains(&word) {
                photo.keywords.push(word.clone());
            }
        });
        self.save_metadata(ids, crate::xmp_sync::Overwrite::CatalogChanges, cx);
    }

    fn show_person_photos(&mut self, name: String, cx: &mut Context<Self>) {
        let mut filter = LibraryFilter {
            metadata_on: true,
            ..LibraryFilter::default()
        };
        filter.columns[0] = Column {
            kind: ColumnKind::Person,
            selected: [name].into(),
        };
        self.set_source(Source::All, cx);
        self.set_library_view(LibraryView::Grid, cx);
        self.set_filter(filter, cx);
    }

    fn begin_name(&mut self, id: FaceId, window: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .people
            .faces
            .iter()
            .find(|face| face.id == id)
            .and_then(|face| face.name.as_deref())
            .unwrap_or("");
        let field = cx.new(|cx| {
            let mut input = TextField::new(cx)
                .with_label("Person name")
                .with_placeholder("Person name");
            input.set_value(name, cx);
            input
        });
        window.focus(&gpui_pre::Focusable::focus_handle(field.read(cx), cx), cx);
        self.people.naming = Some((id, field));
        cx.notify();
    }

    pub(crate) fn render_people(&mut self, cx: &mut Context<Self>) -> AnyElement {
        const PAGE: usize = 24;
        let button =
            |id: &'static str, label: &str| Button::new(label).id(ui::id(id)).size(Size::Small);
        let panel = div()
            .id("people-view")
            .debug_selector(|| "people-view".into())
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0));
        if !self.people_enabled() {
            return panel
                .child("People is off for this catalog.")
                .child(
                    button("people-settings", "Open People Settings").on_click(cx.listener(
                        |app, _, _, cx| {
                            app.open_catalog_setting_at(PEOPLE_ENABLED.definition, cx);
                        },
                    )),
                )
                .into_any_element();
        }
        if !self.people.loaded {
            if let Some(store) = &self.db {
                match lock(store).read_people() {
                    Ok(faces) => self.people.set_faces(faces),
                    Err(error) => self.people.status = Some(error),
                }
            }
            self.people.loaded = true;
        }
        let group = self.people.group.clone();
        let names: BTreeSet<_> = self
            .people
            .faces
            .iter()
            .filter_map(|face| face.name.clone())
            .collect();
        let anchor = match group {
            Group::Similar(id) => self.people.faces.iter().find(|face| face.id == id),
            _ => None,
        };
        let rows: Vec<_> = self
            .people
            .faces
            .iter()
            .filter(|face| {
                self.catalog.contains(face.id.photo)
                    && match &group {
                        Group::Unnamed => face.name.is_none(),
                        Group::Suggested => self.people.suggestions.contains_key(&face.id),
                        Group::Person(person) => face.name.as_ref() == Some(person),
                        Group::Similar(_) => anchor.is_some_and(|anchor| {
                            anchor.id == face.id
                                || (face.name.is_none()
                                    && anchor.id.photo != face.id.photo
                                    && similarity(face, anchor) >= 0.50)
                        }),
                    }
            })
            .collect();
        let pages = rows.len().div_ceil(PAGE).max(1);
        self.people.page = self.people.page.min(pages - 1);
        let page = self.people.page;
        let busy = self.people.job.is_some();
        let visible: BTreeSet<_> = rows
            .iter()
            .skip(page * PAGE)
            .take(PAGE)
            .map(|face| face.id)
            .collect();
        self.people.previews.retain(|id, image| {
            if visible.contains(id) {
                true
            } else {
                cx.drop_image(image.clone(), None);
                false
            }
        });
        let mut cards = Vec::new();
        for face in rows.iter().skip(page * PAGE).take(PAGE) {
            let id = face.id;
            let image = self.people.previews.get(&id).cloned().or_else(|| {
                let mut image =
                    image::load_from_memory_with_format(&face.thumbnail, image::ImageFormat::Jpeg)
                        .ok()?
                        .into_rgba8();
                for pixel in image.pixels_mut() {
                    pixel.0.swap(0, 2);
                }
                let image = Arc::new(RenderImage::new(vec![image::Frame::new(image)]));
                self.people.previews.insert(id, image.clone());
                Some(image)
            });
            let suggestion = self.people.suggestions.get(&id).cloned();
            let is_naming = self
                .people
                .naming
                .as_ref()
                .filter(|(selected, _)| *selected == id)
                .map(|(_, field)| field.clone());
            let card = div()
                .id(ui::id(&format!("people-face-{}-{}", id.photo, id.ordinal)))
                .w(px(184.0))
                .p(px(8.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .bg(ui::palette(cx).muted)
                .children(image.map(|image| img(image).w(px(80.0)).h(px(80.0))))
                .child(
                    div()
                        .truncate()
                        .child(self.catalog.photo(id.photo).name.clone()),
                )
                .children(face.name.clone())
                .when_some(suggestion, |card, name| {
                    let label = format!("Confirm {name}");
                    card.child(
                        button("people-confirm-name", &label)
                            .disabled(busy)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.set_face_name(id, Some(&name), cx);
                            })),
                    )
                })
                .when_some(is_naming.clone(), |card, field| {
                    card.child(field.clone()).child(
                        button("people-save-name", "Save Name")
                            .disabled(busy)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let name = field.read(cx).text().to_string();
                                app.set_face_name(id, Some(&name), cx);
                            })),
                    )
                })
                .when(is_naming.is_none(), |card| {
                    card.child(
                        button(
                            "people-name",
                            if face.name.is_some() {
                                "Change Name"
                            } else {
                                "Name Face"
                            },
                        )
                        .disabled(busy)
                        .on_click(
                            cx.listener(move |app, _, window, cx| app.begin_name(id, window, cx)),
                        ),
                    )
                })
                .when(face.name.is_none(), |card| {
                    card.child(
                        button("people-similar", "Similar Faces").on_click(cx.listener(
                            move |app, _, _, cx| app.select_people_group(Group::Similar(id), cx),
                        )),
                    )
                })
                .when(face.name.is_some(), |card| {
                    card.child(
                        button("people-remove-name", "Remove Name")
                            .disabled(busy)
                            .on_click(
                                cx.listener(move |app, _, _, cx| app.set_face_name(id, None, cx)),
                            ),
                    )
                });
            cards.push(card);
        }
        panel
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        button("people-scan", "Scan Photos")
                            .disabled(busy)
                            .on_click(
                                cx.listener(|app, _, window, cx| app.scan_people_now(window, cx)),
                            ),
                    )
                    .when(busy, |actions| {
                        actions.child(button("people-stop", "Stop").on_click(cx.listener(
                            |app, _, _, cx| {
                                app.stop_people_scan();
                                app.people.status = Some("Stopped People scan.".into());
                                cx.notify();
                            },
                        )))
                    })
                    .child(
                        button("people-unnamed", "Unnamed")
                            .variant(if group == Group::Unnamed {
                                Variant::Secondary
                            } else {
                                Variant::Ghost
                            })
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.select_people_group(Group::Unnamed, cx)
                            })),
                    )
                    .child(
                        button("people-suggestions", "Suggestions")
                            .variant(if group == Group::Suggested {
                                Variant::Secondary
                            } else {
                                Variant::Ghost
                            })
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.select_people_group(Group::Suggested, cx)
                            })),
                    )
                    .children(names.into_iter().map(|name| {
                        Button::new(name.clone())
                            .id(ui::id(&format!("people-person-{name}")))
                            .size(Size::Small)
                            .variant(if group == Group::Person(name.clone()) {
                                Variant::Secondary
                            } else {
                                Variant::Ghost
                            })
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.select_people_group(Group::Person(name.clone()), cx)
                            }))
                    })),
            )
            .children(self.people.status.clone())
            .when_some(
                match group {
                    Group::Person(name) => Some(name),
                    _ => None,
                },
                |panel, name| {
                    let filter = name.clone();
                    panel.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(
                                button("people-find-photos", "Show Photos in Grid").on_click(
                                    cx.listener(move |app, _, _, cx| {
                                        app.show_person_photos(filter.clone(), cx);
                                    }),
                                ),
                            )
                            .child(
                                button("people-write-keywords", "Write Name to XMP").on_click(
                                    cx.listener(move |app, _, _, cx| {
                                        let ids = app
                                            .catalog
                                            .photos()
                                            .iter()
                                            .filter(|photo| {
                                                !photo.is_virtual_copy()
                                                    && photo.people.contains(&name)
                                            })
                                            .map(|photo| photo.id)
                                            .collect();
                                        app.write_person_keywords(ids, &name, cx);
                                    }),
                                ),
                            ),
                    )
                },
            )
            .when(cards.is_empty(), |panel| {
                panel.child("No faces to review here.")
            })
            .child(div().flex().flex_wrap().gap(px(8.0)).children(cards))
            .when(pages > 1, |panel| {
                panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            button("people-prev", "Previous")
                                .disabled(page == 0)
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.people.page = app.people.page.saturating_sub(1);
                                    cx.notify();
                                })),
                        )
                        .child(format!("{} of {pages}", page + 1))
                        .child(
                            button("people-next", "Next")
                                .disabled(page + 1 == pages)
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.people.page += 1;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::Catalog,
        db::{CatalogMeta, Db, WriteBatch},
        settings::CatalogSettings,
    };

    fn sample(id: PhotoId) -> Face {
        Face {
            id: FaceId {
                photo: id,
                ordinal: 0,
            },
            bounds: [0.1, 0.2, 0.6, 0.7],
            embedding: std::array::from_fn(|i| if i == 0 { 1.0 } else { 0.0 }),
            thumbnail: Vec::new(),
            name: None,
        }
    }

    #[test]
    fn people_index_is_opt_in_persists_and_is_deleted_when_disabled() {
        let mut db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let mut catalog = Catalog::sample();
        let id = catalog.photos()[0].id;
        db.write(&WriteBatch {
            photos: catalog.photos().to_vec(),
            meta: Some(CatalogMeta::of(&catalog)),
            ..Default::default()
        })
        .unwrap();
        assert!(db.store_people_scans(&[(id, vec![sample(id)])]).is_err());
        catalog.settings = CatalogSettings::from_meta(Some(r#"{"people.enabled":true}"#.into()));
        db.write(&WriteBatch {
            meta: Some(CatalogMeta::of(&catalog)),
            ..Default::default()
        })
        .unwrap();
        db.store_people_scans(&[(id, vec![sample(id)])]).unwrap();
        assert!(db.name_face(sample(id).id, Some("Alex")).unwrap());
        assert_eq!(db.read_people().unwrap()[0].embedding, sample(id).embedding);
        assert_eq!(db.load().unwrap().unwrap().photo(id).people, ["Alex"]);
        let photo = db.load().unwrap().unwrap().photo(id).clone();
        let rule = crate::smart::Field::Person.default_rule(&catalog.label_names);
        let rule = crate::smart::Rule {
            value: "Alex".into(),
            ..rule
        };
        assert!(rule.matches(&photo, 0, &catalog.label_names));
        let mut filter = LibraryFilter {
            metadata_on: true,
            ..Default::default()
        };
        filter.columns[0] = Column {
            kind: ColumnKind::Person,
            selected: ["Alex".into()].into(),
        };
        assert!(filter.matcher(&catalog.label_names)(&photo));
        catalog.settings = CatalogSettings::from_meta(Some(r#"{"people.enabled":false}"#.into()));
        db.write(&WriteBatch {
            meta: Some(CatalogMeta::of(&catalog)),
            ..Default::default()
        })
        .unwrap();
        assert!(db.read_people().unwrap().is_empty());
        assert!(db.people_scanned().unwrap().is_empty());
        assert!(db.load().unwrap().unwrap().photo(id).people.is_empty());
    }

    #[gpui_pre::test]
    fn people_library_reviews_faces_and_filters_confirmed_names(cx: &mut gpui_pre::TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("people.laika");
        let original = folder.path().join("source.jpg");
        image::RgbImage::new(40, 40).save(&original).unwrap();
        let mut catalog = Catalog::sample();
        let id = catalog.photos()[0].id;
        catalog.photo_mut(id).origin = crate::catalog::Origin::File {
            path: original.clone(),
        };
        catalog.settings = CatalogSettings::from_meta(Some(r#"{"people.enabled":true}"#.into()));
        let mut db = Db::open(&path).unwrap();
        db.save_all(&catalog).unwrap();
        db.store_people_scans(&[(id, vec![sample(id)])]).unwrap();
        cx.update(crate::init);
        let (app, visual) = cx.add_window_view(|window, cx| {
            let mut app = Laika::with_test_catalog(catalog, path, window, cx);
            app.db = Some(Arc::new(std::sync::Mutex::new(db)));
            app.set_library_view(LibraryView::Grid, cx);
            app
        });
        let settle = |visual: &mut gpui_pre::VisualTestContext| {
            visual.run_until_parked();
            visual.update(|window, cx| window.draw(cx).clear(cx));
            visual.run_until_parked();
        };
        settle(visual);
        let view = visual
            .debug_bounds("library-people")
            .expect("People button");
        visual.simulate_click(view.center(), gpui_pre::Modifiers::default());
        settle(visual);
        assert!(visual.debug_bounds("people-view").is_some());
        app.update(visual, |app, cx| {
            app.set_face_name(sample(id).id, Some("Alex"), cx);
            assert_eq!(app.catalog.photo(id).people, ["Alex"]);
            assert!(
                app.catalog
                    .photo(id)
                    .keywords
                    .iter()
                    .all(|word| word != "People|Alex")
            );
            app.show_person_photos("Alex".into(), cx);
            assert_eq!(app.visible_order().as_ref(), &[id]);
            app.write_person_keywords(vec![id], "Alex", cx);
            assert!(
                app.catalog
                    .photo(id)
                    .keywords
                    .contains(&"People|Alex".into())
            );
        });
        settle(visual);
        let (metadata, _) = crate::metadata::read(&original, None).unwrap();
        assert!(metadata.keywords.contains(&"People|Alex".into()));
        app.update(visual, |app, cx| {
            assert!(app.change_catalog_preferences(cx, |prefs| prefs.set(&PEOPLE_ENABLED, false)));
            assert!(app.catalog.photo(id).people.is_empty());
            assert!(
                app.catalog
                    .photo(id)
                    .keywords
                    .contains(&"People|Alex".into())
            );
            assert!(
                lock(app.db.as_ref().unwrap())
                    .read_people()
                    .unwrap()
                    .is_empty()
            );
        });
    }

    #[test]
    #[ignore = "requires local YuNet and SFace files plus the People benchmark images"]
    fn people_suggests_held_out_photos_after_five_confirmations() {
        let models = PathBuf::from(std::env::var_os("LAIKA_TEST_PEOPLE_MODELS").unwrap());
        let data = PathBuf::from(std::env::var_os("LAIKA_TEST_PEOPLE_PHOTOS").unwrap());
        let detector = PeopleDetector::load(&models).unwrap();
        let mut faces = Vec::new();
        let mut held_out = BTreeMap::new();
        let mut totals = BTreeMap::new();
        let mut directories: Vec<_> = std::fs::read_dir(data)
            .unwrap()
            .map(|dir| dir.unwrap().path())
            .filter(|dir| dir.is_dir())
            .collect();
        directories.sort();
        assert!(directories.len() >= 3);
        for dir in directories {
            let name = dir.file_name().unwrap().to_str().unwrap().to_owned();
            let mut files: Vec<_> = std::fs::read_dir(dir)
                .unwrap()
                .map(|file| file.unwrap().path())
                .filter(|file| file.extension().is_some_and(|ext| ext == "jpg"))
                .collect();
            files.sort();
            assert!(
                files.len() >= 12,
                "{name} requires five training photos and at least seven holdouts"
            );
            for (i, file) in files.into_iter().enumerate() {
                let expected = i >= 5;
                if expected {
                    *totals.entry(name.clone()).or_insert(0usize) += 1;
                }
                let found = detector
                    .faces(decode_file(&file, Some(1200)).unwrap())
                    .unwrap();
                let Some(face) = found.into_iter().max_by(|a, b| {
                    let area =
                        |[left, top, right, bottom]: [f32; 4]| (right - left) * (bottom - top);
                    area(a.bounds).total_cmp(&area(b.bounds))
                }) else {
                    assert!(expected, "no enrollment face in {}", file.display());
                    continue;
                };
                let id = FaceId {
                    photo: faces.len(),
                    ordinal: 0,
                };
                if expected {
                    held_out.insert(id, name.clone());
                }
                faces.push(Face {
                    id,
                    bounds: face.bounds,
                    embedding: face.embedding,
                    thumbnail: face.thumbnail,
                    name: (!expected).then(|| name.clone()),
                });
            }
        }
        let mut index = State::default();
        index.set_faces(faces);
        for (name, total) in totals {
            let correct = held_out
                .iter()
                .filter(|(id, truth)| **truth == name && index.suggestions.get(id) == Some(*truth))
                .count();
            let wrong = held_out
                .iter()
                .filter(|(id, truth)| **truth != name && index.suggestions.get(id) == Some(&name))
                .count();
            println!("{name}: {correct}/{total} held-out suggestions, {wrong} false suggestions");
            assert!(
                correct * 2 > total,
                "fewer than half of {name}'s held-out photos were suggested"
            );
            assert!(wrong <= 1, "too many incorrect suggestions for {name}");
        }
    }
}
