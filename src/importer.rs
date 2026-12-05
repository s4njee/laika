//! Import: the import sheet (sources, a review grid of incoming photos, and options), file
//! import by reference, copy or move (see `ingest`), and Apple Photos libraries read in place.
//! Nothing in a Photos library is ever written.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_pre::{
    AnyElement, AppContext, ClickEvent, Context, Entity, FontWeight, IntoElement, ObjectFit,
    PathPromptOptions, Render, RenderImage, Subscription, Task, WeakEntity, Window, div, img,
    prelude::*, px, uniform_list,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::checkbox::{self, Checkbox};
use mkit::empty_state::EmptyState;
use mkit::progress::Progress as ProgressBar;
use mkit::segmented_control::{self, Item as Segment, SegmentedControl};
use mkit::select::{self, OptionItem, Select};
use mkit::sheet::{OpenChanged, Sheet};
use mkit::tag_input::TagInput;
use mkit::text_field::TextField;

use crate::app::{Module, Laika, format_unix, render_image, today};
use crate::apple_photos::{self, ApplePhoto, LibraryContents, MediaKind, ReadError};
use crate::assets::Icon;
use crate::catalog::{Collection, HistoryEntry, Origin, Photo, PhotoId, Source};
use crate::db::Db;
use crate::host;
use crate::imaging::{Developed, Histogram, Settings, SourceImage};
use crate::ingest::{self, Candidate, Card, Known, Mode, Naming, Phase, Plan, Report};
use crate::ui::{self, MONO, icon, layout, palette, theme};
use serde_json::{Value, json};

pub(crate) const FULL_DISK_ACCESS_URL: &str =
    "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles";
/// Review-grid tile size and thumbnail resolution.
const TILE: f32 = 112.0;
const TILE_EDGE: u32 = 240;

/// Where the sheet is importing from.
#[derive(Clone, PartialEq)]
enum From {
    Paths(Vec<PathBuf>, String),
    ApplePhotos,
}

#[derive(Clone)]
enum Stage {
    Choose,
    Scanning,
    Review,
    Importing,
    Done { summary: String, problems: Vec<String> },
}

