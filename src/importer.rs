//! Import: the import sheet (sources, a review grid of incoming photos, and options), file
//! import by reference, copy or move (see `ingest`), and Apple Photos libraries read in place.
//! Nothing in a Photos library is ever written.

use crate::settings::{ACCEPT_PLACE_NAMES, METADATA_PRESETS, STACK_RAW_JPEG};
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
use mkit::tag_input::{Tag, TagInput};
use mkit::text_field::TextField;

use crate::app::{Module, Laika, render_image, today};
use crate::capture_time::CaptureTime;
use crate::activity::{Failure, Id as ActivityId, Meter, Note};
use crate::apple_photos::{self, ApplePhoto, LibraryContents, MediaKind, ReadError};
use crate::assets::Icon;
use crate::catalog::{Collection, HistoryEntry, Origin, Photo, PhotoId, Source};
#[cfg(test)]
use crate::db::Db;
use crate::host;
use crate::import_sources::ImportSource;
use crate::import_sources::devices::{self, Device};
use crate::imaging::{Developed, Histogram, Settings, SourceImage};
use crate::ingest::{self, Candidate, Known, Mode, Naming, Phase, Plan, Report};
use crate::ui::{self, MONO, icon, layout, palette, theme};
use serde_json::{Value, json};

/// Review-grid tile size and thumbnail resolution.
const TILE: f32 = 112.0;
const TILE_EDGE: u32 = 240;

/// Where the sheet is importing from.
#[derive(Clone, PartialEq)]
enum From {
    Paths(Vec<PathBuf>, String),
    Volume(ImportSource),
    Device(Device),
    ApplePhotos,
}

