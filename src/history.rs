//! Develop's History and Snapshots panels (L13).
//!
//! - **History** is the whole list of edits, kept in the catalog. Click a step to go back to
//!   it; hover one to see it in the Navigator without changing the photo. Right-click a step
//!   to make a snapshot from it or to clear the steps above it. The ✕ clears the history,
//!   keeping the photo as it is.
//! - **Snapshots** are named copies of the settings. **+** (⌘N) saves the current ones; click a
//!   snapshot to apply it (as an undoable step), hover to preview it, right-click to rename it,
//!   update it with the current settings or delete it.

use crate::develop_help as help;
use std::sync::Arc;

use gpui_pre::{
    AppContext, Context, Entity, Focusable, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point,
    Render, RenderImage, Subscription, Task, WeakEntity, Window, div, prelude::*, px, uniform_list,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::context_menu::{self, ContextMenu, ItemSelected, MenuItem};
use mkit::dialog::{Dialog, OpenChanged};
use mkit::icon_button::{IconButton, Size as IconSize, Variant as IconVariant};
use mkit::text_field::{self, TextField};
use mkit::tooltip::Tooltip;

use crate::shortcuts::Command;
use crate::workspace::{Section, Side, workspace_header};
use crate::app::{Preview, Laika, render_image, today};
use crate::assets::Icon;
use crate::catalog::PhotoId;
use crate::imaging::{Prepared, Settings, develop};
use crate::ui::{self, icon, layout, list_row, numeric, palette, section_title, theme};

/// Snapshot rows shown before the list scrolls.
const SNAPSHOT_ROWS: f32 = 5.0;

/// What the pointer is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoverSource {
    Step(usize),
    Snapshot(usize),
    /// A row of the Presets panel, counted from the top.
    Preset(usize),
    /// The white balance picker, over the photo.
    WhiteBalance,
}

/// The Navigator's preview of a history step or snapshot under the pointer.
#[derive(Default)]
pub struct HoverPreview {
    target: Option<(HoverSource, PhotoId, Settings)>,
    /// The last preview developed, and what it shows.
    image: Option<(PhotoId, Settings, Arc<RenderImage>)>,
    running: bool,
    task: Option<Task<()>>,
}

/// What a context menu was opened on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuTarget {
    BeforeAfter,
    DevelopScope,
    Step(usize),
    Snapshot(usize),
    /// A develop preset, by id.
    Preset(String),
    /// One of the person's preset groups.
    PresetFolder(String),
    /// A thumbnail in the grid or filmstrip.
    Photo(PhotoId),
    TimelineHeader { id: String, at: PhotoId },
    Keywords(Option<String>),
    MetadataPresets,
    AlbumCaption,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    AlbumEncoding,
    Map,
    SavedPlace(usize),
    /// A row of the Collections panel, by the collection's id.
    Collection(String),
    /// The Collections panel's + button: what can be made (inside this set, if any).
    NewCollection(Option<String>),
    /// A row of the Folders panel's tree: a folder's path, or a disk.
    Folder(String),
    WorkspaceSection(crate::workspace::Side, Option<crate::workspace::Section>),
}

pub struct MenuState {
    pub menu: Entity<ContextMenu>,
    _subscriptions: [Subscription; 2],
}

/// What the dialog is asking.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Ask {
    NewSnapshot(Settings),
    RenameSnapshot(usize),
    ClearHistory,
    /// Name the current Library filter as a preset.
    NewFilterPreset,
    /// Name a collection being made or renamed (which, the Collections panel remembers).
    NameCollection,
    /// Confirm deleting the collection the Collections panel is asking about.
    DeleteCollection,
    /// Name a folder being renamed or made (which, the Folders panel remembers).
    NameFolder,
    /// Confirm what Synchronize Folder found.
    ConfirmFolder,
    AutoStack,
    EventGap,
    MoveMapPin,
    SaveMapPlace,
    SuggestMapLocations,
    RenameEvent(PhotoId),
    NewKeyword,
    RenameKeyword,
    KeywordSynonyms,
    SaveKeywordSet,
}