/// The import sheet's content.
pub struct ImportView {
    app: WeakEntity<Laika>,
    cards: Vec<Card>,
    apple_library: Option<PathBuf>,
    apple_status: Option<(String, bool)>,
    /// Go on following the Photos library once it is imported (see `photos_sync`).
    follow: Entity<Checkbox>,
    from: Option<From>,
    stage: Stage,
    candidates: Rc<Vec<Candidate>>,
    included: Vec<bool>,
    suspected: Vec<bool>,
    known: Arc<Known>,
    thumbs: HashMap<usize, Arc<RenderImage>>,
    thumbs_pending: HashSet<usize>,
    thumb_workers: usize,
    // Options.
    mode: Mode,
    mode_control: Entity<SegmentedControl>,
    destination: Option<PathBuf>,
    dated: Entity<Checkbox>,
    naming: Entity<Select>,
    custom_name: Entity<TextField>,
    preset: Entity<Select>,
    keywords: Entity<TagInput>,
    skip_duplicates: Entity<Checkbox>,
    /// Build smart previews of what was imported, once it is in the catalog.
    smart_previews: Entity<Checkbox>,
    // A running scan or import.
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<ingest::Progress>>,
    poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ImportView {
    fn new(
        app: WeakEntity<Laika>,
        known: Known,
        saved: Option<Value>,
        develop_presets: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) -> Self {
        // Start from the options last used with this catalog, as Lightroom does.
        let saved = saved.unwrap_or(Value::Null);
        let text = |key: &str| saved.get(key).and_then(Value::as_str).map(str::to_string);
        let flag = |key: &str, default: bool| saved.get(key).and_then(Value::as_bool).unwrap_or(default);
        let mode = match text("mode").as_deref() {
            Some("copy") => Mode::Copy,
            Some("move") => Mode::Move,
            _ => Mode::Add,
        };
        let mode_id = mode_id(mode);
        let naming_id = text("naming").unwrap_or_else(|| "original".into());
        let custom_text = text("custom_name").unwrap_or_default();
        let preset_id = text("preset")
            .filter(|id| develop_presets.iter().any(|(known, _)| known == id))
            .unwrap_or_else(|| "none".into());
        let (dated_on, skip_on) = (flag("dated_folders", true), flag("skip_duplicates", true));
        let mode_control = cx.new(|_| {
            SegmentedControl::controlled(
                "Import as",
                vec![
                    Segment::new("add", "Add").tooltip("Keep files where they are"),
                    Segment::new("copy", "Copy").tooltip("Copy into a folder; originals stay"),
                    Segment::new("move", "Move").tooltip("Copy into a folder, then remove the originals"),
                ],
                Some(mode_id.into()),
            )
        });
        let dated = cx.new(|_| Checkbox::new("Into dated folders", dated_on));
        let naming = cx.new(|_| {
            Select::controlled(
                "File names",
                vec![
                    OptionItem::new("original", "Original name"),
                    OptionItem::new("date", "Date + original name"),
                    OptionItem::new("custom", "Custom name + number"),
                ],
                Some(naming_id),
            )
        });
        let custom_name = cx.new(|cx| {
            let mut field = TextField::new(cx).with_placeholder("Custom name");
            field.set_value(custom_text, cx);
            field
        });
        let mut presets = vec![OptionItem::new("none", "None")];
        presets.extend(develop_presets.into_iter().map(|(id, name)| OptionItem::new(id, name)));
        let preset = cx.new(|_| Select::controlled("Develop preset", presets, Some(preset_id)));
        let keywords = cx.new(|_| TagInput::new("Keywords").placeholder("Add keywords"));
        let skip_duplicates = cx.new(|_| Checkbox::new("Don't import suspected duplicates", skip_on));
        let smart_previews = cx.new(|_| Checkbox::new("Build smart previews", flag("smart_previews", false)));
        let follow = cx.new(|_| Checkbox::new("Keep this catalog in sync with the library", true));
        let subscriptions = vec![
            cx.subscribe(&mode_control, |view, control, e: &segmented_control::ValueChanged, cx| {
                view.mode = match e.0.as_deref() {
                    Some("copy") => Mode::Copy,
                    Some("move") => Mode::Move,
                    _ => Mode::Add,
                };
                control.update(cx, |c, cx| c.set_value(e.0.clone(), cx));
                cx.notify();
            }),
            cx.subscribe(&naming, |_, select, e: &select::ValueChanged, cx| {
                select.update(cx, |s, cx| s.set_value(e.0.clone(), cx));
                cx.notify();
            }),
            cx.subscribe(&preset, |_, select, e: &select::ValueChanged, cx| {
                select.update(cx, |s, cx| s.set_value(e.0.clone(), cx));
            }),
            cx.subscribe(&skip_duplicates, |view, _, e: &checkbox::ChangeRequested, cx| {
                // Skipping duplicates unticks the suspected ones; including them ticks them back.
                for (i, suspected) in view.suspected.iter().enumerate() {
                    if *suspected {
                        view.included[i] = !e.0;
                    }
                }
                cx.notify();
            }),
        ];
        Self {
            app,
            cards: ingest::cards(),
            apple_library: apple_photos::default_library(),
            apple_status: None,
            follow,
            from: None,
            stage: Stage::Choose,
            candidates: Rc::new(Vec::new()),
            included: Vec::new(),
            suspected: Vec::new(),
            known: Arc::new(known),
            thumbs: HashMap::new(),
            thumbs_pending: HashSet::new(),
            thumb_workers: 0,
            mode,
            mode_control,
            destination: text("destination").map(PathBuf::from),
            dated,
            naming,
            custom_name,
            preset,
            keywords,
            skip_duplicates,
            smart_previews,
            cancel: Arc::new(AtomicBool::new(false)),
            progress: Arc::new(Mutex::new(ingest::Progress::default())),
            poll: None,
            _subscriptions: subscriptions,
        }
    }

    fn busy(&self) -> bool {
        matches!(self.stage, Stage::Scanning | Stage::Importing)
    }

    /// Look for photos under `paths` and show them for review.
    pub fn scan(&mut self, paths: Vec<PathBuf>, label: String, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.cancel = Arc::new(AtomicBool::new(false));
        self.from = Some(From::Paths(paths.clone(), label));
        self.stage = Stage::Scanning;
        self.thumbs.clear();
        self.thumbs_pending.clear();
        let cancel = self.cancel.clone();
        let job = cx.background_executor().spawn(async move { ingest::scan(&paths, &cancel) });
        cx.spawn(async move |view, cx| {
            let found = job.await;
            view.update(cx, |view, cx| {
                let skip = view.skip_duplicates.read(cx).is_checked();
                view.suspected = found.iter().map(|c| view.known.suspected(c)).collect();
                view.included = view.suspected.iter().map(|s| !(skip && *s)).collect();
                view.candidates = Rc::new(found);
                view.stage = Stage::Review;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |view, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let label = match paths.as_slice() {
                [one] => one.file_name().map_or_else(|| one.display().to_string(), |n| n.to_string_lossy().into_owned()),
                many => format!("{} items", many.len()),
            };
            view.update(cx, |view, cx| view.scan(paths, label, cx)).ok();
        })
        .detach();
    }

    fn choose_destination(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose destination".into()),
        });
        cx.spawn(async move |view, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            view.update(cx, |view, cx| {
                view.destination = paths.into_iter().next();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn selected_count(&self) -> usize {
        self.included.iter().filter(|i| **i).count()
    }

    fn plan(&self, cx: &Context<Self>) -> Result<Plan, String> {
        let naming = match self.naming.read(cx).value() {
            Some("date") => Naming::DateAndOriginal,
            Some("custom") => Naming::Custom(self.custom_name.read(cx).text().to_string()),
            _ => Naming::Original,
        };
        if self.mode != Mode::Add && self.destination.is_none() {
            return Err("Choose a destination folder to copy or move into.".into());
        }
        Ok(Plan {
            mode: self.mode,
            destination: self.destination.clone(),
            dated_folders: self.dated.read(cx).is_checked(),
            naming,
            skip_duplicates: self.skip_duplicates.read(cx).is_checked(),
        })
    }

    /// Import the ticked photos in the background, with progress and cancel.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if matches!(self.stage, Stage::Done { .. }) {
            self.close_sheet(cx);
            return;
        }
        if !matches!(self.stage, Stage::Review) || self.selected_count() == 0 {
            return;
        }
        let plan = match self.plan(cx) {
            Ok(plan) => plan,
            Err(_) => {
                self.app.update(cx, |app, cx| app.show_notice(message_for(&self.destination), cx)).ok();
                return;
            }
        };
        let chosen: Vec<Candidate> =
            self.candidates.iter().zip(&self.included).filter(|(_, i)| **i).map(|(c, _)| c.clone()).collect();
        let preset = self.preset.read(cx).value().filter(|id| *id != "none").map(str::to_string);
        let keywords: Vec<String> = self.keywords.read(cx).tags().iter().map(|t| t.value.clone()).collect();
        let smart_previews = self.smart_previews.read(cx).is_checked();
        let options = json!({
            "mode": mode_id(plan.mode),
            "destination": plan.destination.as_ref().map(|d| d.to_string_lossy()),
            "dated_folders": plan.dated_folders,
            "naming": self.naming.read(cx).value(),
            "custom_name": self.custom_name.read(cx).text(),
            "preset": preset,
            "skip_duplicates": plan.skip_duplicates,
            "smart_previews": smart_previews,
        });
        self.app.update(cx, |app, cx| app.save_import_options(&options, cx)).ok();
        self.cancel = Arc::new(AtomicBool::new(false));
        *self.progress.lock().unwrap_or_else(|e| e.into_inner()) =
            ingest::Progress { phase: Phase::Importing, done: 0, total: chosen.len() };
        self.stage = Stage::Importing;
        let (cancel, progress, known) = (self.cancel.clone(), self.progress.clone(), self.known.clone());
        let job_plan = plan.clone();
        let job = cx.background_executor().spawn(async move {
            let set = |p| *progress.lock().unwrap_or_else(|e| e.into_inner()) = p;
            let mut report = ingest::run(&chosen, &job_plan, &known, &cancel, &set);
            // Build previews now so the grid is ready the moment the import lands.
            let total = report.imported.len();
            for (i, file) in report.imported.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                set(ingest::Progress { phase: Phase::Previews, done: i, total });
                let _ = crate::thumbs::cache_preview(&Origin::File { path: file.path.clone() });
            }
            if cancel.load(Ordering::Relaxed) && !report.cancelled {
                ingest::rollback(&report.imported, job_plan.destination.as_deref());
                report.imported.clear();
                report.cancelled = true;
            }
            report
        });
        // Repaint the progress bar while the job runs.
        self.poll = Some(cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                if view.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
        cx.spawn(async move |view, cx| {
            let report = job.await;
            view.update(cx, |view, cx| view.finish(report, plan, preset, keywords, smart_previews, cx)).ok();
        })
        .detach();
        cx.notify();
    }

    /// Ask the app to close this sheet once the current update is over (closing reaches back
    /// into this view to release its thumbnails).
    fn close_sheet(&self, cx: &mut Context<Self>) {
        let app = self.app.clone();
        cx.defer(move |cx| {
            app.update(cx, |app, cx| app.close_import(cx)).ok();
        });
    }

    /// Escape: cancel a running import, otherwise close the sheet.
    pub fn escape(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            self.cancel(cx);
        } else {
            self.close_sheet(cx);
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        cx.notify();
    }

    fn finish(
        &mut self,
        report: Report,
        plan: Plan,
        preset: Option<String>,
        keywords: Vec<String>,
        smart_previews: bool,
        cx: &mut Context<Self>,
    ) {
        self.poll = None;
        let mut problems: Vec<String> = report
            .failed
            .iter()
            .map(|(path, why)| format!("{}: {why}", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()))
            .collect();
        if report.cancelled {
            self.stage = Stage::Done { summary: "Import cancelled. Nothing was imported or left behind.".into(), problems };
            cx.notify();
            return;
        }
        let committed = self
            .app
            .update(cx, |app, cx| app.commit_file_import(&report, preset, keywords, cx))
            .unwrap_or_else(|_| Err("The window closed".into()));
        let summary = match committed {
            Ok(count) => {
                if plan.mode == Mode::Move {
                    problems.extend(
                        ingest::finish_move(&report.imported)
                            .into_iter()
                            .map(|(path, why)| format!("Couldn't remove original {}: {why}", path.display())),
                    );
                }
                if smart_previews {
                    // In the background, from the files where the import left them: the photos
                    // are in the catalog and usable meanwhile.
                    let imported = report.imported.iter().map(|file| Origin::File { path: file.path.clone() }).collect();
                    self.app.update(cx, |app, cx| app.build_smart_previews_for(imported, cx)).ok();
                }
                let verb = match plan.mode {
                    Mode::Add => "Added",
                    Mode::Copy => "Copied and added",
                    Mode::Move => "Moved and added",
                };
                let mut summary = format!("{verb} {count} photo{}", plural(count));
                if !report.duplicates.is_empty() {
                    summary.push_str(&format!(" · {} duplicate{} skipped", report.duplicates.len(), plural(report.duplicates.len())));
                }
                if !report.failed.is_empty() {
                    summary.push_str(&format!(" · {} couldn't be read", report.failed.len()));
                }
                summary
            }
            Err(error) => {
                ingest::rollback(&report.imported, plan.destination.as_deref());
                format!("The catalog couldn't record the import, so nothing was imported: {error}")
            }
        };
        self.stage = Stage::Done { summary, problems };
        cx.notify();
    }

    /// Ask for the thumbnail of candidate `index`, decoding a small one in the background.
    fn thumb(&mut self, index: usize, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if let Some(image) = self.thumbs.get(&index) {
            return Some(image.clone());
        }
        if self.thumb_workers < 4 && self.thumbs_pending.insert(index) {
            self.thumb_workers += 1;
            let path = self.candidates[index].path.clone();
            let job = cx.background_executor().spawn(async move {
                crate::imaging::decode::decode_file(&path, Some(TILE_EDGE)).ok().map(|s| rgb_image(&s))
            });
            cx.spawn(async move |view, cx| {
                let image = job.await;
                view.update(cx, |view, cx| {
                    view.thumb_workers -= 1;
                    if let Some(image) = image {
                        view.thumbs.insert(index, image);
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        None
    }

    fn render_sources(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let busy = self.busy();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, card) in self.cards.clone().into_iter().enumerate() {
            let active = matches!(&self.from, Some(From::Paths(paths, _)) if paths == &vec![card.path.clone()]);
            rows.push(
                ui::list_row(format!("card-{i}"), active, cx)
                    .justify_start()
                    .child(icon(Icon::HardDrive, layout::ICON_SMALL, p.text_muted))
                    .child(div().truncate().child(card.name.clone()))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if !busy {
                            view.scan(vec![card.path.clone()], card.name.clone(), cx);
                        }
                    }))
                    .into_any_element(),
            );
        }
        if let Some(From::Paths(paths, label)) = &self.from
            && !self.cards.iter().any(|c| paths == &vec![c.path.clone()])
        {
            rows.push(
                ui::list_row("chosen-source", true, cx)
                    .justify_start()
                    .child(icon(Icon::Folder, layout::ICON_SMALL, p.text_muted))
                    .child(div().truncate().child(label.clone()))
                    .into_any_element(),
            );
        }
        rows.push(
            ui::list_row("choose-folder", false, cx)
                .justify_start()
                .child(icon(Icon::Plus, layout::ICON_SMALL, p.text_muted))
                .child("Folder or files…")
                .on_click(cx.listener(move |view, _, _, cx| {
                    if !busy {
                        view.choose_folder(cx);
                    }
                }))
                .into_any_element(),
        );
        let apple_active = self.from == Some(From::ApplePhotos);
        if host::PHOTOS_LIBRARY {
            rows.push(
                ui::list_row("apple-photos", apple_active, cx)
                    .justify_start()
                    .child(icon(Icon::Gallery, layout::ICON_SMALL, p.text_muted))
                    .child("Apple Photos library")
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if !busy {
                            view.from = Some(From::ApplePhotos);
                            cx.notify();
                        }
                    }))
                    .into_any_element(),
            );
        }
        div()
            .w(px(200.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(div().text_size(px(t.typography.caption)).text_color(p.text_muted).pb(px(t.spacing.xsmall)).child("From"))
            .when(self.cards.is_empty(), |e| {
                e.child(
                    div()
                        .px(px(t.spacing.small))
                        .pb(px(t.spacing.xsmall))
                        .text_size(px(t.typography.caption))
                        .text_color(p.text_muted)
                        .child("No camera cards found"),
                )
            })
            .children(rows)
            .child(
                div()
                    .mt(px(t.spacing.medium))
                    .px(px(t.spacing.small))
                    .text_size(px(t.typography.caption))
                    .text_color(p.text_muted)
                    .child("You can also drop folders or photos onto the window."),
            )
    }

    fn render_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let t = theme(cx);
        match &self.stage {
            Stage::Choose => {
                return div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        EmptyState::new("Choose where to import from")
                            .id(ui::id("import-choose"))
                            .icon(icon(Icon::Upload, 24.0, p.text_muted))
                            .description("Pick a camera card or a folder, or drop folders and photos onto the window."),
                    )
                    .into_any_element();
            }
            Stage::Scanning => {
                return div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(p.text_muted)
                    .child("Looking for photos…")
                    .into_any_element();
            }
            _ => {}
        }
        if self.candidates.is_empty() {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    EmptyState::new("No photos here")
                        .id(ui::id("import-none"))
                        .icon(icon(Icon::Search, 24.0, p.text_muted))
                        .description("This folder has no photo files Laika can read."),
                )
                .into_any_element();
        }
        let total = self.candidates.len();
        let selected = self.selected_count();
        let suspected = self.suspected.iter().filter(|s| **s).count();
        let width = f32::from(window.viewport_size().width) - 200.0 - 300.0 - 4.0 * t.spacing.xlarge;
        let columns = ((width / (TILE + t.spacing.small)).floor() as usize).max(1);
        let rows = total.div_ceil(columns);
        let locked = self.busy() || matches!(self.stage, Stage::Done { .. });
        let list = uniform_list(
            "import-grid",
            rows,
            cx.processor(move |view, range: std::ops::Range<usize>, _window, cx| {
                range
                    .map(|row| {
                        let tiles: Vec<AnyElement> = (row * columns..((row + 1) * columns).min(total))
                            .map(|i| view.tile(i, locked, cx).into_any_element())
                            .collect();
                        div().flex().gap(px(t.spacing.small)).pb(px(t.spacing.small)).children(tiles)
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full();
        let mut summary = format!("{total} photo{} · {selected} selected", plural(total));
        if suspected > 0 {
            summary.push_str(&format!(" · {suspected} suspected duplicate{}", plural(suspected)));
        }
        div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_color(p.text_muted).child(summary))
                    .child(
                        div()
                            .flex()
                            .gap(px(t.spacing.xsmall))
                            .child(
                                Button::new("Select all")
                                    .id(ui::id("import-all"))
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::Small)
                                    .disabled(locked)
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.included.iter_mut().for_each(|i| *i = true);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("Select none")
                                    .id(ui::id("import-none-button"))
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::Small)
                                    .disabled(locked)
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.included.iter_mut().for_each(|i| *i = false);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(div().flex_1().min_h(px(0.0)).child(list))
            .into_any_element()
    }

    fn tile(&mut self, index: usize, locked: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let image = self.thumb(index, cx);
        let included = self.included[index];
        let suspected = self.suspected[index];
        let name = self.candidates[index].name.clone();
        div()
            .id(("import-tile", index))
            .w(px(TILE))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(t.spacing.xsmall))
            .cursor_pointer()
            .when(!included, |e| e.opacity(0.45))
            .child(
                div()
                    .relative()
                    .w(px(TILE))
                    .h(px(TILE * 0.75))
                    .rounded(px(t.radii.small))
                    .overflow_hidden()
                    .bg(p.elevated)
                    .when_some(image, |e, image| e.child(img(image).size_full().object_fit(ObjectFit::Cover)))
                    .child(
                        div()
                            .absolute()
                            .top(px(5.0))
                            .left(px(5.0))
                            .size(px(18.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(t.radii.pill))
                            .border_1()
                            .border_color(p.text)
                            .when(included, |e| e.bg(p.text).child(icon(Icon::Check, 12.0, p.background)))
                            .when(!included, |e| e.bg(ui::rgba(0x0a0a0a, 0.5))),
                    )
                    .when(suspected, |e| {
                        e.child(
                            div()
                                .absolute()
                                .bottom(px(5.0))
                                .left(px(5.0))
                                .px(px(5.0))
                                .rounded(px(t.radii.small))
                                .bg(ui::rgba(0x0a0a0a, 0.8))
                                .text_size(px(t.typography.caption))
                                .child("Duplicate"),
                        )
                    }),
            )
            .child(
                div()
                    .font_family(MONO)
                    .text_size(px(t.typography.caption))
                    .text_color(p.text_muted)
                    .truncate()
                    .child(name),
            )
            .on_click(cx.listener(move |view, _: &ClickEvent, _, cx| {
                if !locked {
                    view.included[index] = !view.included[index];
                    cx.notify();
                }
            }))
    }

    fn render_options(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let copying = self.mode != Mode::Add;
        let custom = self.naming.read(cx).value() == Some("custom");
        let destination = self
            .destination
            .as_ref()
            .map_or_else(|| "No folder chosen".to_string(), |d| d.display().to_string());
        let field = |label: &'static str| {
            div().flex().flex_col().gap(px(t.spacing.xsmall)).child(
                div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(label),
            )
        };
        div()
            .w(px(300.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(t.spacing.large))
            .child(field("Import as").child(self.mode_control.clone()))
            .when(copying, |e| {
                e.child(
                    field("Destination")
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(t.spacing.small))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .font_family(MONO)
                                        .text_size(px(t.typography.caption))
                                        .truncate()
                                        .child(destination),
                                )
                                .child(
                                    Button::new("Choose…")
                                        .id(ui::id("import-destination"))
                                        .variant(ButtonVariant::Outline)
                                        .size(ButtonSize::Small)
                                        .on_click(cx.listener(|view, _, _, cx| view.choose_destination(cx))),
                                ),
                        )
                        .child(self.dated.clone()),
                )
                .child(field("File names").child(self.naming.clone()).when(custom, |e| e.child(self.custom_name.clone())))
            })
            .child(field("Develop preset").child(self.preset.clone()))
            .child(field("Keywords").child(self.keywords.clone()))
            .child(self.skip_duplicates.clone())
            .child(div().debug_selector(|| "import-smart-previews".into()).child(self.smart_previews.clone()))
    }

    fn render_apple(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let reading = matches!(self.stage, Stage::Importing);
        let label = self
            .apple_library
            .as_ref()
            .map_or_else(|| "No Photos library found".to_string(), |path| path.display().to_string());
        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            .max_w(px(520.0))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Apple Photos"))
            .child(div().text_color(p.text_muted).child(
                "Bring in every photo from a Photos library. Originals stay inside the library and are never \
                 changed or copied. Albums become collections and favourites become picks. Videos and hidden \
                 photos are skipped, and running it again adds only new photos.",
            ))
            .child(div().debug_selector(|| "import-follow-photos".into()).child(self.follow.clone()))
            .child(div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(
                "Kept in sync, the catalog follows the library from then on: photos added in Photos appear here, \
                 photos deleted there move to Missing photos, and the collections follow its albums. Titles, \
                 captions and keywords are copied once and are this catalog's own after that. Nothing is ever \
                 written to the library.",
            ))
            .child(div().font_family(MONO).text_size(px(t.typography.caption)).text_color(p.text_muted).truncate().child(label))
            .child(
                div()
                    .flex()
                    .gap(px(t.spacing.small))
                    .child(
                        Button::new(if reading { "Reading library…" } else { "Import library" })
                            .id(ui::id("import-apple"))
                            .size(ButtonSize::Small)
                            .disabled(self.apple_library.is_none() || reading)
                            .loading(reading)
                            .on_click(cx.listener(|view, _, _, cx| view.start_apple(cx))),
                    )
                    .child(
                        Button::new("Choose library…")
                            .id(ui::id("choose-library"))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .disabled(reading)
                            .on_click(cx.listener(|_, _, _, cx| {
                                let picked = cx.prompt_for_paths(PathPromptOptions {
                                    files: true,
                                    directories: true,
                                    multiple: false,
                                    prompt: Some("Choose".into()),
                                });
                                cx.spawn(async move |view, cx| {
                                    let Ok(Ok(Some(paths))) = picked.await else { return };
                                    view.update(cx, |view, cx| {
                                        view.apple_library = paths.into_iter().next();
                                        view.apple_status = None;
                                        cx.notify();
                                    })
                                    .ok();
                                })
                                .detach();
                            })),
                    ),
            )
            .when_some(self.apple_status.clone(), |e, (message, needs_access)| {
                e.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(t.spacing.small))
                        .p(px(t.spacing.medium))
                        .rounded(px(t.radii.medium))
                        .bg(p.muted)
                        .child(message)
                        .when(needs_access && host::PROGRAMS, |e| {
                            e.child(div().child(
                                Button::new("Open Full Disk Access settings")
                                    .id(ui::id("open-fda"))
                                    .variant(ButtonVariant::Outline)
                                    .size(ButtonSize::Small)
                                    .on_click(|_, _, cx| cx.open_url(FULL_DISK_ACCESS_URL)),
                            ))
                        }),
                )
            })
    }

