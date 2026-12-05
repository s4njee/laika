//! Edit In (L25): hand the selected photos to another editor and take their saves back.
//!
//! - **⌘E** (or "Edit in…" in a thumbnail's menu) asks which editor and what to hand it: a
//!   copy with the photo's adjustments (a TIFF beside the original, 16 or 8 bits, in the
//!   colour space chosen), a copy of the file, or the file itself.
//! - A copy is added to the catalog as a photo of its own, beside its original: the same
//!   capture time, rating, keywords and collections, and no adjustments (they are in its
//!   pixels).
//! - Whatever was handed over is watched. When the editor saves, the photo is read again:
//!   its thumbnail, the loupe, the zoom tiles and its size, with no import.
//!
//! The editors, the names and the watching are in [`crate::external`]; this is the app's
//! side of it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_pre::{Context, Div, Entity, IntoElement, PathPromptOptions, Render, Subscription, Task, WeakEntity, Window, div, prelude::*, px};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::dialog::{Dialog, OpenChanged};
use mkit::segmented_control::{Item as Segment, SegmentedControl};
use mkit::select::{self, OptionItem, Select};

use crate::app::Laika;
use crate::catalog::{Origin, PhotoId};
use crate::export::{self, ExportSettings, FileType, Item};
use crate::external::{self, Editor, Options, Stamp, Watches, What};
use crate::host;
use crate::imaging::output::ColorSpace;
use crate::ui::{self, palette, theme};

/// The editor list's entry that opens a file dialog rather than naming an editor.
const OTHER: &str = "other…";
/// How often the files out with an editor are looked at.
const LOOK_EVERY: Duration = Duration::from_millis(1500);

pub struct EditIn {
    /// The editors offered: the known ones on this Mac, and any chosen by file.
    pub editors: Vec<Editor>,
    pub(crate) looked: bool,
    /// The editor used last.
    pub editor: Option<PathBuf>,
    /// How photos were handed over last.
    pub options: Options,
    pub dialog: Option<(Entity<Dialog>, Entity<EditPanel>, Subscription)>,
    /// The files out with an editor.
    pub watches: Watches,
    watching: Option<Task<()>>,
    /// Photos being prepared for an editor.
    pub working: usize,
    /// What would have been opened, editor and files: tests open nothing.
    #[cfg(test)]
    pub opened: Vec<(PathBuf, Vec<PathBuf>)>,
}

impl EditIn {
    pub fn new(prefs: &crate::prefs::Prefs) -> Self {
        EditIn {
            editors: Vec::new(),
            looked: false,
            editor: prefs.editor.clone(),
            options: prefs.edit_options.as_ref().map(Options::from_json).unwrap_or_default(),
            dialog: None,
            watches: Watches::default(),
            watching: None,
            working: 0,
            #[cfg(test)]
            opened: Vec::new(),
        }
    }

    /// The editor ⌘E would offer first: the one used last, if it is still there.
    pub fn usual(&self) -> Option<Editor> {
        self.editor.as_deref().and_then(Editor::at).or_else(|| self.editors.first().cloned())
    }
}

/// One photo's hand-over, worked out before any file is written.
enum Job {
    /// The photo's own file.
    Open { path: PathBuf },
    /// A copy of the file.
    Copy { of: PhotoId, from: PathBuf, to: PathBuf },
    /// A TIFF with the adjustments applied.
    Render { of: PhotoId, item: Box<Item>, to: PathBuf },
}

/// A file ready for the editor, and the photo it is a new copy of (if it is one).
struct Ready {
    path: PathBuf,
    copy_of: Option<PhotoId>,
    dimensions: Option<String>,
    size: Option<u64>,
}

fn settings_for(options: Options) -> ExportSettings {
    ExportSettings { file_type: FileType::Tiff, sixteen_bit: options.sixteen_bit, color_space: options.space, ..ExportSettings::default() }
}