impl Ask {
    /// A yes-or-no question, with no name to type.
    fn confirms(self) -> bool {
        matches!(self, Ask::ClearHistory | Ask::DeleteCollection | Ask::ConfirmFolder | Ask::MoveMapPin | Ask::SuggestMapLocations)
    }
}

/// The content of the snapshot-name and clear-history dialogs.
pub struct HistoryPanel {
    app: WeakEntity<Laika>,
    ask: Ask,
    name: Option<Entity<TextField>>,
    /// What a yes-or-no question says under its title.
    note: String,
    stack_section: Option<StackSection>,
    /// Where the keyboard is while a yes-or-no question is up, so Enter answers it.
    focus: gpui_pre::FocusHandle,
    _subscription: Option<Subscription>,
}

struct StackSection {
    generation: u64,
    photos: Vec<PhotoId>,
}

impl HistoryPanel {
    fn typed(&self, cx: &gpui_pre::App) -> String {
        self.name.as_ref().map(|f| f.read(cx).text().trim().to_string()).unwrap_or_default()
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let (ask, name) = (self.ask, self.typed(cx));
        if !self.ready(&name) {
            return;
        }
        self.app.update(cx, |app, cx| app.finish_history_dialog(ask, name, self.stack_section.as_ref(), cx)).ok();
    }

    fn ready(&self, value: &str) -> bool {
        match self.ask {
            Ask::AutoStack => value.parse::<u64>().is_ok(),
            Ask::EventGap => value.parse::<u32>().is_ok_and(|minutes| minutes > 0),
            ask => ask.confirms() || ask == Ask::KeywordSynonyms || !value.is_empty(),
        }
    }
}

impl Render for HistoryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let t = theme(cx);
        let (action, variant) = match self.ask {
            Ask::NewSnapshot(_) => ("Create", ButtonVariant::Default),
            Ask::NewFilterPreset => ("Save", ButtonVariant::Default),
            Ask::EventGap => ("Save", ButtonVariant::Default),
            Ask::NameCollection | Ask::NameFolder => ("OK", ButtonVariant::Default),
            Ask::NewKeyword | Ask::RenameKeyword | Ask::KeywordSynonyms | Ask::SaveKeywordSet => ("Save", ButtonVariant::Default),
            Ask::AutoStack => ("Stack", ButtonVariant::Default),
            Ask::SuggestMapLocations => ("Apply suggestions", ButtonVariant::Default),
            Ask::MoveMapPin => ("Move", ButtonVariant::Default),
            Ask::SaveMapPlace => ("Save", ButtonVariant::Default),
            Ask::ConfirmFolder => ("Synchronize", ButtonVariant::Default),
            Ask::DeleteCollection => ("Delete", ButtonVariant::Destructive),
            Ask::RenameSnapshot(_) | Ask::RenameEvent(_) => ("Rename", ButtonVariant::Default),
            Ask::ClearHistory => ("Clear history", ButtonVariant::Destructive),
        };
        let ready = self.ready(&self.typed(cx));
        let note = self.note.clone();
        div()
            .w(px(360.0))
            .flex()
            .flex_col()
            .gap(px(t.spacing.large))
            .text_color(p.text)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|panel, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "enter" {
                    panel.confirm(cx);
                }
            }))
            .when_some(self.name.clone(), |e, field| e.child(field))
            .when(!note.is_empty(), |e| e.child(div().text_color(p.text_muted).child(note)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(t.spacing.small))
                    .child(
                        Button::new("Cancel")
                            .id(ui::id("history-dialog-cancel"))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|panel, _, _, cx| {
                                panel.app.update(cx, |app, cx| app.close_history_dialog(cx)).ok();
                            })),
                    )
                    .child(
                        Button::new(action)
                            .id(ui::id("history-dialog-confirm"))
                            .variant(variant)
                            .size(ButtonSize::Small)
                            .disabled(!ready)
                            .on_click(cx.listener(|panel, _, _, cx| panel.confirm(cx))),
                    ),
            )
    }
}