    /// The Apple Photos pane, on a library of a test's own making.
    #[cfg(test)]
    pub(crate) fn from_photos_library(&mut self, library: PathBuf, cx: &mut Context<Self>) {
        self.from = Some(From::ApplePhotos);
        self.apple_library = Some(library);
        cx.notify();
    }

    pub(crate) fn start_apple(&mut self, cx: &mut Context<Self>) {
        let Some(library) = self.apple_library.clone() else { return };
        self.stage = Stage::Importing;
        self.apple_status = None;
        let follow = self.follow.read(cx).is_checked();
        self.app.update(cx, |app, cx| app.import_apple_library(library, follow, cx)).ok();
        cx.notify();
    }

    fn render_footer(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let progress = *self.progress.lock().unwrap_or_else(|e| e.into_inner());
        let cancelling = self.cancel.load(Ordering::Relaxed);
        let selected = self.selected_count();
        let (status, bar): (String, Option<f32>) = match &self.stage {
            Stage::Importing if self.from == Some(From::ApplePhotos) => ("Reading the Photos library…".into(), None),
            Stage::Importing => {
                let verb = match (progress.phase, self.mode) {
                    (_, _) if cancelling => "Cancelling",
                    (Phase::Previews, _) => "Building previews",
                    (_, Mode::Add) => "Checking",
                    (_, Mode::Copy) => "Copying",
                    (_, Mode::Move) => "Moving",
                };
                let fraction = if progress.total == 0 { 0.0 } else { progress.done as f32 / progress.total as f32 };
                (format!("{verb} {} of {}", (progress.done + 1).min(progress.total), progress.total), Some(fraction * 100.0))
            }
            Stage::Done { summary, .. } => (summary.clone(), None),
            Stage::Review if self.mode != Mode::Add && self.destination.is_none() => {
                ("Choose a destination folder to copy or move into.".into(), None)
            }
            _ => (String::new(), None),
        };
        let problems = match &self.stage {
            Stage::Done { problems, .. } => problems.clone(),
            _ => Vec::new(),
        };
        let importing = matches!(self.stage, Stage::Importing) && self.from != Some(From::ApplePhotos);
        let done = matches!(self.stage, Stage::Done { .. });
        let can_import = matches!(self.stage, Stage::Review)
            && selected > 0
            && !(self.mode != Mode::Add && self.destination.is_none());
        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .pt(px(t.spacing.medium))
            .border_t_1()
            .border_color(p.border)
            .children(problems.into_iter().take(4).map(move |line| {
                div().text_size(px(t.typography.caption)).text_color(p.text_muted).truncate().child(line)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.medium))
                    .child(div().flex_1().min_w(px(0.0)).truncate().child(status))
                    .when_some(bar, |e, value| e.child(div().w(px(220.0)).child(ProgressBar::new("Import progress", value))))
                    .when(importing, |e| {
                        e.child(
                            Button::new("Cancel")
                                .id(ui::id("import-cancel"))
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Small)
                                .disabled(cancelling)
                                .on_click(cx.listener(|view, _, _, cx| view.cancel(cx))),
                        )
                    })
                    .when(!importing && self.from != Some(From::ApplePhotos), |e| {
                        e.child(
                            Button::new(if done { "Done".to_string() } else { format!("Import {selected} photo{}", plural(selected)) })
                                .id(ui::id("import-start"))
                                .size(ButtonSize::Small)
                                .disabled(!(can_import || done))
                                .on_click(cx.listener(|view, _, _, cx| view.start(cx))),
                        )
                    }),
            )
    }
}