fn carry_out(job: Job, options: Options) -> Result<Ready, (String, String)> {
    let named = |path: &Path| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match job {
        Job::Open { path } => match Stamp::of(&path) {
            Some(_) => Ok(Ready { path, copy_of: None, dimensions: None, size: None }),
            None => Err((named(&path), "its file can't be found".into())),
        },
        Job::Copy { of, from, to } => {
            std::fs::copy(&from, &to).map_err(|e| (named(&from), e.to_string()))?;
            Ok(describe(to, of))
        }
        Job::Render { of, item, to } => {
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir).map_err(|e| (item.name.clone(), e.to_string()))?;
            }
            export::write_to(&item, &settings_for(options), &to).map_err(|e| (item.name.clone(), e))?;
            Ok(describe(to, of))
        }
    }
}

fn describe(path: PathBuf, of: PhotoId) -> Ready {
    let dimensions = crate::ingest::probe(&path).map(|info| info.exif.dimensions);
    let size = std::fs::metadata(&path).ok().map(|m| m.len());
    Ready { path, copy_of: Some(of), dimensions, size }
}

fn photos(n: usize) -> String {
    if n == 1 { "1 photo".into() } else { format!("{n} photos") }
}

/// The dialog's body: which editor, and what to hand it.
pub struct EditPanel {
    app: WeakEntity<Laika>,
    count: usize,
    /// Every photo's own file can go out: none is a RAW, or has no file of its own.
    files_can_go: bool,
    editors: Vec<Editor>,
    pub editor: Entity<Select>,
    pub what: Entity<Select>,
    pub depth: Entity<SegmentedControl>,
    pub space: Entity<Select>,
    _subscriptions: Vec<Subscription>,
}

impl EditPanel {
    fn chosen_editor(&self, cx: &Context<Self>) -> Option<Editor> {
        let id = self.editor.read(cx).value()?.to_string();
        self.editors.iter().find(|e| e.path.to_string_lossy() == id).cloned()
    }

    pub fn options(&self, cx: &Context<Self>) -> Options {
        Options {
            what: self.what.read(cx).value().and_then(What::from_id).unwrap_or_default(),
            sixteen_bit: self.depth.read(cx).value() != Some("8"),
            space: self.space.read(cx).value().map_or(ColorSpace::Srgb, ColorSpace::from_id),
        }
    }
}

impl Render for EditPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let t = theme(cx);
        let editor = self.chosen_editor(cx);
        let options = self.options(cx);
        let row = |label: &'static str, control: gpui_pre::AnyElement| -> Div {
            div()
                .h(px(t.controls.medium))
                .flex()
                .items_center()
                .gap(px(t.spacing.medium))
                .child(div().w(px(96.0)).flex_none().text_color(p.text_muted).child(label))
                .child(div().flex_1().min_w(px(0.0)).child(control))
        };
        let explanation = match (options.what, self.files_can_go) {
            (What::Adjusted, true) => "A TIFF is written beside the original with the adjustments applied, and added to the catalog.",
            (What::Adjusted, false) => {
                "A TIFF is written beside the original with the adjustments applied, and added to the catalog. A RAW, or a photo without a file of its own, can only go out this way."
            }
            (What::Copy, _) => "The file is copied as it is, without Laika's adjustments, and the copy is added to the catalog.",
            (What::Original, _) => "The editor opens the photo's own file. What it saves replaces the original, and Laika's adjustments then apply on top.",
        };
        let adjusted = options.what == What::Adjusted;
        div()
            .w(px(480.0))
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .text_color(p.text)
            .child(row("Editor", div().debug_selector(|| "edit-in-editor".into()).child(self.editor.clone()).into_any_element()))
            .child(row("Edit", div().debug_selector(|| "edit-in-what".into()).child(self.what.clone()).into_any_element()))
            .child(div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(explanation))
            .when(adjusted, |e| {
                e.child(row("Bit depth", div().debug_selector(|| "edit-in-depth".into()).child(self.depth.clone()).into_any_element()))
                    .child(row("Colour space", div().debug_selector(|| "edit-in-space".into()).child(self.space.clone()).into_any_element()))
            })
            .child(
                div()
                    .mt(px(t.spacing.small))
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.small))
                    .child(div().flex_1().text_size(px(t.typography.caption)).text_color(p.text_muted).child(photos(self.count)))
                    .child(
                        div().debug_selector(|| "edit-in-cancel".into()).child(
                            Button::new("Cancel")
                                .id(ui::id("edit-in-cancel"))
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|panel, _, _, cx| {
                                    panel.app.update(cx, |app, cx| app.close_edit_dialog(cx)).ok();
                                })),
                        ),
                    )
                    .child(
                        div().debug_selector(|| "edit-in-confirm".into()).child(
                            Button::new("Edit")
                                .id(ui::id("edit-in-confirm"))
                                .variant(ButtonVariant::Default)
                                .size(ButtonSize::Small)
                                .disabled(editor.is_none())
                                .on_click(cx.listener(|panel, _, _, cx| {
                                    let Some(editor) = panel.chosen_editor(cx) else { return };
                                    let options = panel.options(cx);
                                    panel.app.update(cx, |app, cx| app.finish_edit_in(editor, options, cx)).ok();
                                })),
                        ),
                    ),
            )
    }
}

