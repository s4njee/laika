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

use crate::settings::{EDITOR, EDITORS, EDIT_OPTIONS};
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
    /// The installed editors and any chosen by file.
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
    claimed: HashSet<PathBuf>,
    /// What would have been opened, editor and files: tests open nothing.
    #[cfg(test)]
    pub opened: Vec<(PathBuf, Vec<PathBuf>)>,
}

impl EditIn {
    pub fn new(prefs: &crate::settings::Prefs) -> Self {
        EditIn {
            editors: Vec::new(),
            looked: false,
            editor: prefs.get(&EDITOR).clone(),
            options: prefs.value(&EDIT_OPTIONS).unwrap_or_default(),
            dialog: None,
            watches: Watches::default(),
            watching: None,
            working: 0,
            claimed: HashSet::new(),
            #[cfg(test)]
            opened: Vec::new(),
        }
    }

    /// The editor ⌘E would offer first: the one used last, if it is still there.
    pub fn usual(&self) -> Option<Editor> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if let Some(editor) = external::override_editor() {
            return Some(editor);
        }
        self.editor.as_deref().and_then(Editor::at).or_else(|| self.editors.first().cloned())
    }
}

/// One photo's hand-over, worked out before any file is written.
enum Job {
    /// The photo's own file.
    Open { path: PathBuf },
    /// A copy of the file.
    Copy { of: PhotoId, from: PathBuf, to: PathBuf },
    /// A rendered file with the adjustments applied.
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

fn carry_out(job: Job, settings: &ExportSettings) -> Result<Ready, (String, String)> {
    let named = |path: &Path| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match job {
        Job::Open { path } => match Stamp::of(&path) {
            Some(_) => Ok(Ready { path, copy_of: None, dimensions: None, size: None }),
            None => Err((named(&path), "The original file is missing or inaccessible. Reconnect its drive or use Locate missing photo in the Library.".into())),
        },
        Job::Copy { of, from, to } => {
            copy_for_editor(&from, &to).map_err(|e| (named(&from), format!("The file couldn't be copied ({e}). Check access to the original and make sure its folder is writable.")))?;
            Ok(describe(to, of))
        }
        Job::Render { of, item, to } => {
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir).map_err(|e| (item.name.clone(), format!("The edit folder couldn't be created ({e}). Check that its parent folder is writable.")))?;
            }
            export::write_new(&item, settings, &to).map_err(|e| (item.name.clone(), format!("The adjusted copy couldn't be saved ({e}). Check that the original is accessible and the destination is writable.")))?;
            Ok(describe(to, of))
        }
    }
}