impl Laika {
    // ---------------------------------------------------------------- hover preview

    /// The pointer is over a step or snapshot: show `settings` in the Navigator.
    pub(crate) fn hover(&mut self, source: HoverSource, settings: Settings, cx: &mut Context<Self>) {
        if self.context_menu.is_some() {
            return;
        }
        let target = (source, self.selected, settings);
        if self.hover.target == Some(target) {
            return;
        }
        self.hover.target = Some(target);
        if !self.hover.running {
            self.start_hover_render(cx);
        }
        cx.notify();
    }

    /// The pointer left `source` (or, with `None`, the list).
    pub(crate) fn unhover(&mut self, source: Option<HoverSource>, cx: &mut Context<Self>) {
        let Some((current, ..)) = self.hover.target else { return };
        // Leaving one row after entering the next mustn't cancel the new one.
        if source.is_some_and(|source| source != current) {
            return;
        }
        self.hover.target = None;
        cx.notify();
    }

    fn start_hover_render(&mut self, cx: &mut Context<Self>) {
        let Some((_, id, settings)) = self.hover.target else { return };
        if self.hover.image.as_ref().is_some_and(|(i, s, _)| (*i, *s) == (id, settings)) || !self.catalog.contains(id) {
            return;
        }
        // The thumbnail's pixels are plenty for the Navigator and develop in a few milliseconds.
        let source = match (self.thumbs.get(&id), &self.preview) {
            (Some(thumb), _) => thumb.source.clone(),
            (None, Preview { photo: Some(photo), prepared: Some(prepared), .. }) if *photo == id => {
                prepared.source.clone()
            }
            _ => return,
        };
        let white = self.catalog.photo(id).white();
        let generation = self.generation;
        self.hover.running = true;
        let job = cx.background_executor().spawn(async move { develop(&Prepared::new(source), &settings, white) });
        self.hover.task = Some(cx.spawn(async move |this, cx| {
            let developed = job.await;
            this.update(cx, |this, cx| {
                this.hover.running = false;
                if generation != this.generation {
                    return; // From a catalog that has since been closed.
                }
                if let Some((.., old)) = this.hover.image.replace((id, settings, render_image(developed))) {
                    cx.drop_image(old, None);
                }
                // The pointer has moved on since.
                if this.hover.target.is_some_and(|(_, i, s)| (i, s) != (id, settings)) {
                    this.start_hover_render(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Stop previewing (the list under the pointer is about to change).
    pub(crate) fn hover_reset(&mut self) {
        self.hover.target = None;
    }

    /// The image the Navigator shows instead of the photo while a step or snapshot is hovered.
    pub fn navigator_preview(&self) -> Option<Arc<RenderImage>> {
        let (_, id, settings) = self.hover.target?;
        match &self.hover.image {
            Some((i, s, image)) if id == self.selected && (*i, *s) == (id, settings) => Some(image.clone()),
            _ => None,
        }
    }

    /// Forget the hover preview (the catalog is closing).
    pub fn clear_hover_preview(&mut self, cx: &mut Context<Self>) {
        if let Some((.., image)) = self.hover.image.take() {
            cx.drop_image(image, None);
        }
        self.hover = HoverPreview::default();
    }

    // ---------------------------------------------------------------- snapshots and history

    /// Change the selected photo's snapshots or history list (not its settings) and save.
    fn change_lists(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut crate::catalog::Photo)) {
        f(self.photo_mut());
        self.hover.target = None;
        self.save_now(cx);
        cx.notify();
    }

    /// ⌘N: save the current settings as a snapshot, after asking for a name.
    pub fn new_snapshot(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        let name = format!("Untitled {}", chrono::Local::now().format("%b %-d, %H:%M"));
        self.open_history_dialog(Ask::NewSnapshot(self.photo().settings), name, cx);
    }

    /// A snapshot of how the photo was at history step `index`.
    fn snapshot_from_step(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(step) = self.photo().history.get(index) else { return };
        let name = format!("{} {}", step.label, step.value).trim().to_string();
        self.open_history_dialog(Ask::NewSnapshot(step.settings), name, cx);
    }

    pub fn apply_snapshot(&mut self, index: usize, cx: &mut Context<Self>) {
        self.edit(cx, |photo| photo.apply_snapshot(index));
    }

    fn dialog_title(&self, ask: Ask) -> String {
        match ask {
            Ask::NewSnapshot(_) => "New snapshot".into(),
            Ask::NewFilterPreset => "Save filter preset".into(),
            Ask::RenameSnapshot(_) => "Rename snapshot".into(),
            Ask::ClearHistory => "Clear history".into(),
            Ask::AutoStack => "Auto-Stack by Capture Time".into(),
            Ask::MoveMapPin => "Move photos".into(),
            Ask::SuggestMapLocations => "Suggested locations".into(),
            Ask::SaveMapPlace => "Save place".into(),
            Ask::EventGap => "Event gap".into(),
            Ask::RenameEvent(_) => "Rename event".into(),
            Ask::NewKeyword => "New keyword".into(),
            Ask::RenameKeyword => "Rename or move keyword".into(),
            Ask::KeywordSynonyms => "Edit keyword synonyms".into(),
            Ask::SaveKeywordSet => "Save keyword set".into(),
            Ask::NameCollection | Ask::DeleteCollection => self.collection_dialog_title(),
            Ask::NameFolder | Ask::ConfirmFolder => self.folder_dialog_title(),
        }
    }

    /// Ask for a collection's name, or whether to delete one (`text` is the name to start
    /// from, or what deleting will do).
    pub(crate) fn ask_about_collection(&mut self, delete: bool, text: String, cx: &mut Context<Self>) {
        self.open_history_dialog(if delete { Ask::DeleteCollection } else { Ask::NameCollection }, text, cx);
    }

    /// Ask for a folder's name, or whether to go ahead with what Synchronize found (`text`
    /// is the name to start from, or what will happen).
    pub(crate) fn ask_about_folder(&mut self, confirm: bool, text: String, cx: &mut Context<Self>) {
        self.open_history_dialog(if confirm { Ask::ConfirmFolder } else { Ask::NameFolder }, text, cx);
    }

    /// Ask what to call the current Library filter as a preset.
    pub(crate) fn ask_filter_preset_name(&mut self, cx: &mut Context<Self>) {
        self.open_history_dialog(Ask::NewFilterPreset, "My filter".into(), cx);
    }

    pub fn confirm_clear_history(&mut self, cx: &mut Context<Self>) {
        if self.has_photos() && self.photo().history.len() > 1 {
            self.open_history_dialog(Ask::ClearHistory, String::new(), cx);
        }
    }

    pub(crate) fn open_history_dialog(&mut self, ask: Ask, name: String, cx: &mut Context<Self>) {
        self.open_history_prompt(ask, name, None, cx);
    }

    pub(crate) fn ask_stack_section(&mut self, label: String, photos: Vec<PhotoId>, cx: &mut Context<Self>) {
        let section = StackSection { generation: self.generation, photos };
        self.open_history_prompt(Ask::AutoStack, "2".into(), Some((section, label)), cx);
    }

    fn open_history_prompt(&mut self, ask: Ask, name: String, section: Option<(StackSection, String)>, cx: &mut Context<Self>) {
        if self.history_dialog.is_some() {
            return;
        }
        let app = cx.entity().downgrade();
        // A question says what it will do; for a collection, the caller passes that as `name`.
        let note = match ask {
            Ask::ClearHistory => "Every history step of this photo is forgotten. The photo keeps its current settings \
                                  and its snapshots. This can't be undone."
                .to_string(),
            Ask::DeleteCollection | Ask::ConfirmFolder | Ask::MoveMapPin | Ask::SuggestMapLocations => name.clone(),
            Ask::SaveMapPlace => "Enter a name and radius in km. Add a third value of private to strip GPS and place names on export.".into(),
            Ask::EventGap => "A longer gap starts a new event. Enter a whole number of minutes. Edited events keep their photos.".into(),
            Ask::AutoStack => section.as_ref().map_or_else(String::new, |(_, label)| format!("Group the matching photos in {label}.")),
            _ => String::new(),
        };
        let title = self.dialog_title(ask);
        let panel = cx.new(|cx| {
            let name = (!ask.confirms()).then(|| {
                cx.new(|cx| {
                    let label = match ask {
                        Ask::NewFilterPreset => "Preset name",
                        Ask::AutoStack => "Maximum gap in seconds",
                        Ask::SaveMapPlace => "Name, radius km, private (optional)",
                        Ask::EventGap => "Maximum gap in minutes",
                        Ask::RenameEvent(_) => "Event name",
                        Ask::NewKeyword | Ask::RenameKeyword => "Keyword path (separate levels with |)",
                        Ask::KeywordSynonyms => "Synonyms (separate with commas)",
                        Ask::SaveKeywordSet => "Set name",
                        Ask::NameCollection | Ask::NameFolder => "Name",
                        _ => "Snapshot name",
                    };
                    let mut field = TextField::new(cx).with_label(label).with_placeholder(label);
                    field.set_value(name, cx);
                    // Typing replaces the suggested name.
                    field.select_all();
                    field
                })
            });
            let subscription =
                name.as_ref().map(|field| cx.subscribe(field, |_, _, _: &text_field::InputChanged, cx| cx.notify()));
            HistoryPanel { app, ask, name, note, stack_section: section.map(|(scope, _)| scope), focus: cx.focus_handle(), _subscription: subscription }
        });
        let mut stops: Vec<_> = panel.read(cx).name.iter().map(|field| field.read(cx).focus_handle(cx)).collect();
        if stops.is_empty() {
            stops.push(panel.read(cx).focus.clone());
        }
        let focus = self.focus.clone();
        let dialog = cx
            .new(|_| Dialog::with_content(title, move || panel.clone()).focus_stops(stops).return_focus_to(&focus));
        let subscription = cx.subscribe(&dialog, |this, _, e: &OpenChanged, cx| {
            if !e.0 {
                this.history_dialog = None;
                cx.notify();
            }
        });
        self.history_dialog = Some((dialog, subscription));
        cx.notify();
    }

    pub fn close_history_dialog(&mut self, cx: &mut Context<Self>) {
        self.history_dialog = None;
        cx.notify();
    }

    fn finish_history_dialog(&mut self, ask: Ask, name: String, section: Option<&StackSection>, cx: &mut Context<Self>) {
        self.close_history_dialog(cx);
        match ask {
            Ask::NewFilterPreset => self.save_filter_preset(&name, cx),
            Ask::AutoStack => {
                if section.is_none_or(|scope| scope.generation == self.generation) {
                    self.stack_automatically(&name, section.map(|scope| scope.photos.as_slice()), cx);
                }
            }
            Ask::MoveMapPin => self.confirm_move_pin(cx),
            Ask::SuggestMapLocations => self.confirm_map_suggestions(cx),
            Ask::SaveMapPlace => self.finish_map_place(&name, cx),
            Ask::EventGap => {
                if let Ok(minutes) = name.parse::<u32>() {
                    self.set_timeline_event_gap(minutes, cx);
                }
            }
            Ask::RenameEvent(id) => self.rename_timeline_event(id, name, cx),
            Ask::NewKeyword | Ask::RenameKeyword | Ask::KeywordSynonyms | Ask::SaveKeywordSet => {
                self.finish_keyword_dialog(ask, name, cx);
            }
            Ask::NameCollection => self.finish_collection_name(&name, cx),
            Ask::DeleteCollection => self.finish_collection_delete(cx),
            Ask::NameFolder => self.finish_folder_name(&name, cx),
            Ask::ConfirmFolder => self.finish_folder_confirm(cx),
            Ask::NewSnapshot(settings) => self.change_lists(cx, |photo| {
                photo.add_snapshot(name, settings);
            }),
            Ask::RenameSnapshot(index) => self.change_lists(cx, |photo| {
                photo.rename_snapshot(index, name);
            }),
            Ask::ClearHistory => {
                let today = today();
                self.change_lists(cx, |photo| photo.clear_history(today));
                self.show_notice("History cleared", cx);
            }
        }
    }

    // ---------------------------------------------------------------- context menus

    pub(crate) fn open_menu(
        &mut self,
        target: MenuTarget,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = match &target {
            MenuTarget::BeforeAfter => self.comparison_items(),
            MenuTarget::DevelopScope => self.scope_items(),
            MenuTarget::Step(index) => vec![
                MenuItem::new("snapshot", "Create snapshot…"),
                MenuItem::new("clear-above", "Clear history above this step").disabled(*index == 0),
            ],
            MenuTarget::Snapshot(index) => {
                let photo = self.photo();
                let same = photo.snapshots.get(*index).is_some_and(|s| s.settings == photo.settings);
                vec![
                    MenuItem::new("rename", "Rename…"),
                    MenuItem::new("update", "Update with current settings").disabled(same),
                    MenuItem::new("delete", "Delete"),
                ]
            }
            MenuTarget::Preset(id) => self.preset_menu(id),
            MenuTarget::Photo(id) => self.photo_menu(*id),
            MenuTarget::Keywords(path) => self.keyword_menu(path.as_deref()),
            MenuTarget::MetadataPresets => self.metadata_presets_menu(),
            MenuTarget::AlbumCaption => self.album_caption_menu(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            MenuTarget::AlbumEncoding => self.album_encoding_menu(),
            MenuTarget::Map => self.map_menu(),
            MenuTarget::SavedPlace(index) => self.map_saved_place_menu(*index),
            MenuTarget::TimelineHeader { id, at } => self.timeline_header_menu(id, *at),
            MenuTarget::Collection(id) => self.collection_menu(id),
            MenuTarget::NewCollection(_) => crate::collections::new_collection_items(),
            MenuTarget::Folder(id) => self.folder_menu(id),
            MenuTarget::WorkspaceSection(side, section) => self.workspace_section_items(*side, *section),
            MenuTarget::PresetFolder(_) => {
                vec![MenuItem::new("rename-group", "Rename group…"), MenuItem::new("delete-group", "Delete group…")]
            }
        };
        if items.is_empty() {
            return;
        }
        self.hover.target = None;
        let focus = self.focus.clone();
        let menu = cx.new(|cx| {
            let mut menu = ContextMenu::new(items).anchor_at(position).return_focus_to(&focus);
            menu.set_open(true, cx);
            menu
        });
        let chosen =
            cx.subscribe(&menu, move |this, _, e: &ItemSelected, cx| this.menu_chosen(target.clone(), &e.0, cx));
        let closed = cx.subscribe_in(&menu, window, |this, _, e: &context_menu::OpenChanged, window, cx| {
            if !e.0 {
                this.context_menu = None;
                // The menu hands the focus back when it next draws, but it is gone by then:
                // without this the keyboard goes nowhere until the next click. (A dialog the
                // chosen item opened takes the focus for itself as it appears.)
                window.focus(&this.focus, cx);
                cx.notify();
            }
        });
        // Its focus handle exists once it has rendered; arrow keys and Escape need it focused.
        let opened = menu.clone();
        window.on_next_frame(move |window, cx| {
            let handle = opened.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        });
        self.context_menu = Some(MenuState { menu, _subscriptions: [chosen, closed] });
        cx.notify();
    }

    fn menu_chosen(&mut self, target: MenuTarget, item: &str, cx: &mut Context<Self>) {
        match (target, item) {
            (MenuTarget::AlbumCaption, item) => self.album_caption_menu_chosen(item, cx),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            (MenuTarget::AlbumEncoding, item) => self.album_encoding_menu_chosen(item, cx),
            (MenuTarget::Keywords(path), item) => self.keyword_menu_chosen(path, item, cx),
            (MenuTarget::MetadataPresets, item) => self.metadata_presets_chosen(item, cx),
            (MenuTarget::Map, item) => self.map_menu_action(item, cx),
            (MenuTarget::SavedPlace(index), item) => self.saved_place_action(index, item, cx),
            (MenuTarget::TimelineHeader { id, at }, item) => self.timeline_header_action(&id, at, item, cx),
            (MenuTarget::BeforeAfter, item) => self.choose_comparison(item, cx),
            (MenuTarget::DevelopScope, item) => self.choose_scope(item, cx),
            (MenuTarget::Step(index), "snapshot") => self.snapshot_from_step(index, cx),
            (MenuTarget::Step(index), "clear-above") => {
                let before = self.photo().settings;
                self.change_lists(cx, |photo| photo.clear_history_above(index));
                // From one of the cleared steps the photo moves to the newest one left.
                if self.photo().settings != before {
                    self.sync_controls(cx);
                    self.request_develop(cx);
                }
            }
            (MenuTarget::Snapshot(index), "rename") => {
                let Some(name) = self.photo().snapshots.get(index).map(|s| s.name.clone()) else { return };
                self.open_history_dialog(Ask::RenameSnapshot(index), name, cx);
            }
            (MenuTarget::Snapshot(index), "update") => {
                self.change_lists(cx, |photo| photo.update_snapshot(index));
                self.show_notice("Snapshot updated with the current settings", cx);
            }
            (MenuTarget::Snapshot(index), "delete") => {
                let mut removed = None;
                self.change_lists(cx, |photo| removed = photo.remove_snapshot(index));
                if let Some(snapshot) = removed {
                    self.show_notice(format!("Deleted snapshot “{}”", snapshot.name), cx);
                }
            }
            (MenuTarget::Preset(id), item) => self.preset_menu_chosen(&id, item, cx),
            (MenuTarget::Photo(id), item) => self.photo_menu_chosen(id, item, cx),
            (MenuTarget::Collection(id), item) => self.collection_menu_chosen(&id, item, cx),
            (MenuTarget::NewCollection(parent), item) => self.create_collection_of_kind(item, parent, cx),
            (MenuTarget::Folder(id), item) => self.folder_menu_chosen(&id, item, cx),
            (MenuTarget::WorkspaceSection(side, section), item) => {
                self.workspace_section_chosen(side, section, item, cx);
            }
            (MenuTarget::PresetFolder(name), item) => self.preset_folder_menu_chosen(&name, item, cx),
            _ => {}
        }
    }

    // ---------------------------------------------------------------- panels

    pub fn render_snapshots(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let photo = self.photo();
        let current = photo.settings;
        let snapshots: Vec<(String, Settings)> = photo.snapshots.iter().map(|s| (s.name.clone(), s.settings)).collect();
        let empty = snapshots.is_empty();
        let rows = snapshots.into_iter().enumerate().map(|(i, (name, settings))| {
            let active = settings == current;
            let source = HoverSource::Snapshot(i);
            help::on(list_row(format!("snapshot-{i}"), active, cx), &name, "Apply this saved version as a new history step.", "Click to apply · Right-click for more actions")
                .debug_selector(|| format!("snapshot-{i}"))
                .flex_none()
                .child(div().truncate().child(name))
                .when(active, |e| e.child(icon(Icon::Check, layout::ICON_SMALL, p.text)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus, cx);
                    this.apply_snapshot(i, cx)
                }))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered { this.hover(source, settings, cx) } else { this.unhover(Some(source), cx) }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                        this.open_menu(MenuTarget::Snapshot(i), e.position, window, cx)
                    }),
                )
        });
        let rows: Vec<_> = rows.collect();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .p(px(t.spacing.small))
            .border_b_1()
            .border_color(p.border)
            .child(
                workspace_header(Side::DevelopLeft, Section::Snapshots, section_title("Snapshots", cx).h(px(t.controls.small)).px(px(t.spacing.xsmall)).child(Tooltip::new(
                    help::text("New snapshot", "Save the current settings as a named version.", Command::NewSnapshot.label(cx)),
                    IconButton::new("New snapshot", icon(Icon::Plus, layout::ICON, p.text_muted))
                        .id(ui::id("new-snapshot"))
                        .variant(IconVariant::Ghost)
                        .size(IconSize::Small)
                        .on_click(cx.listener(|this, _, _, cx| this.new_snapshot(cx))),
                ).id(ui::id("new-snapshot-tip"))), cx),
            )
            .when(empty, |e| {
                e.child(
                    div()
                        .px(px(t.spacing.small))
                        .pb(px(t.spacing.xsmall))
                        .text_size(px(t.typography.caption))
                        .text_color(p.text_muted)
                        .child("Save the current settings with +"),
                )
            })
            .when(!empty, |e| {
                e.child(
                    div()
                        .id("snapshots")
                        .max_h(px(SNAPSHOT_ROWS * (t.controls.small + 2.0)))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            if !hovered {
                                this.unhover(None, cx);
                            }
                        }))
                        .children(rows),
                )
            })
    }