fn mode_id(mode: Mode) -> &'static str {
    match mode {
        Mode::Add => "add",
        Mode::Copy => "copy",
        Mode::Move => "move",
    }
}

fn message_for(destination: &Option<PathBuf>) -> String {
    match destination {
        None => "Choose a destination folder to copy or move into.".into(),
        Some(_) => "Check the import options.".into(),
    }
}

/// A decoded source as a GPUI image (BGRA).
fn rgb_image(source: &SourceImage) -> Arc<RenderImage> {
    let bgra = source.rgb.chunks_exact(3).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
    render_image(Developed { width: source.width, height: source.height, bgra, histogram: Histogram::default() })
}

impl Render for ImportView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let height = (f32::from(window.viewport_size().height) * 0.82).clamp(420.0, 900.0);
        let apple = self.from == Some(From::ApplePhotos);
        let body = if apple {
            self.render_apple(cx).into_any_element()
        } else {
            self.render_grid(window, cx)
        };
        div()
            .h(px(height))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .gap(px(t.spacing.xlarge))
                    .child(self.render_sources(cx))
                    .child(body)
                    .when(!apple, |e| e.child(self.render_options(cx))),
            )
            .child(self.render_footer(cx))
    }
}

/// What an Apple Photos import produced, built off the main thread.
pub(crate) struct AppleImport {
    pub(crate) photos: Vec<Photo>,
    pub(crate) collections: Vec<Collection>,
    skipped_videos: usize,
    skipped_hidden: usize,
    already_imported: usize,
    not_downloaded: usize,
    write_error: Option<String>,
}