fn copy_for_editor(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(not(target_family = "wasm"))]
    {
        let temporary = tempfile::NamedTempFile::new_in(to.parent().unwrap_or(Path::new(".")))?;
        std::fs::copy(from, temporary.path())?;
        temporary.persist_noclobber(to)?;
    }
    #[cfg(target_family = "wasm")]
    std::fs::copy(from, to)?;
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EditUsingPreset {
    pub id: u64,
    // Keep AppKit from installing the text-sensitive shortcut as a menu equivalent.
    pub from_menu: bool,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl gpui_pre::Action for EditUsingPreset {
    fn boxed_clone(&self) -> Box<dyn gpui_pre::Action> { Box::new(self.clone()) }
    fn partial_eq(&self, other: &dyn gpui_pre::Action) -> bool {
        other.as_any().downcast_ref::<Self>() == Some(self)
    }
    fn name(&self) -> &'static str { Self::name_for_type() }
    fn name_for_type() -> &'static str { "laika::EditUsingPreset" }
    fn build(value: serde_json::Value) -> gpui_pre::Result<Box<dyn gpui_pre::Action>> {
        let id = serde_json::from_value(value)?;
        Ok(Box::new(Self { id, from_menu: false }))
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
        if !host::PROGRAMS || self.edit_in.dialog.is_some() || !self.has_photos() || self.photo().exif.video.is_some() {
            return;
        }
        if !self.edit_in.looked {
            self.edit_in.looked = true;
            for editor in self.prefs.get(&EDITORS).iter().filter_map(|path| Editor::at(path)).chain(external::installed()) {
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
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if let Some(space) = self.prefs.value(&crate::settings::EDITOR_COLOR_SPACE) {
            options.space = space;
        }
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
                if !self.remember_edit_choices(Some(editor.path.clone()), self.edit_in.options, cx) {
                    return;
                }
                if !self.edit_in.editors.iter().any(|e| e.path == editor.path) {
                    self.edit_in.editors.insert(0, editor.clone());
                }
            }
            None => self.show_notice(format!("Couldn't find an editor at “{}”. Choose an installed application or command in Other.", path.display()), cx),
        }
    }

    pub(crate) fn reset_editor_discovery(&mut self) {
        self.edit_in.editor = self.prefs.get(&EDITOR).clone();
        self.edit_in.editors.clear();
        self.edit_in.looked = false;
    }

    pub(crate) fn clear_default_editor(&mut self, cx: &mut Context<Self>) {
        if self.remember_edit_choices(None, self.edit_in.options, cx) {
            self.edit_in.editors.clear();
            self.edit_in.looked = false;
        }
    }

    fn remember_edit_choices(&mut self, editor: Option<PathBuf>, options: Options, cx: &mut Context<Self>) -> bool {
        if self.change_preferences(cx, |prefs| {
            prefs.set(&EDITOR, editor.clone());
            prefs.set(&EDIT_OPTIONS, Some(options));
        }) {
            self.edit_in.editor = editor;
            self.edit_in.options = options;
            true
        } else {
            false
        }
    }

    /// The dialog's Edit button: remember the choice and hand the selection over.
    pub fn finish_edit_in(&mut self, editor: Editor, options: Options, cx: &mut Context<Self>) {
        self.close_edit_dialog(cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let remembered = if external::override_editor().is_some_and(|item| item.path == editor.path) {
            self.edit_in.editor.clone()
        } else {
            Some(editor.path.clone())
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let remembered = Some(editor.path.clone());
        self.remember_edit_choices(remembered, options, cx);
        let targets = self.selected_photos();
        self.send_to_editor(targets, editor, options, cx);
    }

    /// Prepare each of `ids` as `options` say and open them all in `editor`. The files are
    /// written in the background; the catalog changes when they are there.
    pub fn send_to_editor(&mut self, ids: Vec<PhotoId>, editor: Editor, options: Options, cx: &mut Context<Self>) {
        self.prepare_editor_handoff(ids, editor, options.what, settings_for(options), "-Edit", true, cx);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn send_to_editor_preset(&mut self, id: u64, cx: &mut Context<Self>) {
        use crate::settings::EDITOR_PRESETS;
        if !self.enabled_commands(cx).contains(&crate::shortcuts::Command::EditIn) {
            return;
        }
        let Some(preset) = self.prefs.get(&EDITOR_PRESETS).iter().find(|preset| preset.id == id).cloned() else {
            return;
        };
        let Some(editor) = Editor::at(&preset.application).filter(|editor| external::launchable(&editor.path)) else {
            self.show_settings_notice(format!("Choose an installed application for “{}” in Settings.", preset.name), crate::settings::EDITOR_PRESETS.definition, cx);
            return;
        };
        let ids = self.selected_photos();
        self.prepare_editor_handoff(ids, editor, What::Adjusted, preset.settings(), &preset.suffix, preset.stack, cx);
    }

    fn prepare_editor_handoff(
        &mut self,
        ids: Vec<PhotoId>,
        editor: Editor,
        what: What,
        settings: ExportSettings,
        suffix: &str,
        stack: bool,
        cx: &mut Context<Self>,
    ) {
        // Reserve each name while its background job runs, including across separate handoffs.
        let mut claimed = Vec::new();
        let extension = settings.file_type.extension("");
        let mut jobs = Vec::new();
        for id in ids.into_iter().filter(|id| self.catalog.contains(*id)) {
            let photo = self.catalog.photo(id);
            let own = self.file_of(id).filter(|file| external::file_is_editable(file));
            let taken = |path: &Path| self.edit_in.claimed.contains(path) || path.exists();
            let job = match (what, own) {
                (What::Original, Some(path)) => Job::Open { path },
                (What::Copy, Some(from)) => {
                    let extension = from.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
                    Job::Copy { of: id, to: external::edit_path(&from, &extension, taken), from }
                }
                // A RAW, a sample or a photo in the Photos library goes out as a rendering.
                // Nothing is ever written inside the Photos library.
                _ => {
                    let beside = self.file_of(id).unwrap_or_else(|| export::default_folder().join(&photo.name));
                    Job::Render { of: id, item: Box::new(Item::of(photo)), to: external::handoff_path(&beside, &extension, suffix, taken) }
                }
            };
            if let Job::Copy { to, .. } | Job::Render { to, .. } = &job {
                self.edit_in.claimed.insert(to.clone());
                claimed.push(to.clone());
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
        let work = cx.background_executor().spawn(async move { jobs.into_iter().map(|job| carry_out(job, &settings)).collect::<Vec<_>>() });
        cx.spawn(async move |this, cx| {
            let results = work.await;
            this.update(cx, |this, cx| {
                this.edit_in.working = this.edit_in.working.saturating_sub(count);
                for path in claimed {
                    this.edit_in.claimed.remove(&path);
                }
                // A catalog opened meanwhile is another catalog: the files stay where they
                // were written, and it knows nothing of them.
                if this.generation == generation {
                    this.files_ready_for_editor(results, editor, stack, cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn files_ready_for_editor(&mut self, results: Vec<Result<Ready, (String, String)>>, editor: Editor, stack: bool, cx: &mut Context<Self>) {
        let mut files = Vec::new();
        let mut added = Vec::new();
        let mut failed = Vec::new();
        for result in results {
            match result {
                Ok(ready) => {
                    if let Some(of) = ready.copy_of.filter(|of| self.catalog.contains(*of)) {
                        let id = self.catalog.add_edit(of, &ready.path, ready.dimensions, ready.size, &editor.name);
                        if stack && crate::stacks::SUPPORTED {
                            self.catalog.stacks.stack_edit(of, id);
                        }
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
            (Err(error), _) => {
                let name = files[0].file_name().unwrap_or(files[0].as_os_str()).to_string_lossy();
                let others = if files.len() == 1 { String::new() } else { format!(" and {} more", files.len() - 1) };
                format!("Couldn't open “{name}”{others} in {} ({error}). Choose an installed editor and try again.", editor.name)
            }
            (Ok(()), []) => format!("Opened {} in {}", photos(files.len()), editor.name),
            (Ok(()), [(name, error), rest @ ..]) if files.is_empty() => {
                let others = if rest.is_empty() { String::new() } else { format!(" ({} other photos also failed)", rest.len()) };
                format!("Couldn't prepare “{name}”{others}. {error}")
            }
            (Ok(()), [(name, error), rest @ ..]) => {
                format!("Opened {} in {}. {} couldn't be prepared, including “{name}”. {error}", photos(files.len()), editor.name, photos(rest.len() + 1))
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
            self.aids.clear_focus(id);
        }
        if self.preview.photo.is_some_and(|shown| ids.contains(&shown)) {
            // The loupe's source, its Before and its zoom tiles are all of the old file.
            self.preview.reload = true;
            self.preview.before_key = None;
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