    pub fn render_history(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let steps = self.photo().history.len();
        // Only the steps on screen are built, so a long history costs nothing to show.
        let list = uniform_list(
            "history-steps",
            steps,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let p = palette(cx);
                let photo = this.photo();
                let cursor = photo.history_cursor;
                let rows: Vec<_> = range
                    .filter_map(|i| photo.history.get(i).map(|h| (i, h.label.clone(), h.value.clone(), h.settings)))
                    .collect();
                rows.into_iter()
                    .map(|(i, label, value, settings)| {
                        let current = i == cursor;
                        let source = HoverSource::Step(i);
                        // The gap between rows is part of each row: the list needs one height.
                        div().w_full().pb(px(2.0)).child(
                            help::on(list_row(format!("history-{i}"), current, cx), &label, "Restore the photo to this edit.", "Click to restore · Right-click for more actions")
                                .debug_selector(|| format!("history-{i}"))
                                .text_color(if current { p.text } else { p.text_muted })
                                .child(div().truncate().child(label))
                                .child(numeric(value, cx))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus, cx);
                                    this.revert_history(i, cx)
                                }))
                                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                    if *hovered {
                                        this.hover(source, settings, cx)
                                    } else {
                                        this.unhover(Some(source), cx)
                                    }
                                }))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                                        this.open_menu(MenuTarget::Step(i), e.position, window, cx)
                                    }),
                                ),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.history_scroll)
        .size_full();
        div()
            .flex_1()
            // Room for a few steps however long the lists above are.
            .min_h(px(5.0 * t.controls.small))
            .flex()
            .flex_col()
            .p(px(t.spacing.small))
            .pb(px(0.0))
            .child(
                workspace_header(Side::DevelopLeft, Section::History, section_title("History", cx).h(px(t.controls.small)).px(px(t.spacing.xsmall)).child(
                    div().flex().items_center().gap(px(t.spacing.small)).child(numeric(steps.to_string(), cx)).child(
                        Tooltip::new(
                            "Clear history",
                            IconButton::new("Clear history", icon(Icon::X, layout::ICON, p.text_muted))
                                .id(ui::id("clear-history"))
                                .variant(IconVariant::Ghost)
                                .size(IconSize::Small)
                                .disabled(steps < 2)
                                .on_click(cx.listener(|this, _, _, cx| this.confirm_clear_history(cx))),
                        )
                        .id(ui::id("clear-history-tip")),
                    ),
                ), cx),
            )
            .when(cfg!(any(target_os = "macos", target_os = "linux")), |panel| {
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                let panel = panel.child(
                    div().debug_selector(|| "develop-default-from-photo".into()).child(
                    mkit::button::Button::new("Set Default from This Photo…")
                        .id(ui::id("develop-default-from-photo"))
                        .variant(mkit::button::Variant::Ghost)
                        .size(mkit::button::Size::Small)
                        .on_click(cx.listener(|this, _, _, cx| this.set_default_from_photo(cx))),
                ));
                panel
            })
            .child(
                div()
                    .id("history")
                    .flex_1()
                    .min_h(px(0.0))
                    .pb(px(t.spacing.small))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !hovered {
                            this.unhover(None, cx);
                        }
                    }))
                    .child(list),
            )
    }
}