impl Laika {
    /// Open the import sheet, optionally starting from files or folders (dropped on the window
    /// or opened with Laika).
    pub fn open_import_with(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        // Without files there is nothing to import from: the button, ⌘⇧I and a drop all end here.
        if !host::FILES {
            return;
        }
        // Lightroom presets among the files go to the Presets panel, not the import sheet.
        let given = paths.len();
        let paths = self.take_preset_files(paths, cx);
        if paths.is_empty() && given > 0 {
            return;
        }
        if self.import_dialog.is_none() {
            let app = cx.entity().downgrade();
            let known = self.known_files();
            let saved = self
                .db
                .as_ref()
                .and_then(|store| crate::save::lock(store).meta("import_options"))
                .and_then(|text| serde_json::from_str(&text).ok());
            let develop_presets = self.preset_options();
            let view = cx.new(|cx| ImportView::new(app, known, saved, develop_presets, cx));
            let content = view.clone();
            let focus = self.focus.clone();
            let sheet = cx.new(|_| Sheet::with_content("Import", move || content.clone()).return_focus_to(&focus));
            let subscription = cx.subscribe(&sheet, |this, _, e: &OpenChanged, cx| {
                if !e.0 {
                    // Closing mid-import cancels it; the run removes anything it copied.
                    if let Some((_, view, _)) = &this.import_dialog {
                        view.update(cx, |view, cx| view.cancel(cx));
                    }
                    this.close_import(cx);
                }
            });
            self.import_dialog = Some((sheet, view, subscription));
        }
        if !paths.is_empty()
            && let Some((_, view, _)) = &self.import_dialog
        {
            let label = match paths.as_slice() {
                [one] => one.file_name().map_or_else(|| one.display().to_string(), |n| n.to_string_lossy().into_owned()),
                many => format!("{} items", many.len()),
            };
            view.update(cx, |view, cx| view.scan(paths, label, cx));
        }
        cx.notify();
    }