impl Laika {
    /// ⌘E: ask which editor the selected photos go to, and as what.
    pub fn edit_in(&mut self, cx: &mut Context<Self>) {
        // Without other programs there is no editor to hand a photo to.
        if !host::PROGRAMS || self.edit_in.dialog.is_some() || !self.has_photos() {
            return;
        }
        if !self.edit_in.looked {
            self.edit_in.looked = true;
            for editor in external::installed() {
                if !self.edit_in.editors.iter().any(|e| e.path == editor.path) {
                    self.edit_in.editors.push(editor);
                }
            }
        }
        // The editor used last stays on offer wherever it is.
        if let Some(last) = self.edit_in.editor.as_deref().and_then(Editor::at)
            && !self.edit_in.editors.iter().any(|e| e.path == last.path)
        {
            self.edit_in.editors.insert(0, last);
        }
        let targets = self.selected_photos();
        let files_can_go = targets.iter().all(|&id| self.file_of(id).is_some_and(|file| external::file_is_editable(&file)));
        let editors = self.edit_in.editors.clone();
        let usual = self.edit_in.usual().map(|e| e.path.to_string_lossy().into_owned());
        let mut options = self.edit_in.options;
        if !files_can_go {
            options.what = What::Adjusted;
        }
        let app = cx.entity().downgrade();
        let count = targets.len();
        let panel = cx.new(|cx| {
            let editor_options: Vec<OptionItem> = editors
                .iter()
                .map(|e| OptionItem::new(e.path.to_string_lossy(), e.name.clone()))
                .chain([OptionItem::new(OTHER, "Other…")])
                .collect();
            let editor = cx.new(|_| Select::new("Editor", editor_options, usual));
            let what_options =
                What::ALL.into_iter().map(|w| OptionItem::new(w.id(), w.label()).disabled(w != What::Adjusted && !files_can_go)).collect();
            let what = cx.new(|_| Select::new("What to edit", what_options, Some(options.what.id().into())));
            let depth = cx.new(|_| {
                SegmentedControl::new(
                    "Bit depth",
                    vec![Segment::new("16", "16 bits"), Segment::new("8", "8 bits")],
                    Some(if options.sixteen_bit { "16" } else { "8" }.into()),
                )
            });
            let space_options = ColorSpace::ALL.into_iter().map(|s| OptionItem::new(s.id(), s.label())).collect();
            let space = cx.new(|_| Select::new("Colour space", space_options, Some(options.space.id().into())));
            let subscriptions = vec![
                cx.subscribe(&editor, |panel: &mut EditPanel, _, e: &select::ValueChanged, cx| {
                    if e.0.as_deref() == Some(OTHER) {
                        let options = panel.options(cx);
                        panel.app.update(cx, |app, cx| app.choose_editor(options, cx)).ok();
                    }
                    cx.notify();
                }),
                cx.subscribe(&what, |_, _, _: &select::ValueChanged, cx| cx.notify()),
            ];
            EditPanel { app, count, files_can_go, editors, editor, what, depth, space, _subscriptions: subscriptions }
        });
        let focus = self.focus.clone();
        let title = if count == 1 { "Edit in another app".to_string() } else { format!("Edit {} in another app", photos(count)) };
        let body = panel.clone();
        let dialog = cx.new(|_| Dialog::with_content(title, move || body.clone()).return_focus_to(&focus));
        let subscription = cx.subscribe(&dialog, |this, _, e: &OpenChanged, cx| {
            if !e.0 {
                this.edit_in.dialog = None;
                cx.notify();
            }
        });
        self.edit_in.dialog = Some((dialog, panel, subscription));
        cx.notify();
    }