#[derive(Clone)]
enum Stage {
    Choose,
    Scanning,
    Review,
    Importing,
    Ejecting,
    Done { summary: String, problems: Vec<String>, card_note: Option<Note> },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportEntry {
    Standard,
    WelcomeFolder,
    WelcomeApplePhotos,
}

/// The import sheet's content.
#[derive(Default)]
pub(crate) struct ImportEdits {
    pub(crate) develop: Option<String>,
    pub(crate) keywords: Vec<String>,
    pub(crate) metadata: Option<crate::photo_metadata::Values>,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl ImportEdits {
    pub(crate) fn watched(develop: Option<String>, metadata: Option<crate::photo_metadata::Values>) -> Self {
        Self { develop, metadata, ..Default::default() }
    }
}

pub struct ImportView {
    app: WeakEntity<Laika>,
    sources: Vec<ImportSource>,
    devices: Vec<Device>,
    device_listing: Option<devices::Listing>,
    scan_error: Option<String>,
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
    welcome_folder: bool,
    mode: Mode,
    mode_control: Entity<SegmentedControl>,
    destination: Option<PathBuf>,
    date_pattern: Entity<TextField>,
    naming: Entity<TextField>,
    initial_naming: Naming,
    custom_name: Entity<TextField>,
    second_copy: Entity<Checkbox>,
    second_folder: Option<PathBuf>,
    verify_copies: Entity<Checkbox>,
    pair_raw_jpeg: Entity<Checkbox>,
    stack_cover: Entity<Select>,
    ignore_patterns: Entity<TextField>,
    minimum_kb: Entity<TextField>,
    hide_folders: Entity<Checkbox>,
    include_video: Entity<Checkbox>,
    open_card: Entity<Checkbox>,
    eject_card: Entity<Checkbox>,
    last_scan: Option<ingest::ScanOptions>,
    preset: Entity<Select>,
    metadata_preset: Entity<Select>,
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
        metadata_presets: Vec<String>,
        stack_default: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        // Start from the options last used with this catalog, as Lightroom does.
        let saved = saved.unwrap_or(Value::Null);
        let text = |key: &str| saved.get(key).and_then(Value::as_str).map(str::to_string);
        let flag = |key: &str, default: bool| saved.get(key).and_then(Value::as_bool).unwrap_or(default);
        let mode = text("mode").as_deref().and_then(Mode::from_id).unwrap_or_default();
        let mode_id = mode.id();
        let custom_text = text("custom_name").unwrap_or_default();
        let initial_naming = text("name_template").map_or_else(
            || Naming::from_id(text("naming").as_deref().unwrap_or_default(), &custom_text),
            |pattern| Naming::Template { pattern, text: custom_text.clone() },
        );
        let preset_id = text("preset")
            .filter(|id| develop_presets.iter().any(|(known, _)| known == id))
            .unwrap_or_else(|| "none".into());
        let date_pattern = text("date_pattern").unwrap_or_else(|| {
            if flag("dated_folders", true) { ingest::DATED_PATTERN.into() } else { String::new() }
        });
        let field = |cx: &mut Context<Self>, label, value: &str| cx.new(|cx| {
            let mut input = TextField::new(cx).with_label(label).with_placeholder(label);
            input.set_value(value, cx);
            input
        });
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
        let date_pattern = field(cx, "Dated folder pattern", &date_pattern);
        let naming = field(cx, "Filename template", initial_naming.pattern());
        let custom_name = field(cx, "Custom text", &custom_text);
        let ignore_patterns = field(cx, "Ignore filename patterns", &text("ignore_patterns").unwrap_or_default());
        let minimum_kb = field(cx, "Minimum file size (KiB)", &saved["minimum_kb"].as_u64().unwrap_or_default().to_string());
        let second_copy = cx.new(|_| Checkbox::new("Make a second copy", flag("second_copy", false)));
        let verify_copies = cx.new(|_| Checkbox::new("Verify copies", flag("verify_copies", true)));
        let pair_raw_jpeg = cx.new(|_| Checkbox::new("Stack RAW and JPEG", flag("pair_raw_jpeg", stack_default)));
        let stack_cover = cx.new(|_| Select::controlled("RAW and JPEG stack cover",
            vec![OptionItem::new("raw", "RAW on top"), OptionItem::new("jpeg", "JPEG on top")],
            Some(if flag("jpeg_on_top", false) { "jpeg" } else { "raw" }.into())));
        let hide_folders = cx.new(|_| Checkbox::new("Ignore hidden folders", flag("hide_folders", true)));
        let include_video = cx.new(|_| Checkbox::new("Include video", flag("include_video", true)));
        let open_card = cx.new(|_| Checkbox::new("Open Import for new cards", flag("open_card", false)));
        let eject_card = cx.new(|_| Checkbox::new("Eject card after import", flag("eject_card", false)));
        let mut presets = vec![OptionItem::new("none", "None")];
        presets.extend(develop_presets.into_iter().map(|(id, name)| OptionItem::new(id, name)));
        let preset = cx.new(|_| Select::controlled("Develop preset", presets, Some(preset_id)));
        let selected = text("metadata_preset").filter(|id| metadata_presets.contains(id)).unwrap_or_default();
        let mut options = vec![OptionItem::new("", "None")];
        options.extend(metadata_presets.into_iter().map(|name| OptionItem::new(name.clone(), name)));
        let metadata_preset = cx.new(|_| Select::controlled("Metadata preset", options, Some(selected)));
        let terms: Vec<&str> = match &saved["keywords"] {
            Value::Array(values) => values.iter().filter_map(Value::as_str).collect(),
            Value::String(value) => value.split(',').map(str::trim).filter(|term| !term.is_empty()).collect(),
            _ => Vec::new(),
        };
        let keywords = cx.new(|cx| {
            let mut input = TagInput::new("Keywords").placeholder("Add keywords");
            input.set_tags(terms.into_iter().map(Tag::new).collect(), cx);
            input
        });
        let skip_duplicates = cx.new(|_| Checkbox::new("Don't import suspected duplicates", flag("skip_duplicates", true)));
        let smart_previews = cx.new(|_| Checkbox::new("Build smart previews", flag("smart_previews", false)));
        let follow = cx.new(|_| Checkbox::new("Keep this catalog in sync with the library", true));
        #[allow(unused_mut)]
        let mut subscriptions = vec![
            cx.subscribe(&mode_control, |view, control, e: &segmented_control::ValueChanged, cx| {
                view.mode = match e.0.as_deref() {
                    Some("copy") => Mode::Copy,
                    Some("move") => Mode::Move,
                    _ => Mode::Add,
                };
                control.update(cx, |c, cx| c.set_value(e.0.clone(), cx));
                cx.notify();
            }),
            cx.subscribe(&stack_cover, |_, select, e: &select::ValueChanged, cx| {
                select.update(cx, |s, cx| s.set_value(e.0.clone(), cx));
                cx.notify();
            }),
            cx.subscribe(&open_card, |view, _, e: &checkbox::ChangeRequested, cx| {
                view.app.update(cx, |app, cx| app.remember_card_dialog(e.0, cx)).ok();
            }),
            cx.subscribe(&naming, |_, _, _: &mkit::text_field::InputChanged, cx| cx.notify()),
            cx.subscribe(&date_pattern, |_, _, _: &mkit::text_field::InputChanged, cx| cx.notify()),
            cx.subscribe(&ignore_patterns, |_, _, _: &mkit::text_field::InputChanged, cx| cx.notify()),
            cx.subscribe(&minimum_kb, |_, _, _: &mkit::text_field::InputChanged, cx| cx.notify()),
            cx.subscribe(&hide_folders, |_, _, _: &checkbox::ChangeRequested, cx| cx.notify()),
            cx.subscribe(&include_video, |_, _, _: &checkbox::ChangeRequested, cx| cx.notify()),
            cx.subscribe(&second_copy, |_, _, _: &checkbox::ChangeRequested, cx| cx.notify()),
            cx.subscribe(&pair_raw_jpeg, |_, _, _: &checkbox::ChangeRequested, cx| cx.notify()),
            cx.subscribe(&preset, |_, select, e: &select::ValueChanged, cx| {
                select.update(cx, |s, cx| s.set_value(e.0.clone(), cx));
            }),
            cx.subscribe(&metadata_preset, |_, select, e: &select::ValueChanged, cx| {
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
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if let Some(owner) = app.upgrade() {
            subscriptions.push(cx.observe(&owner, |_, _, cx| cx.notify()));
        }
        Self {
            app,
            sources: Vec::new(),
            devices: Vec::new(),
            device_listing: None,
            scan_error: None,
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
            welcome_folder: false,
            mode,
            mode_control,
            destination: text("destination").map(PathBuf::from),
            date_pattern,
            naming,
            initial_naming,
            custom_name,
            second_copy,
            second_folder: text("second_folder").map(PathBuf::from),
            verify_copies,
            pair_raw_jpeg,
            stack_cover,
            ignore_patterns,
            minimum_kb,
            hide_folders,
            include_video,
            open_card,
            eject_card,
            last_scan: None,
            preset,
            metadata_preset,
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
        matches!(self.stage, Stage::Scanning | Stage::Importing | Stage::Ejecting)
    }

    /// Look for photos under `paths` and show them for review.
    pub fn scan(&mut self, paths: Vec<PathBuf>, label: String, cx: &mut Context<Self>) {
        let from = From::Paths(paths.clone(), label);
        self.scan_from(paths, from, cx);
    }

    fn scan_volume(&mut self, source: ImportSource, cx: &mut Context<Self>) {
        self.scan_from(vec![source.folder.clone()], From::Volume(source), cx);
    }

    pub(crate) fn set_import_sources(&mut self, sources: Vec<ImportSource>, cx: &mut Context<Self>) {
        self.sources = sources;
        if matches!(self.stage, Stage::Importing) && !self.source_available() {
            self.cancel.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    fn source_available(&self) -> bool {
        match &self.from {
            Some(From::Volume(source)) => self.sources.contains(source),
            Some(From::Device(source)) => self.devices.iter().any(|device| device.same_device(source)),
            _ => true,
        }
    }

    #[cfg(all(not(test), any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    pub(crate) fn set_import_devices(&mut self, devices: Vec<Device>, cx: &mut Context<Self>) {
        self.devices = devices;
        if matches!(self.from, Some(From::Device(_))) && !self.source_available() {
            self.cancel.store(true, Ordering::Relaxed);
            self.device_listing = None;
            if matches!(self.stage, Stage::Review) {
                self.scan_error = Some("Reconnect the device and select it again.".into());
                self.review_scan(Vec::new(), cx);
            }
        }
        cx.notify();
    }

    fn begin_scan(&mut self, from: From, cx: &mut Context<Self>) -> Option<ingest::ScanOptions> {
        if self.busy() {
            return None;
        }
        let options = match self.scan_options(cx) {
            Ok(options) => options,
            Err(error) => {
                self.app.update(cx, |app, cx| app.show_notice(error, cx)).ok();
                return None;
            }
        };
        self.last_scan = Some(options.clone());
        self.cancel = Arc::new(AtomicBool::new(false));
        self.from = Some(from);
        self.scan_error = None;
        self.device_listing = None;
        self.stage = Stage::Scanning;
        self.thumbs.clear();
        self.thumbs_pending.clear();
        cx.notify();
        Some(options)
    }

    fn review_scan(&mut self, found: Vec<Candidate>, cx: &mut Context<Self>) {
        let skip = self.skip_duplicates.read(cx).is_checked();
        self.suspected = found.iter().map(|c| self.known.suspected(c)).collect();
        self.included = self.suspected.iter().map(|s| !(skip && *s)).collect();
        self.candidates = Rc::new(found);
        self.stage = Stage::Review;
        cx.notify();
    }

    fn scan_device(&mut self, device: Device, cx: &mut Context<Self>) {
        let Some(options) = self.begin_scan(From::Device(device.clone()), cx) else { return };
        let cancel = self.cancel.clone();
        cx.spawn(async move |view, cx| {
            let found = devices::scan(device, options, cancel.clone(), cx).await;
            view.update(cx, |view, cx| match found {
                Ok((candidates, listing)) if !cancel.load(Ordering::Relaxed) => {
                    view.device_listing = Some(listing);
                    view.review_scan(candidates, cx);
                }
                other => {
                    view.scan_error = Some(other.err().unwrap_or_else(|| "The device disconnected.".into()));
                    view.review_scan(Vec::new(), cx);
                }
            }).ok();
        }).detach();
    }

    fn scan_from(&mut self, paths: Vec<PathBuf>, from: From, cx: &mut Context<Self>) {
        let Some(options) = self.begin_scan(from, cx) else { return };
        let cancel = self.cancel.clone();
        let job = cx.background_executor().spawn(async move { ingest::scan_with(&paths, &options, &cancel) });
        cx.spawn(async move |view, cx| {
            let found = job.await;
            view.update(cx, |view, cx| view.review_scan(found, cx)).ok();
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

    fn choose_destination(&mut self, second: bool, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose destination".into()),
        });
        cx.spawn(async move |view, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            view.update(cx, |view, cx| {
                let destination = if second { &mut view.second_folder } else { &mut view.destination };
                *destination = paths.into_iter().next();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn selected_count(&self) -> usize {
        self.included.iter().filter(|i| **i).count()
    }

    fn scan_options(&self, cx: &Context<Self>) -> Result<ingest::ScanOptions, String> {
        let minimum = self.minimum_kb.read(cx).text().trim();
        let minimum_kb = if minimum.is_empty() { 0 } else {
            minimum.parse::<u64>().map_err(|_| "Enter a whole file size in KiB.")?
        };
        Ok(ingest::ScanOptions {
            minimum_kb,
            patterns: self.ignore_patterns.read(cx).text().to_owned(),
            hide_folders: self.hide_folders.read(cx).is_checked(),
            video: self.include_video.read(cx).is_checked(),
        })
    }

    fn refresh_scan(&mut self, cx: &mut Context<Self>) {
        match self.from.clone() {
            Some(From::Paths(paths, label)) => self.scan(paths, label, cx),
            Some(From::Volume(source)) => self.scan_volume(source, cx),
            Some(From::Device(source)) if self.source_available() => self.scan_device(source, cx),
            _ => {}
        }
    }

    fn import_mode(&self) -> Mode {
        match self.from {
            Some(From::Device(_)) => Mode::Copy,
            _ if self.welcome_folder => Mode::Add,
            _ => self.mode,
        }
    }

    fn plan(&self, cx: &Context<Self>) -> Result<Plan, String> {
        let mode = self.import_mode();
        let include_motion = self.include_video.read(cx).is_checked();
        let skip_duplicates = self.skip_duplicates.read(cx).is_checked();
        if mode == Mode::Add {
            return Ok(Plan { skip_duplicates, include_motion, ..Default::default() });
        }
        if self.destination.is_none() {
            return Err("Choose a destination folder to copy or move into.".into());
        }
        let pattern = self.naming.read(cx).text().trim();
        let text = self.custom_name.read(cx).text();
        if pattern.is_empty() || !crate::filename::valid(pattern, crate::filename::FILE_TOKENS) {
            return Err("Enter a filename template using the listed tokens.".into());
        }
        let naming = if pattern == self.initial_naming.pattern() && text == self.initial_naming.prefix() {
            self.initial_naming.clone()
        } else {
            Naming::Template { pattern: pattern.to_owned(), text: text.to_owned() }
        };
        let date_pattern = self.date_pattern.read(cx).text().trim();
        if !crate::filename::valid_folder(date_pattern) {
            return Err("Use a relative folder pattern with the listed date tokens.".into());
        }
        let backup = if self.second_copy.read(cx).is_checked() {
            Some(self.second_folder.clone().ok_or("Choose the destination for the second copy.")?)
        } else { None };
        Ok(Plan {
            mode,
            destination: self.destination.clone(),
            dated_folders: !date_pattern.is_empty(),
            date_pattern: Some(date_pattern.to_owned()),
            naming,
            skip_duplicates,
            backup,
            verify: self.verify_copies.read(cx).is_checked(),
            source_is_staged: matches!(self.from, Some(From::Device(_))),
            include_motion,
        })
    }

    /// Import the ticked photos in the background, with progress and cancel.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if matches!(self.stage, Stage::Done { .. }) {
            self.close_sheet(cx);
            return;
        }
        if !matches!(self.stage, Stage::Review) || self.selected_count() == 0 || !self.source_available() {
            return;
        }
        let scan = match self.scan_options(cx) {
            Ok(scan) if Some(&scan) == self.last_scan.as_ref() => scan,
            _ => {
                self.refresh_scan(cx);
                return;
            }
        };
        let plan = match self.plan(cx) {
            Ok(plan) => plan,
            Err(error) => {
                self.app.update(cx, |app, cx| app.show_notice(error, cx)).ok();
                return;
            }
        };
        let chosen: Vec<Candidate> =
            self.candidates.iter().zip(&self.included).filter(|(_, i)| **i).map(|(c, _)| c.clone()).collect();
        let preset = self.preset.read(cx).value().filter(|id| *id != "none").map(str::to_string);
        let keywords = self.keywords.read(cx).tags().iter().map(|t| t.value.clone()).collect();
        let name = self.metadata_preset.read(cx).value().filter(|id| !id.is_empty()).map(str::to_owned);
        let metadata = name.as_ref().and_then(|name| self.app.upgrade()?.read(cx).prefs.get(&METADATA_PRESETS).get(name).cloned());
        let edits = ImportEdits { develop: preset.clone(), keywords, metadata };
        let smart_previews = self.smart_previews.read(cx).is_checked();
        let pair_raw_jpeg = self.pair_raw_jpeg.read(cx).is_checked();
        let jpeg_on_top = self.stack_cover.read(cx).value() == Some("jpeg");
        let eject = self.eject_card.read(cx).is_checked();
        let template = self.naming.read(cx).text().trim();
        let custom = self.custom_name.read(cx).text();
        let use_legacy = template == self.initial_naming.pattern() && custom == self.initial_naming.prefix();
        let options = json!({
            "mode": self.mode.id(),
            "destination": self.destination.as_ref().map(|d| d.to_string_lossy()),
            "date_pattern": self.date_pattern.read(cx).text().trim(),
            "naming": if use_legacy { self.initial_naming.id() } else { "template" },
            "name_template": (!use_legacy || self.initial_naming.id() == "template").then_some(template),
            "custom_name": custom,
            "preset": preset,
            "metadata_preset": name,
            "keywords": edits.keywords,
            "skip_duplicates": plan.skip_duplicates,
            "smart_previews": smart_previews,
            "pair_raw_jpeg": pair_raw_jpeg,
            "jpeg_on_top": jpeg_on_top,
            "ignore_patterns": scan.patterns,
            "minimum_kb": scan.minimum_kb,
            "hide_folders": scan.hide_folders,
            "include_video": scan.video,
            "open_card": self.open_card.read(cx).is_checked(),
            "eject_card": eject,
            "second_copy": self.second_copy.read(cx).is_checked(),
            "second_folder": self.second_folder.as_ref().map(|path| path.to_string_lossy()),
            "verify_copies": self.verify_copies.read(cx).is_checked(),
        });
        if !self.welcome_folder {
            self.app.update(cx, |app, cx| app.save_import_options(&options, cx)).ok();
        }
        self.cancel = Arc::new(AtomicBool::new(false));
        *self.progress.lock().unwrap_or_else(|e| e.into_inner()) =
            ingest::Progress {
                phase: if self.device_listing.is_some() { Phase::Transferring } else { Phase::Importing },
                done: 0,
                total: chosen.len(),
            };
        let Ok(Some((generation, activity, treatment))) = self.app.update(cx, |app, cx| {
            if app.activity.running("Import") { return None; }
            let activity = app.start_activity("Import", Meter::Import(self.progress.clone(), self.cancel.clone()), cx);
            Some((app.generation, activity, crate::develop_defaults::ImportDevelop::new(app)))
        }) else { return };
        self.stage = Stage::Importing;
        let (cancel, progress, known) = (self.cancel.clone(), self.progress.clone(), self.known.clone());
        let job_plan = plan.clone();
        let card_root = self.card_source().and_then(ImportSource::card_root).map(Path::to_path_buf);
        let listing = self.device_listing.take();
        let job = cx.spawn(async move |_, cx| {
            let (chosen, failed) = if let Some(listing) = listing.as_ref() {
                listing.prepare(chosen, cancel.clone(), cx, progress.clone()).await
            } else {
                (chosen, Vec::new())
            };
            cx.background_executor().spawn(async move {
                let set = |p| *progress.lock().unwrap_or_else(|e| e.into_inner()) = p;
                let mut report = ingest::run(&chosen, &job_plan, &known, &cancel, &set);
                report.failed.extend(failed);
                report.pair_raw_jpeg = Some(pair_raw_jpeg);
                report.jpeg_on_top = Some(jpeg_on_top);
                // Prepare the RAW starting point and cache previews before the photos appear.
                let total = report.imported.len();
                treatment.prepare_files(&mut report, &cancel, |i, file| {
                    set(ingest::Progress { phase: Phase::Previews, done: i, total });
                    let _ = crate::thumbs::cache_preview(&Origin::File { path: file.path.clone() });
                });
                if cancel.load(Ordering::Relaxed) && !report.cancelled {
                    ingest::rollback(&mut report, &job_plan);
                    report.cancelled = true;
                }
                let card_check = card_root.map(|root| {
                    set(ingest::Progress { phase: Phase::CheckingCard, done: 0, total: 0 });
                    ingest::check_card(&root, &job_plan, &report, &cancel)
                });
                (report, card_check)
            }).await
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
        // Keep the importer alive if its sheet is put away while the worker still owns copies.
        let view = cx.entity();
        cx.spawn(async move |_, cx| {
            let (report, card_check) = job.await;
            view.update(cx, |view, cx| view.finish(report, card_check, plan, edits, smart_previews, generation, activity, cx));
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

    fn card_source(&self) -> Option<&ImportSource> {
        match &self.from {
            Some(From::Volume(card)) if card.card_root().is_some() => Some(card),
            _ => None,
        }
    }

    fn card_in_use(&self, card: &ImportSource, plan: &Plan, cx: &Context<Self>) -> bool {
        plan.backup.as_deref().is_some_and(|path| card.contains(path))
            || self.app.upgrade().is_some_and(|app| {
                let app = app.read(cx);
                card.contains(&app.catalog_path) || app.catalog.photos().iter()
                    .any(|photo| photo.origin.path().is_some_and(|path| card.contains(path)))
            })
    }

    fn finish(
        &mut self,
        mut report: Report,
        mut card_check: Option<Result<(), String>>,
        plan: Plan,
        edits: ImportEdits,
        smart_previews: bool,
        generation: u64,
        activity: Option<ActivityId>,
        cx: &mut Context<Self>,
    ) {
        self.poll = None;
        let mut problems: Vec<String> = report
            .failed
            .iter()
            .map(|(path, why)| ingest::import_failure(path, why))
            .collect();
        let mut failures: Vec<_> = report.failed.iter().map(|(path, why)| Failure::file(path.clone(), why.clone())).collect();
        let current = self.app.upgrade().is_some_and(|app| app.read(cx).generation == generation);
        if !current || !self.source_available() || report.cancelled || self.cancel.load(Ordering::Relaxed) {
            ingest::rollback(&mut report, &plan);
            let summary = if current && !self.source_available() {
                let reason = "The import source disconnected. Reconnect it and import again.";
                failures.push(Failure::new(None, "Import source", reason));
                "Import stopped when the source disconnected."
            } else { "Import cancelled. No files were added." };
            let card_check = card_check.map(|_| Err("The import stopped before it was recorded.".into()));
            self.finish_file_activity(activity, summary.into(), problems, failures, card_check, cx);
            return;
        }
        let committed = self
            .app
            .update(cx, |app, cx| app.commit_file_import(&report, edits, Module::Library, cx))
            .unwrap_or_else(|_| Err("The window closed".into()));
        let summary = match committed {
            Ok(count) => {
                if plan.mode == Mode::Move {
                    for (path, why) in ingest::finish_move(&report, &plan) {
                        let reason = format!("Couldn't remove the original ({why}). Check the imported copy before removing the original manually.");
                        problems.push(format!("{}: {reason}", path.display()));
                        failures.push(Failure::file(path, reason));
                        if let Some(check @ Ok(())) = &mut card_check {
                            *check = Err("Some originals couldn’t be removed from the card.".into());
                        }
                    }
                }
                if smart_previews {
                    // In the background, from the files where the import left them: the photos
                    // are in the catalog and usable meanwhile.
                    let imported = report.imported.iter().filter(|file| file.info.exif.video.is_none())
                        .map(|file| Origin::File { path: file.path.clone() }).collect();
                    self.app.update(cx, |app, cx| app.build_smart_previews_for(imported, true, cx)).ok();
                }
                let verb = match plan.mode {
                    Mode::Add => "Added",
                    Mode::Copy => "Copied and added",
                    Mode::Move => "Moved and added",
                };
                let videos = report.imported.iter().filter(|file| file.info.exif.video.is_some()).count();
                let photos = count.saturating_sub(videos);
                let mut summary = match (photos, videos) {
                    (0, n) if n > 0 => format!("{verb} {n} video{}", plural(n)),
                    (n, 0) => format!("{verb} {n} photo{}", plural(n)),
                    (n, clips) => format!("{verb} {n} photo{} and {clips} video{}", plural(n), plural(clips)),
                };
                if !report.backups.is_empty() {
                    summary.push_str(&format!(" · {} second cop{}", report.backups.len(),
                        if report.backups.len() == 1 { "y" } else { "ies" }));
                }
                if !report.duplicates.is_empty() {
                    summary.push_str(&format!(" · {} duplicate{} skipped", report.duplicates.len(), plural(report.duplicates.len())));
                }
                if !report.failed.is_empty() {
                    summary.push_str(&format!(" · {} failed", report.failed.len()));
                }
                let card = self.card_source();
                let in_use = card.is_some_and(|card| self.card_in_use(card, &plan, cx));
                if in_use && let Some(check @ Ok(())) = &mut card_check {
                    *check = Err("The card still holds files used by this catalog or a second copy.".into());
                }
                if self.welcome_folder && count > 0 {
                    self.app.update(cx, |app, cx| {
                        app.set_module(Module::Develop, cx);
                        if problems.is_empty() {
                            app.show_notice(summary.clone(), cx);
                        }
                    }).ok();
                    if problems.is_empty() {
                        self.finish_file_activity(activity, summary, problems, failures, card_check, cx);
                        self.close_sheet(cx);
                        return;
                    }
                }
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                if count > 0 && plan.mode != Mode::Add && problems.is_empty()
                    && self.eject_card.read(cx).is_checked()
                    && let Some(card) = card
                {
                    let card = card.clone();
                    if in_use {
                        let reason = "The card still holds files used by this catalog or a second copy.";
                        problems.push(reason.into());
                        failures.push(Failure::new(None, "Card ejection", reason));
                    } else {
                        self.stage = Stage::Ejecting;
                        let job = cx.background_executor().spawn(async move { card.eject() });
                        let view = cx.entity();
                        cx.spawn(async move |_, cx| {
                            let outcome = job.await;
                            view.update(cx, |view, cx| {
                                match outcome {
                                    Ok(()) => summary.push_str(" · Card ready to remove"),
                                    Err(reason) => {
                                        if let Some(check @ Ok(())) = &mut card_check {
                                            *check = Err("The card couldn’t be ejected.".into());
                                        }
                                        problems.push(reason.clone());
                                        failures.push(Failure::new(None, "Card ejection", reason));
                                    }
                                }
                                view.finish_file_activity(activity, summary, problems, failures, card_check, cx);
                            });
                        }).detach();
                        cx.notify();
                        return;
                    }
                }
                summary
            }
            Err(error) => {
                ingest::rollback(&mut report, &plan);
                if let Some(check) = &mut card_check {
                    *check = Err("The catalog couldn’t record the import.".into());
                }
                let reason = format!("The catalog couldn't record the import ({error}). Check that the catalog folder is writable, then try again.");
                problems.push(reason.clone());
                failures.push(Failure::new(None, "Catalog", reason));
                "Import could not be recorded".into()
            }
        };
        self.finish_file_activity(activity, summary, problems, failures, card_check, cx);
    }

    fn finish_file_activity(
        &mut self,
        activity: Option<ActivityId>,
        summary: String,
        problems: Vec<String>,
        failures: Vec<Failure>,
        card_check: Option<Result<(), String>>,
        cx: &mut Context<Self>,
    ) {
        let card_note = card_check.zip(self.card_source()).map(|(result, card)| {
            let (subject, detail) = match result {
                Ok(()) => ("Safe to format", "This import verified copies of all files on the card.".into()),
                Err(reason) => ("Do not format", reason),
            };
            Note { subject: subject.into(), detail: format!("{} · {detail}", card.name) }
        });
        self.app.update(cx, |app, cx| {
            app.activity_notes(activity, card_note.clone().into_iter().collect());
            app.finish_activity(activity, summary.clone(), failures, None, cx);
        }).ok();
        self.stage = Stage::Done { summary, problems, card_note };
        cx.notify();
    }

    fn show_activity(&mut self, cx: &mut Context<Self>) {
        let app = self.app.clone();
        cx.defer(move |cx| {
            app.update(cx, |app, cx| {
                app.close_import(cx);
                app.open_activity(cx);
            }).ok();
        });
    }

    /// Ask for the thumbnail of candidate `index`, decoding a small one in the background.
    fn thumb(&mut self, index: usize, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if matches!(self.from, Some(From::Device(_))) {
            return None;
        }
        if let Some(image) = self.thumbs.get(&index) {
            return Some(image.clone());
        }
        if self.thumb_workers < 4 && self.thumbs_pending.insert(index) {
            self.thumb_workers += 1;
            let candidates = self.candidates.clone();
            let path = self.candidates[index].path.clone();
            let job = cx.background_executor().spawn(async move {
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                if crate::video::is_clip(&path) {
                    return crate::video::poster(&path, TILE_EDGE).ok().map(|s| rgb_image(&s));
                }
                crate::imaging::decode::decode_file(&path, Some(TILE_EDGE)).ok().map(|s| rgb_image(&s))
            });
            cx.spawn(async move |view, cx| {
                let image = job.await;
                view.update(cx, |view, cx| {
                    view.thumb_workers -= 1;
                    if let Some(image) = image
                        && Rc::ptr_eq(&view.candidates, &candidates)
                        && !matches!(view.stage, Stage::Scanning)
                    {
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
        for (i, source) in self.sources.iter().cloned().enumerate() {
            let active = match &self.from {
                Some(From::Volume(selected)) => selected == &source,
                Some(From::Paths(paths, _)) => paths.as_slice() == std::slice::from_ref(&source.folder),
                _ => false,
            };
            rows.push(
                ui::list_row(format!("import-volume-{i}"), active, cx)
                    .justify_start()
                    .child(icon(Icon::HardDrive, layout::ICON_SMALL, p.text_muted))
                    .child(div().truncate().child(source.name.clone()))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if !busy && view.sources.contains(&source) {
                            view.scan_volume(source.clone(), cx);
                        }
                    }))
                    .into_any_element(),
            );
        }
        if !self.welcome_folder {
            for (i, device) in self.devices.iter().cloned().enumerate() {
                let active = matches!(&self.from, Some(From::Device(selected)) if selected.same_device(&device));
                rows.push(
                    ui::list_row(format!("import-device-{i}"), active, cx)
                        .justify_start()
                        .child(icon(Icon::Aperture, layout::ICON_SMALL, p.text_muted))
                        .child(div().truncate().child(device.name.clone()))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if !busy && view.devices.iter().any(|found| found.same_device(&device)) {
                                view.scan_device(device.clone(), cx);
                            }
                        }))
                        .into_any_element(),
                );
            }
        }
        let chosen = match &self.from {
            Some(From::Paths(paths, label))
                if !self.sources.iter().any(|s| paths.as_slice() == std::slice::from_ref(&s.folder)) =>
            {
                Some((Icon::Folder, label.clone()))
            }
            Some(From::Volume(source)) if !self.source_available() => {
                Some((Icon::HardDrive, format!("{} (disconnected)", source.name)))
            }
            Some(From::Device(source)) if !self.source_available() => {
                Some((Icon::Aperture, format!("{} (disconnected)", source.name)))
            }
            _ => None,
        };
        if let Some((source_icon, label)) = chosen {
            rows.push(
                ui::list_row("chosen-source", true, cx)
                    .justify_start()
                    .child(icon(source_icon, layout::ICON_SMALL, p.text_muted))
                    .child(div().truncate().child(label))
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
                            view.device_listing = None;
                            view.from = Some(From::ApplePhotos);
                            cx.notify();
                        }
                    }))
                    .into_any_element(),
            );
        }
        div()
            .id("import-sources")
            .w(px(200.0))
            .flex_none()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .gap(px(2.0))
            .child(div().text_size(px(t.typography.caption)).text_color(p.text_muted).pb(px(t.spacing.xsmall)).child("From"))
            .when(self.sources.is_empty() && (self.devices.is_empty() || self.welcome_folder), |e| {
                e.child(
                    div()
                        .px(px(t.spacing.small))
                        .pb(px(t.spacing.xsmall))
                        .text_size(px(t.typography.caption))
                        .text_color(p.text_muted)
                        .child("No connected import devices found"),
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
                            .description("Choose a device, card, drive or folder, or drop folders and photos onto the window."),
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
                    .child("Looking for photos and videos…")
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
                    EmptyState::new(if self.scan_error.is_some() { "Couldn’t read the device" } else { "No supported files here" })
                        .id(ui::id("import-none"))
                        .icon(icon(Icon::Search, 24.0, p.text_muted))
                        .description(self.scan_error.clone().unwrap_or_else(|| "This source has no photos or videos Laika can import.".into())),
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
        let mut summary = format!("{total} file{} · {selected} selected", plural(total));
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
        let device = matches!(self.from, Some(From::Device(_)));
        let copying = self.import_mode() != Mode::Add;
        let native = cfg!(any(target_os = "macos", target_os = "linux"));
        let field = |label: &'static str| {
            div().flex().flex_col().gap(px(t.spacing.xsmall)).child(
                div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(label),
            )
        };
        let folder = |second: bool, path: Option<&Path>| {
            let name = path.map_or_else(|| "No folder chosen".to_owned(), |path| path.display().to_string());
            div().flex().items_center().gap(px(t.spacing.small)).child(
                div().flex_1().min_w(px(0.0)).font_family(MONO).text_size(px(t.typography.caption)).truncate().child(name),
            ).child(
                Button::new("Choose…")
                    .id(ui::id(if second { "import-second-folder" } else { "import-destination" }))
                    .variant(ButtonVariant::Outline).size(ButtonSize::Small)
                    .on_click(cx.listener(move |view, _, _, cx| view.choose_destination(second, cx))),
            )
        };
        let changed = self.scan_options(cx).ok().as_ref() != self.last_scan.as_ref();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let video_status = self.include_video.read(cx).is_checked().then(|| {
            use crate::video::{Tool, availability};
            availability::notice(self.app.clone(), &[Tool::Ffprobe, Tool::Ffmpeg], false, cx)
        }).flatten();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let video_status: Option<gpui_pre::Div> = None;
        div()
            .id("import-options")
            .w(px(300.0))
            .min_h_0()
            .overflow_y_scroll()
            .pr(px(t.spacing.small))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(t.spacing.large))
            .children(video_status)
            .when(!self.welcome_folder && !device, |e| e.child(field("Import as").child(self.mode_control.clone())))
            .when(device, |e| e.child(field("Import as").child("Copy from device")))
            .when(self.welcome_folder, |e| e.child(field("Import as").child("Add by reference")))
            .when(copying, |e| e
                .child(field("Destination").child(folder(false, self.destination.as_deref())))
                .child(field("Dated subfolders").child(crate::filename::editor(
                    self.date_pattern.clone(), crate::filename::DATE_TOKENS, cx,
                )))
                .child(field("File names")
                    .child(crate::filename::editor(self.naming.clone(), crate::filename::FILE_TOKENS, cx))
                    .when(self.naming.read(cx).text().contains("{text}"), |e| e.child(self.custom_name.clone())))
                .when(native, |e| e
                    .child(self.verify_copies.clone())
                    .child(self.second_copy.clone())
                    .when(self.second_copy.read(cx).is_checked(), |e| e.child(folder(true, self.second_folder.as_deref())))))
            .child(field("Develop preset").child(self.preset.clone()))
            .when(crate::photo_metadata::SUPPORTED, |e| e.child(field("Metadata preset").child(self.metadata_preset.clone())))
            .child(field("Keywords").child(self.keywords.clone()))
            .child(self.skip_duplicates.clone())
            .child(div().debug_selector(|| "import-smart-previews".into()).child(self.smart_previews.clone()))
            .when(native && !self.welcome_folder, |e| e
                .child(self.pair_raw_jpeg.clone())
                .when(self.pair_raw_jpeg.read(cx).is_checked(), |e| e.child(self.stack_cover.clone()))
                .child(self.open_card.clone())
                .when(copying && matches!(self.from, Some(From::Volume(_))), |e| e.child(self.eject_card.clone()))
                .child(field("Source filters")
                    .child(self.include_video.clone())
                    .child(self.hide_folders.clone())
                    .child(self.ignore_patterns.clone())
                    .child(self.minimum_kb.clone())
                    .when(changed && matches!(self.stage, Stage::Review), |e| e.child(
                        Button::new("Apply filters").id(ui::id("import-apply-filters"))
                            .variant(ButtonVariant::Outline).size(ButtonSize::Small)
                            .on_click(cx.listener(|view, _, _, cx| view.refresh_scan(cx))),
                    ))))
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
                                    .on_click(|_, _, cx| crate::web_link::open_full_disk_access(cx)),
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
                let verb = match (progress.phase, self.import_mode()) {
                    (_, _) if cancelling => "Cancelling",
                    (Phase::Previews, _) => "Building previews",
                    (Phase::Transferring, _) => "Reading the device",
                    (Phase::CheckingCard, _) => "Checking card contents",
                    (_, Mode::Add) => "Checking",
                    (_, Mode::Copy) => "Copying",
                    (_, Mode::Move) => "Moving",
                };
                let fraction = if progress.total == 0 { 0.0 } else { progress.done as f32 / progress.total as f32 };
                if progress.total == 0 {
                    (format!("{verb}…"), None)
                } else {
                    (format!("{verb} {} of {}", (progress.done + 1).min(progress.total), progress.total), Some(fraction * 100.0))
                }
            }
            Stage::Ejecting => ("Ejecting card…".into(), None),
            Stage::Done { summary, .. } => (summary.clone(), None),
            Stage::Review if !self.source_available() => ("The import source was disconnected.".into(), None),
            Stage::Review if self.plan(cx).is_err() => (self.plan(cx).unwrap_err(), None),
            Stage::Review if self.scan_options(cx).ok().as_ref() != self.last_scan.as_ref() => {
                ("Apply the filters to update the import list.".into(), None)
            }
            _ => (String::new(), None),
        };
        let (problems, card_note) = match &self.stage {
            Stage::Done { problems, card_note, .. } => (problems.clone(), card_note.clone()),
            _ => (Vec::new(), None),
        };
        let importing = matches!(self.stage, Stage::Importing) && self.from != Some(From::ApplePhotos);
        let done = matches!(self.stage, Stage::Done { .. });
        let can_import = matches!(self.stage, Stage::Review) && self.source_available()
            && selected > 0
            && self.plan(cx).is_ok()
            && self.scan_options(cx).ok().as_ref() == self.last_scan.as_ref();
        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .pt(px(t.spacing.medium))
            .border_t_1()
            .border_color(p.border)
            .when_some(card_note, |e, note| {
                e.child(div().debug_selector(|| "import-card-format".into())
                    .text_size(px(t.typography.caption))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(note.subject))
                    .child(div().text_color(p.text_muted).child(note.detail)))
            })
            .when(!problems.is_empty(), |e| {
                e.child(div().id("import-problems").max_h(px(120.0)).overflow_y_scroll()
                    .flex().flex_col().gap(px(t.spacing.xsmall))
                    .children(problems.into_iter().map(|line| {
                        div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(line)
                    })))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.medium))
                    .child(div().flex_1().min_w(px(0.0)).truncate().child(status))
                    .when_some(bar, |e, value| e.child(div().w(px(220.0)).child(ProgressBar::new("Import progress", value))))
                    .when(crate::activity::SUPPORTED && (importing || done), |e| e.child(
                        div().debug_selector(|| "import-activity".into()).child(
                            Button::new("Activity").id(ui::id("import-activity")).size(ButtonSize::Small)
                                .variant(ButtonVariant::Ghost).on_click(cx.listener(|view, _, _, cx| view.show_activity(cx))),
                        ),
                    ))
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
                    .when(!importing && !matches!(self.stage, Stage::Ejecting) && self.from != Some(From::ApplePhotos), |e| {
                        e.child(
                            div().debug_selector(|| "import-start".into()).child(
                            Button::new(if done { "Done".to_string() } else { format!("Import {selected} file{}", plural(selected)) })
                                .id(ui::id("import-start"))
                                .size(ButtonSize::Small)
                                .disabled(!(can_import || done))
                                .on_click(cx.listener(|view, _, _, cx| view.start(cx))),
                            ),
                        )
                    }),
            )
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
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn pick_open_paths(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: cfg!(target_os = "macos"),
            multiple: true,
            prompt: Some("Open".into()),
        });
        let generation = self.generation;
        cx.spawn(async move |app, cx| {
            let picked = picked.await;
            app.update(cx, |app, cx| {
                if app.generation != generation {
                    return;
                }
                match picked {
                    Ok(Ok(Some(paths))) => app.open_paths(paths, cx),
                    Ok(Err(error)) => app.show_notice(format!("Couldn't open the file chooser: {error}"), cx),
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
    }

    /// Handle paths from the file chooser, a desktop open event, or a window drop.
    pub(crate) fn open_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            if self.welcome_pending {
                return;
            }
            if self.sample_session.is_some() {
                self.close_sample_catalog(cx);
                if self.sample_session.is_some() {
                    return;
                }
            }
            if self.db.is_none() {
                self.open_catalogs(cx);
                return;
            }
            match paths.as_slice() {
                [path] if !path.is_dir() => {
                    if ingest::is_media(path) {
                        let path = std::path::absolute(path).unwrap_or_else(|_| path.clone());
                        self.open_photo(path, cx);
                    } else if crate::preset_panel::is_preset_file(path) {
                        self.open_import_with(paths, cx);
                    } else {
                        self.show_notice(ingest::import_failure(path, "This file type is unsupported. Choose a photo or a video such as MP4 or MOV."), cx);
                    }
                    return;
                }
                _ if self.on_welcome_screen() && self.import_dialog.is_none() => {
                    self.open_import_entry(paths, ImportEntry::WelcomeFolder, cx);
                    return;
                }
                _ => {}
            }
        }
        self.open_import_with(paths, cx);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn open_photo(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.reopen_photo(&path, cx) {
            return;
        }
        let generation = self.generation;
        let cancel = Arc::new(AtomicBool::new(false));
        let media = if crate::video::is_clip(&path) { "video" } else { "photo" };
        let activity = self.start_activity(&format!("Open {media}"), Meter::Unknown(cancel.clone()), cx);
        let worker_cancel = cancel.clone();
        let treatment = crate::develop_defaults::ImportDevelop::new(self);
        let job = cx.background_executor().spawn(async move {
            let plan = Plan {
                mode: Mode::Add,
                destination: None,
                dated_folders: false,
                naming: Naming::Original,
                ..Default::default()
            };
            let mut report = match std::fs::metadata(&path) {
                Ok(meta) if meta.is_file() => {
                    let candidate = Candidate {
                        name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                        path: path.clone(),
                        size: meta.len(),
                    };
                    ingest::run(&[candidate], &plan, &Known::default(), &worker_cancel, &|_| {})
                }
                Ok(_) => Report { failed: vec![(path.clone(), "Choose a media file and try again.".into())], ..Report::default() },
                Err(error) => Report { failed: vec![(path.clone(), ingest::source_read_error(&error))], ..Report::default() },
            };
            treatment.prepare_files(&mut report, &worker_cancel, |_, _| {});
            (path, report)
        });
        cx.spawn(async move |app, cx| {
            let (path, report) = job.await;
            app.update(cx, |app, cx| {
                // The catalog may have changed, or another open may have added this path.
                if app.generation != generation || cancel.load(Ordering::Relaxed) {
                    app.finish_activity(activity, format!("Opening {media} cancelled"), Vec::new(), None, cx);
                    return;
                }
                if app.reopen_photo(&path, cx) {
                    app.finish_activity(activity, format!("Opened a {media} already in this catalog"), Vec::new(), None, cx);
                    return;
                }
                if report.imported.is_empty() {
                    let reason = report.failed.first().map_or("Check that the file is accessible, then try again.", |(_, error)| error);
                    app.show_notice(ingest::import_failure(&path, reason), cx);
                    app.finish_activity(activity, format!("Couldn't open {media}"), vec![Failure::file(path, reason)], None, cx);
                    return;
                }
                match app.commit_file_import(&report, ImportEdits::default(), Module::Develop, cx) {
                    Ok(_) => {
                        app.close_idle_import(cx);
                        app.show_notice("Added to the catalog. Original untouched.", cx);
                        app.finish_activity(activity, format!("Added one {media}"), Vec::new(), None, cx);
                    }
                    Err(error) => {
                        app.show_notice(error.clone(), cx);
                        app.finish_activity(activity, format!("Couldn't add {media}"), vec![Failure::file(path, error)], None, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn reopen_photo(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let existing = self.catalog.photos().iter().find(|photo| {
            photo.copy_of.is_none()
                && matches!(&photo.origin, Origin::File { path: original } if original == path)
        });
        let Some(id) = existing.map(|photo| photo.id) else { return false };
        if !self.visible_photos().contains(&id) {
            self.set_source(Source::All, cx);
            self.set_filter(self.filter.switched_off(), cx);
        }
        self.select(id, cx);
        self.set_module(Module::Develop, cx);
        self.close_idle_import(cx);
        true
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn close_idle_import(&mut self, cx: &mut Context<Self>) {
        if self.import_dialog.as_ref().is_some_and(|(_, view, _)| !view.read(cx).busy()) {
            self.close_import(cx);
        }
    }

    /// Open the import sheet, optionally starting from files or folders (dropped on the window
    /// or opened with Laika).
    pub fn open_import_with(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.open_import_entry(paths, ImportEntry::Standard, cx);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn open_welcome_apple_photos(&mut self, cx: &mut Context<Self>) {
        self.open_import_entry(Vec::new(), ImportEntry::WelcomeApplePhotos, cx);
    }

    fn open_import_entry(&mut self, paths: Vec<PathBuf>, entry: ImportEntry, cx: &mut Context<Self>) {
        // Without files there is nothing to import from: the button, ⌘⇧I and a drop all end here.
        if !host::FILES {
            return;
        }
        if self.import_dialog.is_none() && self.activity.running("Import") {
            self.open_activity(cx);
            return;
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.welcome_pending {
            return;
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.sample_session.is_some() {
            self.show_notice("Return to your catalog to import your photos.", cx);
            return;
        }
        if host::CATALOG_FILES && self.db.is_none() {
            self.open_catalogs(cx);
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
            let saved = if entry == ImportEntry::WelcomeFolder { None } else { self.last_import_options() };
            let saved = self.catalog.settings.resolve(&self.prefs).import_defaults().apply(saved);
            let stack_default = self.catalog_setting(&STACK_RAW_JPEG);
            let develop_presets = self.preset_options();
            let metadata_presets = self.prefs.get(&METADATA_PRESETS).keys().cloned().collect();
            let sources = self.import_sources.clone().unwrap_or_default();
            let devices = self.import_devices.clone();
            let view = cx.new(|cx| {
                let mut view = ImportView::new(app, known, saved, develop_presets, metadata_presets, stack_default, cx);
                view.sources = sources;
                view.devices = devices;
                view.welcome_folder = entry == ImportEntry::WelcomeFolder;
                if view.welcome_folder { view.mode = Mode::Add; }
                if entry == ImportEntry::WelcomeApplePhotos {
                    view.from = Some(From::ApplePhotos);
                }
                view
            });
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

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn open_import_source(&mut self, source: &ImportSource, cx: &mut Context<Self>) {
        if !self.import_sources.as_ref().is_some_and(|sources| sources.contains(source)) {
            self.show_notice("The camera card was disconnected.", cx);
            return;
        }
        if self.sample_session.is_some() {
            self.close_sample_catalog(cx);
        }
        self.open_import_with(Vec::new(), cx);
        if let Some((_, view, _)) = &self.import_dialog {
            if view.read(cx).busy() {
                self.show_notice("Wait for the current scan or import to finish.", cx);
            } else {
                view.update(cx, |view, cx| view.scan_volume(source.clone(), cx));
            }
        }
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

    pub(crate) fn last_import_options(&self) -> Option<Value> {
        self.db.as_ref().and_then(|store| crate::save::lock(store).meta("import_options"))
            .and_then(|text| serde_json::from_str(&text).ok())
    }

    fn remember_card_dialog(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let mut options = self.last_import_options().and_then(|value| value.as_object().cloned()).unwrap_or_default();
        options.insert("open_card".into(), json!(enabled));
        self.save_import_options(&Value::Object(options), cx);
    }

    pub fn save_import_options(&mut self, options: &Value, cx: &mut Context<Self>) {
        let result = self.db.as_ref().map(|store| crate::save::lock(store).set_meta("import_options", &options.to_string()));
        if let Some(Err(e)) = result {
            self.show_notice(format!("Couldn't remember the import settings: {e}"), cx);
        }
    }

    /// What the catalog already holds, for the import's duplicate checks.
    pub(crate) fn known_files(&self) -> Known {
        Known::from_catalog(&self.catalog)
    }

    /// Record a finished file import in the catalog. Returns how many photos were added.
    pub(crate) fn commit_file_import(
        &mut self,
        report: &Report,
        edits: ImportEdits,
        module: Module,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        self.commit_file_import_with_view(report, edits, Some(module), cx)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn commit_watched_import(
        &mut self, report: &Report, edits: ImportEdits, cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        self.commit_file_import_with_view(report, edits, None, cx)
    }

    fn commit_file_import_with_view(
        &mut self, report: &Report, edits: ImportEdits, view: Option<Module>, cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        let mut edits = edits;
        if crate::keywords::SUPPORTED {
            edits.keywords = self.canonical_keywords(std::mem::take(&mut edits.keywords));
        }
        let with_metadata = edits.metadata.is_some();
        let prefs = self.catalog.settings.resolve(&self.prefs);
        let (photos, credited) = imported_photos(&self.catalog, &prefs, &self.presets, report, edits);
        if photos.is_empty() {
            return Ok(0);
        }
        // Record the import before anything else happens to the files (a move's originals are
        // removed only after this succeeds).
        let ids: Vec<PhotoId> = photos.iter().map(|p| p.id).collect();
        let stacks = import_stacks(&self.catalog, &prefs, report, &photos);
        let paired = stacks.is_some();
        if paired {
            // A queued save may still contain the previous stack list.
            self.flush_blocking()?;
        }
        if let Some(store) = &self.db {
            let mut db = crate::save::lock(store);
            if let Some(stacks) = &stacks {
                let mut meta = crate::db::CatalogMeta::of(&self.catalog);
                meta.stacks = stacks.clone();
                db.write(&crate::db::WriteBatch { photos: photos.clone(), meta: Some(meta), ..Default::default() })?;
            } else {
                db.insert_photos(&photos)?;
            }
        }
        if let Some(stacks) = stacks {
            self.catalog.stacks = stacks;
        }
        let count = ids.len();
        self.catalog.add_photos(photos);
        if with_metadata {
            self.after_catalog_write(&ids, cx);
        } else if !credited.is_empty() {
            self.after_catalog_write(&credited, cx);
        }
        if let Some(module) = view {
            self.after_import(ids, module, cx);
        } else {
            self.record_import_batch();
            // Keep the current source, filters, and active photo during background work.
            if self.catalog.photos().len() == ids.len() {
                self.select(ids[0], cx);
            }
            self.refresh_import_views(&ids, cx);
        }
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
        let store = self.db.clone();
        let generation = self.generation;
        let activity = self.start_activity("Import from Apple Photos", Meter::ReadOnly, cx);
        let source = library.clone();
        let credit = crate::metadata_policy::ImportCredit::for_app(self);
        let treatment = crate::develop_defaults::ImportDevelop::new(self);
        let job = cx.background_executor().spawn(async move {
            let contents = apple_photos::read_library(&library)?;
            // Asked for by hand, this brings back what was taken out of the catalog too.
            let mut import = map_library(&library, contents, &existing, &Default::default(), first_id, batch);
            for photo in &mut import.photos {
                treatment.initialize_photo(photo);
                credit.apply(photo);
            }
            // Write through the Laika session that owns the lock, even if the user has moved
            // to another catalog by the time Photos returns its rows.
            if let Some(store) = store {
                import.write_error = crate::save::lock(&store).insert_photos(&import.photos).err();
            }
            Ok::<_, ReadError>((library, import))
        });
        self.tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                let (summary, failures) = match &result {
                    Ok((_, import)) => (
                        format!("Read {} photos from Apple Photos", import.photos.len()),
                        import.write_error.as_ref().map(|why| Failure::new(None, "Catalog save", why.clone())).into_iter().collect(),
                    ),
                    Err(error) => ("Couldn't read the Photos library".into(), vec![Failure::file(source, error.to_string())]),
                };
                this.finish_activity(activity, summary, failures, None, cx);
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
            self.after_import(ids, Module::Library, cx);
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
            notes.push(format!("{not_downloaded} need their originals downloaded in Photos before import"));
        }
        let notes = if notes.is_empty() { String::new() } else { format!(" · {}", notes.join(", ")) };
        self.show_notice(format!("Imported {added} photo{} from Apple Photos{notes}", plural(added)), cx);
    }

    /// Show what was just imported.
    pub(crate) fn after_import(&mut self, ids: Vec<PhotoId>, module: Module, cx: &mut Context<Self>) {
        self.record_import_batch();
        self.source = Source::PreviousImport;
        // Everything that came in shows, whatever was being filtered for.
        self.set_filter(self.filter.switched_off(), cx);
        let first = self.visible_photos().first().copied().or(ids.first().copied());
        if let Some(first) = first {
            self.select(first, cx);
        }
        self.set_module(module, cx);
        self.refresh_import_views(&ids, cx);
    }

    fn record_import_batch(&mut self) {
        self.catalog.next_batch += 1;
        self.catalog_dirty = true;
    }

    fn refresh_import_views(&mut self, ids: &[PhotoId], cx: &mut Context<Self>) {
        self.gallery = None;
        self.timeline = None;
        // New folders, perhaps on a disk not listed yet.
        self.check_folders(cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.people_after_import(ids, cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.index_similar_import(ids, cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.trigger_action(crate::actions::Trigger::Import, ids.to_vec(), Source::PreviousImport, cx);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let _ = ids;
        cx.notify();
    }
}


/// Prepare the same rows for the import sheet, folder watches, and unattended imports.
pub(crate) fn imported_photos(
    catalog: &crate::catalog::Catalog,
    prefs: &crate::settings::Prefs,
    presets: &crate::presets::PresetStore,
    report: &Report,
    edits: ImportEdits,
) -> (Vec<Photo>, Vec<PhotoId>) {
    let batch = catalog.next_batch;
    let first = catalog.next_id();
    let today = today();
    let ImportEdits { develop, keywords, metadata } = edits;
    let fallback;
    let treatment = if let Some(prepared) = &report.develop {
        &prepared.treatment
    } else {
        fallback = crate::develop_defaults::ImportDevelop::from_prefs(prefs);
        &fallback
    };
    let develop_preset = develop.as_deref().and_then(|id| presets.get(id));
    let credit = crate::metadata_policy::ImportCredit::from_prefs(prefs);
    let write_policy = crate::metadata_policy::WritePolicy::from_catalog(catalog, prefs);
    let mut credited = Vec::new();
    let photos: Vec<Photo> = report
        .imported
        .iter()
        .enumerate()
        .map(|(i, file)| {
            let capture_time = file.info.capture_time;
            let (captured, captured_at) = CaptureTime::display_fields(capture_time);
            let mut photo = Photo {
                id: first + i,
                name: file.path.file_name().map_or("Untitled".into(), |n| n.to_string_lossy().into_owned()),
                folder: file
                    .path
                    .parent()
                    .and_then(|p| p.file_name())
                    .map_or("Imported".into(), |n| n.to_string_lossy().into_owned()),
                captured,
                captured_at,
                capture_time,
                exif: file.info.exif.clone(),
                origin: Origin::File { path: file.path.clone() },
                settings: Settings::default(),
                before_settings: None,
                rating: 0,
                flag: crate::catalog::Flag::Unflagged,
                label: file.info.xmp.as_ref().map(|m| m.label.clone()).unwrap_or_default(),
                quick_collection: false,
                keywords: keywords.clone(),
                title: String::new(),
                caption: String::new(),
                details: Default::default(),
                plugin_fields: Default::default(),
                clip_edit: Default::default(),
                history: vec![import_entry(today.clone())],
                history_cursor: 0,
                history_limit: treatment.history_limit(),
                snapshots: Vec::new(),
                copy_of: None,
                copy_name: String::new(),
                edited_at: None,
                proof: None,
                import_batch: batch,
                file_size: Some(file.size),
                content_hash: Some(file.hash.clone()),
                as_shot: file.info.as_shot,
                people: Vec::new(),
                location_edit: file.info.xmp.as_ref().and_then(|meta| meta.location),
                place_suggestion: None,
                xmp: Default::default(),
            };
            let tone = report.develop.as_ref().and_then(|prepared| prepared.tone.get(i)).and_then(Option::as_ref);
            treatment.starting_edit(&photo.exif, photo.as_shot, tone).apply_to(&mut photo);
            // Read embedded or sidecar edits, then layer the selected import preset on top.
            if let Some(file_meta) = &file.info.xmp {
                photo.rating = file_meta.rating;
                photo.title = file_meta.title.clone();
                photo.caption = file_meta.caption.clone();
                photo.details = file_meta.details.clone();
                let mut merged = file_meta.keywords.clone();
                merged.extend(keywords.iter().filter(|k| !file_meta.keywords.contains(k)).cloned());
                photo.keywords = merged;
                if photo.exif.video.is_none() && !file_meta.settings.is_default() {
                    photo.settings = file_meta.settings;
                    photo.record("read-metadata", "Settings from file", "");
                }
            }
            if photo.exif.video.is_none() && let Some(p) = &develop_preset {
                photo.settings = p.apply(&photo.settings, photo.as_shot);
                let key = crate::presets::history_key(&p.id, photo.history.len());
                photo.record(key, format!("Preset: {}", p.name), "");
            }
            if let Some(file_meta) = &file.info.xmp {
                crate::xmp_sync::mark_synced(&mut photo, file_meta, crate::metadata::stamp(&file.path),
                    write_policy);
            }
            if let Some(preset) = &metadata {
                preset.apply(&mut photo);
            }
            if credit.apply(&mut photo) { credited.push(photo.id); }
            if let Some(at) = photo.gps() {
                let suggestion = crate::places::Suggestion::at(at, &catalog.saved_places);
                if prefs.value(&ACCEPT_PLACE_NAMES) { suggestion.apply(&mut photo); }
                photo.place_suggestion = Some(Box::new(suggestion));
            }
            photo
        })
        .collect();
    (photos, credited)
}

pub(crate) fn import_stacks(
    catalog: &crate::catalog::Catalog,
    prefs: &crate::settings::Prefs,
    report: &Report,
    photos: &[Photo],
) -> Option<crate::stacks::Stacks> {
    let mut stacks = catalog.stacks.clone();
    let pair = report.pair_raw_jpeg.unwrap_or_else(|| {
        prefs.value(&crate::settings::IMPORT_PAIR).unwrap_or_else(|| prefs.value(&STACK_RAW_JPEG))
    });
    let jpeg_on_top = report.jpeg_on_top.unwrap_or_else(|| prefs.value(&crate::settings::IMPORT_JPEG_ON_TOP).unwrap_or(false));
    if !crate::stacks::SUPPORTED {
        return None;
    }
    let nearby = || catalog.photos().iter().filter_map(|photo| match &photo.origin {
        Origin::File { path } => Some((photo, path.as_path())),
        _ => None,
    }).chain(photos.iter().zip(&report.imported).map(|(photo, file)| (photo, file.source.as_path())));
    let incoming = photos.iter().map(|photo| photo.id).collect();
    let collapse = prefs.value(&crate::settings::COLLAPSE_IMPORT_STACKS);
    let mut paired = pair && stacks.pair_imports(nearby(), &incoming, collapse, jpeg_on_top);
    if !report.motions.is_empty() {
        let ids: HashMap<_, _> = photos.iter().zip(&report.imported)
            .map(|(photo, file)| (file.path.as_path(), photo.id)).collect();
        for (still, clip) in &report.motions {
            if let (Some(&still), Some(&clip)) = (ids.get(still.as_path()), ids.get(clip.as_path())) {
                paired |= stacks.pair_motion(still, clip, collapse);
            }
        }
    }
    paired |= stacks.pair_motion_files(nearby(), &incoming, collapse);
    paired.then_some(stacks)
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
    let capture_time = (asset.created != 0).then_some(asset.created)
        .and_then(|utc| CaptureTime::from_utc_seconds(utc, asset.timezone_offset));
    let (captured, captured_at) = CaptureTime::display_fields(capture_time);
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
        captured,
        captured_at,
        capture_time,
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
        before_settings: None,
        rating: 0,
        flag: if asset.favorite { crate::catalog::Flag::Picked } else { crate::catalog::Flag::Unflagged },
        label: String::new(),
        quick_collection: false,
        keywords: asset.keywords.clone(),
        title: asset.title.clone().unwrap_or_default(),
        caption: asset.caption.clone().unwrap_or_default(),
        details: Default::default(),
        plugin_fields: Default::default(),
        clip_edit: Default::default(),
        history: vec![import_entry("From Photos")],
        history_cursor: 0,
        history_limit: 0,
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
        people: Vec::new(),
        location_edit: None,
        place_suggestion: None,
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
        drop(db);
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
        assert_eq!(CaptureTime::from_exif("2026:09:28 19:00:00", None, None).map(CaptureTime::local_seconds), Some(1_790_622_000));
        assert_eq!(CaptureTime::from_exif("garbage", None, None), None);
    }
}