    pub fn open_import(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.open_import_with(Vec::new(), cx);
    }

    pub fn close_import(&mut self, cx: &mut Context<Self>) {
        if let Some((_, view, _)) = self.import_dialog.take() {
            let thumbs: Vec<_> = view.update(cx, |view, _| view.thumbs.drain().map(|(_, i)| i).collect());
            for image in thumbs {
                cx.drop_image(image, None);
            }
        }
        cx.notify();
    }

    pub fn save_import_options(&mut self, options: &Value, cx: &mut Context<Self>) {
        let result = self.db.as_ref().map(|store| crate::save::lock(store).set_meta("import_options", &options.to_string()));
        if let Some(Err(e)) = result {
            self.show_notice(format!("Couldn't remember the import settings: {e}"), cx);
        }
    }

    /// What the catalog already holds, for the import's duplicate checks.
    fn known_files(&self) -> Known {
        let mut known = Known::default();
        for photo in self.catalog.photos() {
            if let Some(hash) = &photo.content_hash {
                known.hashes.insert(hash.clone());
            }
            if let Some(size) = photo.file_size {
                known.name_size.insert((photo.name.to_lowercase(), size));
            }
            if let Origin::File { path } = &photo.origin {
                known.paths.insert(path.clone());
            }
        }
        known
    }

    /// Record a finished file import in the catalog. Returns how many photos were added.
    pub fn commit_file_import(
        &mut self,
        report: &Report,
        preset_id: Option<String>,
        keywords: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        let batch = self.catalog.next_batch;
        let first = self.catalog.next_id();
        let today = today();
        let develop_preset = preset_id.as_deref().and_then(|id| self.presets.get(id));
        let photos: Vec<Photo> = report
            .imported
            .iter()
            .enumerate()
            .map(|(i, file)| {
                let mut photo = Photo {
                    id: first + i,
                    name: file.path.file_name().map_or("Untitled".into(), |n| n.to_string_lossy().into_owned()),
                    folder: file
                        .path
                        .parent()
                        .and_then(|p| p.file_name())
                        .map_or("Imported".into(), |n| n.to_string_lossy().into_owned()),
                    captured: file.info.captured.clone(),
                    captured_at: file.info.captured_at,
                    exif: file.info.exif.clone(),
                    origin: Origin::File { path: file.path.clone() },
                    settings: Settings::default(),
                    rating: 0,
                    flag: crate::catalog::Flag::Unflagged,
                    label: file.info.xmp.as_ref().map(|m| m.label.clone()).unwrap_or_default(),
                    quick_collection: false,
                    keywords: keywords.clone(),
                    title: String::new(),
                    caption: String::new(),
                    history: vec![import_entry(today.clone())],
                    history_cursor: 0,
                    snapshots: Vec::new(),
                    copy_of: None,
                    copy_name: String::new(),
                    edited_at: None,
                    proof: None,
                    import_batch: batch,
                    file_size: Some(file.size),
                    content_hash: Some(file.hash.clone()),
                    as_shot: file.info.as_shot,
                    xmp: Default::default(),
                };
                // What the file already says (from another app, or IPTC from the camera or agency)
                // comes in first; the import's keywords and preset go on top, as in Lightroom.
                if let Some(file_meta) = &file.info.xmp {
                    photo.rating = file_meta.rating;
                    photo.title = file_meta.title.clone();
                    photo.caption = file_meta.caption.clone();
                    let mut merged = file_meta.keywords.clone();
                    merged.extend(keywords.iter().filter(|k| !file_meta.keywords.contains(k)).cloned());
                    photo.keywords = merged;
                    if !file_meta.settings.is_default() {
                        photo.settings = file_meta.settings;
                        photo.record("read-metadata", "Settings from file", "");
                    }
                }
                if let Some(p) = &develop_preset {
                    photo.settings = p.apply(&photo.settings, photo.as_shot);
                    let key = crate::presets::history_key(&p.id, photo.history.len());
                    photo.record(key, format!("Preset: {}", p.name), "");
                }
                if let Some(file_meta) = &file.info.xmp {
                    crate::xmp_sync::mark_synced(&mut photo, file_meta, crate::metadata::stamp(&file.path));
                }
                photo
            })
            .collect();
        if photos.is_empty() {
            return Ok(0);
        }
        // Record the import before anything else happens to the files (a move's originals are
        // removed only after this succeeds).
        if let Some(store) = &self.db {
            crate::save::lock(store).insert_photos(&photos)?;
        }
        let ids: Vec<PhotoId> = photos.iter().map(|p| p.id).collect();
        let count = ids.len();
        self.catalog.add_photos(photos);
        self.after_import(ids, cx);
        self.save_now(cx);
        Ok(count)
    }