    pub fn close_edit_dialog(&mut self, cx: &mut Context<Self>) {
        self.edit_in.dialog = None;
        cx.notify();
    }

    /// "Other…": choose an application (or a command) to edit with, then ask again with it.
    fn choose_editor(&mut self, options: Options, cx: &mut Context<Self>) {
        self.edit_in.options = options;
        self.close_edit_dialog(cx);
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Choose editor".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| {
                this.use_editor(&path, cx);
                this.edit_in(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Make the editor at `path` the one offered first.
    pub fn use_editor(&mut self, path: &Path, cx: &mut Context<Self>) {
        match Editor::at(path) {
            Some(editor) => {
                if !self.edit_in.editors.iter().any(|e| e.path == editor.path) {
                    self.edit_in.editors.insert(0, editor.clone());
                }
                self.edit_in.editor = Some(editor.path);
                self.remember_edit_choices();
            }
            None => self.show_notice(format!("There is nothing to open photos with at {}", path.display()), cx),
        }
    }

    fn remember_edit_choices(&mut self) {
        self.prefs.editor = self.edit_in.editor.clone();
        self.prefs.edit_options = Some(self.edit_in.options.to_json());
        if self.prefs_enabled
            && let Err(e) = self.prefs.save(&crate::prefs::default_path())
        {
            eprintln!("preferences: {e}");
        }
    }

    /// The dialog's Edit button: remember the choice and hand the selection over.
    pub fn finish_edit_in(&mut self, editor: Editor, options: Options, cx: &mut Context<Self>) {
        self.close_edit_dialog(cx);
        self.edit_in.editor = Some(editor.path.clone());
        self.edit_in.options = options;
        self.remember_edit_choices();
        let targets = self.selected_photos();
        self.send_to_editor(targets, editor, options, cx);
    }

    /// Prepare each of `ids` as `options` say and open them all in `editor`. The files are
    /// written in the background; the catalog changes when they are there.
    pub fn send_to_editor(&mut self, ids: Vec<PhotoId>, editor: Editor, options: Options, cx: &mut Context<Self>) {
        // Decide every name first, so two photos never race for one.
        let mut claimed: HashSet<PathBuf> = HashSet::new();
        let mut jobs = Vec::new();
        for id in ids.into_iter().filter(|id| self.catalog.contains(*id)) {
            let photo = self.catalog.photo(id);
            let own = self.file_of(id).filter(|file| external::file_is_editable(file));
            let taken = |path: &Path| claimed.contains(path) || path.exists();
            let job = match (options.what, own) {
                (What::Original, Some(path)) => Job::Open { path },
                (What::Copy, Some(from)) => {
                    let extension = from.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
                    Job::Copy { of: id, to: external::edit_path(&from, &extension, taken), from }
                }
                // A RAW, a sample or a photo in the Photos library goes out as a rendering.
                // Nothing is ever written inside the Photos library.
                _ => {
                    let beside = self.file_of(id).unwrap_or_else(|| export::default_folder().join(&photo.name));
                    Job::Render { of: id, item: Box::new(Item::of(photo)), to: external::edit_path(&beside, "tif", taken) }
                }
            };
            if let Job::Copy { to, .. } | Job::Render { to, .. } = &job {
                claimed.insert(to.clone());
            }
            jobs.push(job);
        }
        if jobs.is_empty() {
            return;
        }
        let count = jobs.len();
        self.edit_in.working += count;
        if jobs.iter().any(|job| matches!(job, Job::Render { .. })) {
            self.show_notice(format!("Preparing {} for {}…", photos(count), editor.name), cx);
        }
        let generation = self.generation;
        let work = cx.background_executor().spawn(async move { jobs.into_iter().map(|job| carry_out(job, options)).collect::<Vec<_>>() });
        cx.spawn(async move |this, cx| {
            let results = work.await;
            this.update(cx, |this, cx| {
                this.edit_in.working = this.edit_in.working.saturating_sub(count);
                // A catalog opened meanwhile is another catalog: the files stay where they
                // were written, and it knows nothing of them.
                if this.generation == generation {
                    this.files_ready_for_editor(results, editor, cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn files_ready_for_editor(&mut self, results: Vec<Result<Ready, (String, String)>>, editor: Editor, cx: &mut Context<Self>) {
        let mut files = Vec::new();
        let mut added = Vec::new();
        let mut failed = Vec::new();
        for result in results {
            match result {
                Ok(ready) => {
                    if let Some(of) = ready.copy_of.filter(|of| self.catalog.contains(*of)) {
                        let id = self.catalog.add_edit(of, &ready.path, ready.dimensions, ready.size, &editor.name);
                        self.dirty.insert(id);
                        self.catalog_dirty = true;
                        added.push(id);
                    }
                    if let Some(stamp) = Stamp::of(&ready.path) {
                        self.edit_in.watches.add(&ready.path, stamp);
                    }
                    files.push(ready.path);
                }
                Err(failure) => failed.push(failure),
            }
        }
        if !added.is_empty() {
            self.gallery = None;
            self.timeline = None;
            // The new files are in folders the panel shows.
            self.check_folders(cx);
        }
        self.save_ui_state();
        self.save_now(cx);
        if let Some(&first) = added.first() {
            self.select(first, cx);
        }
        let opened = if files.is_empty() { Ok(()) } else { self.open_in_editor(&editor, &files) };
        let text = match (&opened, failed.as_slice()) {
            (Err(error), _) => error.clone(),
            (Ok(()), []) => format!("Opened {} in {}", photos(files.len()), editor.name),
            (Ok(()), [(name, error)]) if files.is_empty() => format!("Couldn't prepare {name}: {error}"),
            (Ok(()), [(name, error), rest @ ..]) => {
                format!("Opened {} in {}. {} couldn't be prepared: {name}: {error}", photos(files.len()), editor.name, photos(rest.len() + 1))
            }
        };
        self.show_notice(text, cx);
        self.watch_external_edits(cx);
        cx.notify();
    }

    fn open_in_editor(&mut self, editor: &Editor, files: &[PathBuf]) -> Result<(), String> {
        #[cfg(test)]
        {
            self.edit_in.opened.push((editor.path.clone(), files.to_vec()));
            Ok(())
        }
        #[cfg(not(test))]
        editor.open(files)
    }

    // ---------------------------------------------------------------- the editor's saves

    /// Keep looking at the files out with an editor, for as long as there are any.
    pub fn watch_external_edits(&mut self, cx: &mut Context<Self>) {
        // (Tests take their looks themselves, with `check_external_edits`.)
        if cfg!(test) || !host::PROGRAMS || self.edit_in.watching.is_some() || self.edit_in.watches.is_empty() {
            return;
        }
        self.edit_in.watching = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK_EVERY).await;
                let Ok(paths) = this.update(cx, |this, _| this.edit_in.watches.paths()) else { break };
                if paths.is_empty() {
                    this.update(cx, |this, _| this.edit_in.watching = None).ok();
                    break;
                }
                // A file on a disk that has gone to sleep can take its time: not on this thread.
                let readings = cx.background_executor().spawn(async move { read_stamps(paths) }).await;
                if this.update(cx, |this, cx| this.external_readings(&readings, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    /// One look at the watched files, now.
    pub fn check_external_edits(&mut self, cx: &mut Context<Self>) {
        if !host::PROGRAMS {
            return;
        }
        let readings = read_stamps(self.edit_in.watches.paths());
        self.external_readings(&readings, cx);
    }

    fn external_readings(&mut self, readings: &HashMap<PathBuf, Option<Stamp>>, cx: &mut Context<Self>) {
        let saved = self.edit_in.watches.look(|path| readings.get(path).copied().flatten());
        if saved.is_empty() {
            return;
        }
        for path in &saved {
            self.file_saved_elsewhere(path, cx);
        }
        self.save_ui_state();
    }

    /// Another app has saved over `path`: everything read from the file is read again, for
    /// every photo that is a version of it.
    pub fn file_saved_elsewhere(&mut self, path: &Path, cx: &mut Context<Self>) {
        let ids: Vec<PhotoId> = self
            .catalog
            .photos()
            .iter()
            .filter(|p| matches!(&p.origin, Origin::File { path: file } if file == path))
            .map(|p| p.id)
            .collect();
        if ids.is_empty() {
            // It has left the catalog: nothing is waiting for its saves.
            self.edit_in.watches.remove(path);
            return;
        }
        let dimensions = crate::ingest::probe(path).map(|info| info.exif.dimensions);
        let size = std::fs::metadata(path).ok().map(|m| m.len());
        let origin = self.catalog.photo(ids[0]).origin.clone();
        crate::thumbs::discard_cached(&origin);
        if let Some(proxies) = crate::smart_preview::Proxies::current() {
            // A smart preview of the old pixels would stand in for the new ones.
            proxies.discard(&origin);
        }
        for &id in &ids {
            let photo = self.catalog.photo_mut(id);
            if let Some(dimensions) = &dimensions {
                photo.exif.dimensions = dimensions.clone();
            }
            (photo.file_size, photo.content_hash) = (size, None);
            self.dirty.insert(id);
            self.forget_thumb(id, cx);
            self.review.forget(id, cx);
        }
        if self.preview.photo.is_some_and(|shown| ids.contains(&shown)) {
            // The loupe's source, its Before and its zoom tiles are all of the old file.
            self.preview.reload = true;
            self.preview.before_ready = false;
            self.preview.mixer_reference = None;
            self.loupe.layer.borrow_mut().photo = None;
            self.forget_detail_pane(cx);
            self.request_develop(cx);
        }
        // What was found in the old pixels (a sky, a subject) is found again in the new.
        self.finder.look_again();
        for &id in &ids {
            self.ensure_found(id, cx);
        }
        // Its shape may have changed, and with it the layouts made from shapes.
        self.gallery = None;
        self.timeline = None;
        self.save_now(cx);
        let name = self.catalog.photo(ids[0]).name.clone();
        self.show_notice(format!("{name} was saved in another app: read again"), cx);
        cx.notify();
    }

    /// The watched files a moved folder took with it are watched where they are now.
    pub(crate) fn watches_moved(&mut self, old: &Path, new: &Path) {
        for path in self.edit_in.watches.paths() {
            if let Some(moved) = crate::folders::rebased(&path, old, new) {
                self.edit_in.watches.moved(&path, &moved);
            }
        }
    }

    /// What a catalog stored of its watched files; files of photos it no longer has are let go.
    pub(crate) fn restore_watches(&mut self, stored: Option<&serde_json::Value>, cx: &mut Context<Self>) {
        let files: HashSet<PathBuf> = self.catalog.files().into_iter().map(|(_, file)| file).collect();
        self.edit_in.watches = Watches::from_json(stored);
        self.edit_in.watches.retain(|path| files.contains(path));
        self.watch_external_edits(cx);
    }
}

fn read_stamps(paths: Vec<PathBuf>) -> HashMap<PathBuf, Option<Stamp>> {
    paths
        .into_iter()
        .map(|path| {
            let stamp = Stamp::of(&path);
            (path, stamp)
        })
        .collect()
}