    /// Bring in every photo of a Photos library the catalog doesn't have. With `follow`, the
    /// catalog goes on following the library afterwards.
    pub fn import_apple_library(&mut self, library: PathBuf, follow: bool, cx: &mut Context<Self>) {
        self.importing = true;
        let existing = self.catalog.library_photos();
        let first_id = self.catalog.next_id();
        let batch = self.catalog.next_batch;
        let db_path = self.db.as_ref().map(|store| crate::save::lock(store).path().to_path_buf());
        let generation = self.generation;
        let job = cx.background_executor().spawn(async move {
            let contents = apple_photos::read_library(&library)?;
            // Asked for by hand, this brings back what was taken out of the catalog too.
            let mut import = map_library(&library, contents, &existing, &Default::default(), first_id, batch);
            // Write the new rows on a separate connection so a large import doesn't stall the UI.
            if let Some(path) = db_path {
                import.write_error = Db::open(&path).and_then(|mut db| db.insert_photos(&import.photos)).err();
            }
            Ok::<_, ReadError>((library, import))
        });
        self.tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.finish_apple_import(result, follow, cx);
                } else {
                    this.show_notice("The Photos import finished after you switched catalogs, so it was added to the previous catalog.", cx);
                }
            })
            .ok();
        }));
    }

    fn finish_apple_import(&mut self, result: Result<(PathBuf, AppleImport), ReadError>, follow: bool, cx: &mut Context<Self>) {
        self.importing = false;
        let (library, import) = match result {
            Ok(imported) => imported,
            Err(error) => {
                let needs_access = matches!(error, ReadError::PermissionDenied(_));
                let message = error.to_string();
                if let Some((_, view, _)) = &self.import_dialog {
                    view.update(cx, |view, cx| {
                        view.apple_status = Some((message, needs_access));
                        view.stage = Stage::Choose;
                        cx.notify();
                    });
                } else {
                    self.show_notice(message, cx);
                }
                return;
            }
        };
        self.close_import(cx);
        let AppleImport { photos, collections, skipped_videos, skipped_hidden, already_imported, not_downloaded, write_error } =
            import;
        let ids: Vec<PhotoId> = photos.iter().map(|p| p.id).collect();
        if write_error.is_some() {
            // Retry through the normal save path.
            self.dirty.extend(ids.iter().copied());
        }
        self.catalog.add_photos(photos);
        self.take_albums(collections, None);
        self.catalog_dirty = true;
        let added = ids.len();
        if added > 0 {
            self.after_import(ids, cx);
        }
        self.imported_photos_library(library, follow, cx);
        let mut notes = Vec::new();
        if already_imported > 0 {
            notes.push(format!("{already_imported} already in the catalog"));
        }
        if skipped_videos > 0 {
            notes.push(format!("{skipped_videos} videos skipped"));
        }
        if skipped_hidden > 0 {
            notes.push(format!("{skipped_hidden} hidden skipped"));
        }
        if not_downloaded > 0 {
            notes.push(format!("{not_downloaded} only in iCloud"));
        }
        let notes = if notes.is_empty() { String::new() } else { format!(" · {}", notes.join(", ")) };
        self.show_notice(format!("Imported {added} photo{} from Apple Photos{notes}", plural(added)), cx);
    }

    /// Show what was just imported.
    fn after_import(&mut self, ids: Vec<PhotoId>, cx: &mut Context<Self>) {
        self.catalog.next_batch += 1;
        self.catalog_dirty = true;
        self.source = Source::PreviousImport;
        // Everything that came in shows, whatever was being filtered for.
        self.set_filter(self.filter.switched_off(), cx);
        self.set_module(Module::Library, cx);
        let first = self.visible_photos().first().copied().or(ids.first().copied());
        if let Some(first) = first {
            self.select(first, cx);
        }
        // New folders, perhaps on a disk not listed yet.
        self.check_folders(cx);
        cx.notify();
    }
}


pub(crate) fn import_entry(value: impl Into<String>) -> HistoryEntry {
    HistoryEntry { key: "import".into(), label: "Import".into(), value: value.into(), settings: Settings::default() }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Turn a Photos library listing into catalog photos and collections. `existing` are the
/// library's photos the catalog has, and `left_out` those it was told to do without.
pub(crate) fn map_library(
    library: &Path,
    contents: LibraryContents,
    existing: &HashMap<String, PhotoId>,
    left_out: &std::collections::BTreeSet<String>,
    first_id: PhotoId,
    batch: usize,
) -> AppleImport {
    let folder = library
        .file_stem()
        .map_or("Photos Library".into(), |s| s.to_string_lossy().into_owned());
    let mut import = AppleImport {
        photos: Vec::new(),
        collections: Vec::new(),
        skipped_videos: 0,
        skipped_hidden: 0,
        already_imported: 0,
        not_downloaded: 0,
        write_error: None,
    };
    let mut ids: HashMap<&str, PhotoId> = existing.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let mut next_id = first_id;
    for asset in &contents.photos {
        if asset.kind == MediaKind::Video {
            import.skipped_videos += 1;
            continue;
        }
        if asset.hidden {
            import.skipped_hidden += 1;
            continue;
        }
        if ids.contains_key(asset.uuid.as_str()) {
            import.already_imported += 1;
            continue;
        }
        if left_out.contains(&asset.uuid) {
            continue;
        }
        if !asset.available {
            import.not_downloaded += 1;
        }
        let id = next_id;
        next_id += 1;
        ids.insert(&asset.uuid, id);
        import.photos.push(apple_photo(asset, id, &folder, batch));
    }
    let mut members: HashMap<&str, HashSet<PhotoId>> = HashMap::new();
    for asset in &contents.photos {
        if let Some(&id) = ids.get(asset.uuid.as_str()) {
            for album in &asset.albums {
                members.entry(album.as_str()).or_default().insert(id);
            }
        }
    }
    for album in &contents.albums {
        let name = if album.folders.is_empty() {
            album.title.clone()
        } else {
            format!("{} / {}", album.folders.join(" / "), album.title)
        };
        import.collections.push(Collection {
            id: format!("apple:{}", album.uuid),
            name,
            group: Some("Apple Photos".into()),
            parent: None,
            set: false,
            smart: None,
            members: members.remove(album.uuid.as_str()).unwrap_or_default(),
        });
    }
    import
}

fn apple_photo(asset: &ApplePhoto, id: PhotoId, folder: &str, batch: usize) -> Photo {
    let local = asset.created + asset.timezone_offset.unwrap_or(0) as i64;
    let lens = asset
        .lens_model
        .clone()
        .or_else(|| match (&asset.camera_make, &asset.camera_model) {
            (Some(make), Some(model)) if !model.starts_with(make.as_str()) => Some(format!("{make} {model}")),
            (_, Some(model)) => Some(model.clone()),
            _ => None,
        })
        .unwrap_or_else(|| "Unknown".into());
    Photo {
        id,
        name: asset.original_filename.clone(),
        folder: folder.to_string(),
        captured: format_unix(local),
        captured_at: asset.created,
        exif: ingest::exif_strings(
            asset.iso,
            asset.aperture,
            asset.shutter_speed,
            asset.focal_length,
            lens,
            asset.width,
            asset.height,
        ),
        origin: Origin::ApplePhotos { uuid: asset.uuid.clone(), path: asset.original.clone() },
        settings: Settings::default(),
        rating: 0,
        flag: if asset.favorite { crate::catalog::Flag::Picked } else { crate::catalog::Flag::Unflagged },
        label: String::new(),
        quick_collection: false,
        keywords: asset.keywords.clone(),
        title: asset.title.clone().unwrap_or_default(),
        caption: asset.caption.clone().unwrap_or_default(),
        history: vec![import_entry("From Photos")],
        history_cursor: 0,
                    snapshots: Vec::new(),
                    copy_of: None,
                    copy_name: String::new(),
                    edited_at: None,
                    proof: None,
        import_batch: batch,
        file_size: std::fs::metadata(&asset.original).ok().map(|m| m.len()),
        content_hash: None,
        // Read from the RAW the first time it's developed.
        as_shot: None,
        xmp: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apple_photos::AppleAlbum;

    fn asset(uuid: &str, kind: MediaKind, hidden: bool, albums: &[&str]) -> ApplePhoto {
        ApplePhoto {
            uuid: uuid.into(),
            kind,
            original: PathBuf::from(format!("/Lib/originals/A/{uuid}.heic")),
            available: true,
            original_filename: format!("IMG_{uuid}.HEIC"),
            uti: Some("public.heic".into()),
            created: 1_790_622_000,
            timezone_offset: Some(3600),
            width: 4032,
            height: 3024,
            favorite: uuid == "1",
            hidden,
            title: Some("Lagoon".into()),
            caption: None,
            keywords: vec!["ice".into()],
            location: None,
            iso: Some(64.0),
            aperture: Some(1.8),
            shutter_speed: Some(0.004),
            focal_length: Some(6.9),
            lens_model: Some("iPhone back camera".into()),
            camera_make: Some("Apple".into()),
            camera_model: Some("iPhone 17 Pro".into()),
            albums: albums.iter().map(|a| a.to_string()).collect(),
        }
    }

    #[test]
    fn maps_photos_skips_videos_hidden_and_duplicates_and_keeps_album_membership() {
        let contents = LibraryContents {
            photos: vec![
                asset("1", MediaKind::Photo, false, &["album-a"]),
                asset("2", MediaKind::Video, false, &["album-a"]),
                asset("3", MediaKind::Photo, true, &[]),
                asset("4", MediaKind::Photo, false, &["album-a", "album-b"]),
                asset("5", MediaKind::Photo, false, &["album-b"]),
            ],
            albums: vec![
                AppleAlbum { uuid: "album-a".into(), title: "Iceland".into(), folders: vec!["Trips".into()] },
                AppleAlbum { uuid: "album-b".into(), title: "Best".into(), folders: vec![] },
            ],
        };
        let existing = HashMap::from([("5".to_string(), 7usize)]);
        let import = map_library(Path::new("/Users/x/Pictures/Photos Library.photoslibrary"), contents, &existing, &Default::default(), 100, 3);
        assert_eq!(import.photos.len(), 2);
        assert_eq!((import.skipped_videos, import.skipped_hidden, import.already_imported), (1, 1, 1));
        let first = &import.photos[0];
        assert_eq!(first.id, 100);
        assert_eq!(first.name, "IMG_1.HEIC");
        assert_eq!(first.folder, "Photos Library");
        assert!(first.picked(), "favourites become picks");
        assert_eq!(first.import_batch, 3);
        assert_eq!(first.captured, "Sep 28, 2026 · 20:00");
        assert_eq!(first.exif.shutter, "1/250 s");
        assert_eq!(first.exif.aperture, "ƒ/1.8");
        assert_eq!(first.exif.dimensions, "4032 × 3024");
        assert!(matches!(&first.origin, Origin::ApplePhotos { uuid, .. } if uuid == "1"));
        let a = &import.collections[0];
        assert_eq!(a.name, "Trips / Iceland");
        assert_eq!(a.members, HashSet::from([100, 101]));
        // An already-imported photo still joins its albums.
        assert_eq!(import.collections[1].members, HashSet::from([101, 7]));
    }

    /// Imports the real default Photos library into a catalog database, then reads it back.
    /// Prints only counts. Set LAIKA_CATALOG to keep the database for a manual run.
    #[test]
    #[ignore]
    fn imports_the_real_photos_library() {
        let library = apple_photos::default_library().expect("no Photos library");
        let path = crate::app_paths::catalog_override()
            .unwrap_or_else(|| std::env::temp_dir().join("laika-import-test.sqlite"));
        let _ = std::fs::remove_file(&path);
        let started = std::time::Instant::now();
        let mut catalog = crate::catalog::Catalog::sample();
        let mut db = Db::open(&path).unwrap();
        db.save_all(&catalog).unwrap();
        let contents = apple_photos::read_library(&library).unwrap();
        let import = map_library(&library, contents, &HashMap::new(), &Default::default(), catalog.next_id(), catalog.next_batch);
        let read = started.elapsed();
        db.insert_photos(&import.photos).unwrap();
        let n = import.photos.len();
        catalog.add_photos(import.photos);
        catalog.collections.extend(import.collections);
        catalog.next_batch += 1;
        db.save(&catalog, &[], true).unwrap();
        let written = started.elapsed();
        let loaded = Db::open(&path).unwrap().load().unwrap().unwrap();
        let in_albums: usize = loaded.collections.iter().filter(|c| c.group.is_some()).map(|c| c.members.len()).sum();
        println!(
            "imported {n} photos, skipped {} videos / {} hidden / {} iCloud-only; {} albums with {in_albums} memberships; \
             catalog now {} photos; read+map {:?}, write {:?}, reload {:?}",
            import.skipped_videos,
            import.skipped_hidden,
            import.not_downloaded,
            loaded.collections.iter().filter(|c| c.group.is_some()).count(),
            loaded.len(),
            read,
            written - read,
            started.elapsed() - written,
        );
        assert_eq!(loaded.len(), 20 + n);
        assert!(loaded.photos().iter().all(|p| p.history.len() == 1 || p.id < 20));
    }

    #[test]
    fn parses_exif_capture_times() {
        assert_eq!(ingest::parse_exif_time("2026:09:28 19:00:00"), Some(1_790_622_000));
        assert_eq!(ingest::parse_exif_time("garbage"), None);
    }
}
