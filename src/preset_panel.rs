//! Develop's Presets panel (L14): groups of presets, the person's own among them.
//!
//! - **+** (⌘⇧N) saves the current settings as a preset, with a choice of which setting groups
//!   it holds and which group it's listed under.
//! - Click a preset to apply it (as an undoable step), hover to see it in the Navigator. While
//!   the preset is the photo's latest step, **Amount** turns its effect down or up.
//! - Right-click a preset for favourites, rename, update with the current settings, move to
//!   another group, export as a Lightroom `.xmp` preset, or delete. Right-click one of your
//!   groups to rename or delete it.
//! - The import button reads Lightroom `.xmp` and `.lrtemplate` presets, as does dropping them on the window or
//!   opening them with Laika. What a preset uses that Laika doesn't have yet is
//!   reported and left out.

use crate::develop_help::{ControlHelp, SLIDER};
use std::path::{Path, PathBuf};

use gpui_pre::{
    AnyElement, AppContext, Context, Entity, Focusable, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    PathPromptOptions, Render, Subscription, WeakEntity, Window, div, prelude::*, px,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::checkbox::{self, Checkbox};
use mkit::context_menu::MenuItem;
use mkit::dialog::{Dialog, OpenChanged};
use mkit::icon_button::{IconButton, Size as IconSize, Variant as IconVariant};
use mkit::select::{self, OptionItem, Select};
use mkit::text_field::{self, TextField};
use mkit::tooltip::Tooltip;

use crate::shortcuts::Command;
use crate::workspace::{Section, Side, workspace_header};
use crate::app::Laika;
use crate::assets::Icon;
use crate::history::{HoverSource, MenuTarget};
use crate::host;
use crate::imaging::Settings;
use crate::presets::{
    self, DevelopPreset, FAVOURITES, Imported, LegacyPreset, PRESET_GROUPS, USER_FOLDER, amount_label, amount_of_label, history_key,
    preset_of_key, presets_path,
};
use crate::sync_settings::Group;
use crate::ui::{self, MONO, group_label, icon, layout, list_row, numeric, palette, section_title, theme};

/// The Presets list scrolls past this height. In a short window it gives way sooner, so
/// History keeps its room.
const LIST_HEIGHT: f32 = 320.0;
/// The Select value standing for "make a new group".
const NEW_GROUP: &str = "\u{1}new-group";

/// The preset that made the photo's current history step, with what's needed to change its
/// Amount.
pub struct Applied {
    pub preset: DevelopPreset,
    /// The photo's settings before the preset.
    pub base: Settings,
    pub amount: f32,
    key: String,
    label: String,
}

#[derive(Clone, PartialEq)]
enum Ask {
    New,
    Rename(String),
    RenameFolder(String),
    /// Move this preset to a group to be named.
    MoveToNewFolder(String),
    /// Delete this group and its presets.
    DeleteFolder(String, usize),
}

struct Answer {
    name: String,
    folder: String,
    groups: Vec<Group>,
    adaptive_masks: Vec<crate::imaging::masks::Mask>,
}

/// The content of the preset dialogs.
pub struct PresetPanel {
    app: WeakEntity<Laika>,
    ask: Ask,
    name: Option<Entity<TextField>>,
    folder: Option<Entity<Select>>,
    new_folder: Option<Entity<TextField>>,
    boxes: Vec<(Group, Entity<Checkbox>)>,
    adaptive: Vec<(crate::imaging::masks::Mask, Entity<Checkbox>)>,
    skipped_masks: usize,
    _subscriptions: Vec<Subscription>,
}

impl PresetPanel {
    fn making_group(&self, cx: &gpui_pre::App) -> bool {
        self.folder.as_ref().is_some_and(|f| f.read(cx).value() == Some(NEW_GROUP))
    }

    fn answer(&self, cx: &gpui_pre::App) -> Option<Answer> {
        let text = |f: &Option<Entity<TextField>>| f.as_ref().map(|f| f.read(cx).text().trim().to_string());
        let name = text(&self.name).unwrap_or_default();
        let folder = if self.making_group(cx) {
            text(&self.new_folder).unwrap_or_default()
        } else {
            self.folder.as_ref().and_then(|f| f.read(cx).value().map(str::to_string)).unwrap_or_default()
        };
        let groups: Vec<Group> = self.boxes.iter().filter(|(_, b)| b.read(cx).is_checked()).map(|(g, _)| *g).collect();
        let adaptive_masks: Vec<_> = self.adaptive.iter()
            .filter(|(_, checkbox)| checkbox.read(cx).is_checked()).map(|(mask, _)| mask.clone()).collect();
        let complete = match self.ask {
            Ask::New => !name.is_empty() && !folder.is_empty() && (!groups.is_empty() || !adaptive_masks.is_empty()),
            Ask::DeleteFolder(..) => true,
            _ => !name.is_empty(),
        };
        complete.then_some(Answer { name, folder, groups, adaptive_masks })
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(answer) = self.answer(cx) else { return };
        let ask = self.ask.clone();
        self.app.update(cx, |app, cx| app.finish_preset_dialog(ask, answer, cx)).ok();
    }
}

impl Render for PresetPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let t = theme(cx);
        let (action, variant) = match &self.ask {
            Ask::New => ("Create", ButtonVariant::Default),
            Ask::Rename(_) | Ask::RenameFolder(_) => ("Rename", ButtonVariant::Default),
            Ask::MoveToNewFolder(_) => ("Move", ButtonVariant::Default),
            Ask::DeleteFolder(..) => ("Delete group", ButtonVariant::Destructive),
        };
        let ready = self.answer(cx).is_some();
        let making_group = self.making_group(cx);
        let caption = |text: &str| div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(text.to_string());
        div()
            .w(px(420.0))
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            .text_color(p.text)
            .on_key_down(cx.listener(|panel, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "enter" {
                    panel.confirm(cx);
                }
            }))
            .when_some(self.name.clone(), |e, field| e.child(field))
            .when_some(self.folder.clone(), |e, select| {
                e.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(t.spacing.xsmall))
                        .child(caption("Group"))
                        .child(select)
                        .when_some(self.new_folder.clone().filter(|_| making_group), |e, field| e.child(field)),
                )
            })
            .when(!self.boxes.is_empty(), |e| {
                e.child(
                    div().id("preset-settings-scroll").max_h(px(400.0)).overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(t.spacing.small))
                        .child(caption("Settings to save"))
                        .children(self.boxes.iter().map(|(_, b)| b.clone()))
                        .when(!self.adaptive.is_empty(), |settings| settings
                            .child(caption("Adaptive masks · find the region on each photo"))
                            .children(self.adaptive.iter().map(|(_, checkbox)| checkbox.clone())))
                        .when(self.skipped_masks > 0, |settings| settings.child(caption(&format!(
                            "{} masks omitted. Adaptive presets can carry one Subject, Background or Sky component per mask. Inverted and combined masks are omitted.",
                            self.skipped_masks
                        )))),
                )
            })
            .when_some(
                match &self.ask {
                    Ask::DeleteFolder(name, count) => Some(format!(
                        "The group “{name}” and the {count} preset{} in it are deleted. Photos they were applied to \
                         keep their settings. This can't be undone.",
                        if *count == 1 { "" } else { "s" }
                    )),
                    _ => None,
                },
                |e, text| e.child(div().text_color(p.text_muted).child(text)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(t.spacing.small))
                    .child(
                        Button::new("Cancel")
                            .id(ui::id("preset-dialog-cancel"))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|panel, _, _, cx| {
                                panel.app.update(cx, |app, cx| app.close_preset_dialog(cx)).ok();
                            })),
                    )
                    .child(
                        Button::new(action)
                            .id(ui::id("preset-dialog-confirm"))
                            .variant(variant)
                            .size(ButtonSize::Small)
                            .disabled(!ready)
                            .on_click(cx.listener(|panel, _, _, cx| panel.confirm(cx))),
                    ),
            )
    }
}

/// Whether a dropped or opened file is a Lightroom preset (a RAW's sidecar isn't).
pub fn is_preset_file(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("lrtemplate")
            || extension.eq_ignore_ascii_case("xmp")
                && std::fs::read_to_string(path).is_ok_and(|text| text.contains("crs:PresetType"))
    })
}

impl Laika {
    // ---------------------------------------------------------------- applying

    pub fn apply_preset(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(preset) = self.presets.get(id) else {
            // Quick develop's "Default settings".
            let count = self.edit_all("apply preset", cx, |photo| {
                photo.settings = Settings::default();
                let key = format!("preset-default-{}", photo.history.len());
                photo.record(key, "Preset: Default settings", "");
            });
            return self.notice_batch(count, |n| format!("Default settings applied to {n} photos"), cx);
        };
        let label = format!("Preset: {}", preset.name);
        let adaptive = !preset.adaptive_masks.is_empty();
        let targets = if adaptive && self.auto_sync { self.selected_photos() } else { self.targets() };
        let count = self.edit_photos(&targets, "apply preset", cx, |photo| {
            photo.settings = preset.apply(&photo.settings, photo.as_shot);
            photo.record(history_key(&preset.id, photo.history.len()), label.clone(), "");
        });
        if adaptive {
            self.update_masks(targets, cx);
        }
        self.notice_batch(count, |n| format!("{label} applied to {n} photos"), cx);
    }

    /// The preset behind the photo's current history step, if that's what the step is.
    pub fn applied_preset(&self) -> Option<Applied> {
        if !self.has_photos() {
            return None;
        }
        let photo = self.photo();
        let step = photo.history.get(photo.history_cursor)?;
        let preset = self.presets.get(preset_of_key(&step.key)?)?;
        let base = photo.history.get(photo.history_cursor + 1)?.settings;
        Some(Applied { preset, base, amount: amount_of_label(&step.value), key: step.key.clone(), label: step.label.clone() })
    }

    /// Turn the applied preset's effect to `amount` (1 is as saved). The step stays one step.
    pub fn set_preset_amount(&mut self, amount: f32, cx: &mut Context<Self>) {
        let Some(applied) = self.applied_preset() else { return };
        // The control and History both store whole percentages.
        let amount = (amount * 100.0).round() / 100.0;
        let as_shot = self.photo().as_shot;
        let settings = applied.preset.apply_amount(&applied.base, as_shot, amount);
        let photo = self.photo_mut();
        photo.settings = settings;
        photo.record(applied.key, applied.label, amount_label(amount));
        if !applied.preset.adaptive_masks.is_empty() && amount > 0.0 {
            self.update_masks(vec![self.selected], cx);
        }
        self.sync_controls(cx);
        self.request_develop(cx);
        cx.notify();
    }

    /// Show the applied preset's Amount on the slider.
    pub fn sync_preset_amount(&mut self, cx: &mut Context<Self>) {
        let value = self.applied_preset().map_or(100.0, |a| (a.amount * 100.0).round() as f64);
        self.preset_amount.update(cx, |s, cx| {
            if s.value() != value {
                s.set_value(value, cx)
            }
        });
        self.quick.sync_amount(value, cx);
    }

    // ---------------------------------------------------------------- the store

    /// Write the presets file and bring the lists that show presets up to date.
    pub(crate) fn save_presets(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.presets.save(&presets_path()) {
            self.show_notice(format!("Couldn't save presets: {e}"), cx);
        }
        self.refresh_preset_controls(cx);
    }

    pub(crate) fn refresh_preset_controls(&mut self, cx: &mut Context<Self>) {
        self.hover_reset();
        self.rebuild_quick_preset(cx);
        self.quick.refresh_presets(&self.presets, cx);
        cx.notify();
    }

    /// The presets as a Select lists them (quick develop, import).
    pub fn preset_options(&self) -> Vec<(String, String)> {
        self.presets.all().into_iter().map(|p| (p.id, p.name)).collect()
    }

    fn rebuild_quick_preset(&mut self, cx: &mut Context<Self>) {
        let mut options = vec![OptionItem::new("default", "Default settings")];
        options.extend(self.preset_options().into_iter().map(|(id, name)| OptionItem::new(id, name)));
        let select = cx.new(|_| Select::controlled("Preset", options, Some("default".into())));
        self.quick_preset_subscription =
            Some(cx.subscribe(&select, |this, select, e: &select::ValueChanged, cx| {
                let id = e.0.clone().unwrap_or_default();
                this.apply_preset(&id, cx);
                select.update(cx, |s, cx| s.set_value(Some(id), cx));
            }));
        self.quick_preset = select;
    }

    // ---------------------------------------------------------------- dialogs

    /// ⌘⇧N: save the current settings as a preset.
    pub fn new_preset(&mut self, cx: &mut Context<Self>) {
        if self.has_photos() {
            self.open_preset_dialog(Ask::New, String::new(), cx);
        }
    }

    fn open_preset_dialog(&mut self, ask: Ask, name: String, cx: &mut Context<Self>) {
        if self.preset_dialog.is_some() {
            return;
        }
        let app = cx.entity().downgrade();
        let folders = if self.presets.folders.is_empty() { vec![USER_FOLDER.to_string()] } else { self.presets.folders.clone() };
        let ticked = self.presets.last_groups.clone().unwrap_or_else(|| PRESET_GROUPS.to_vec());
        let (templates, skipped_masks) = if ask == Ask::New {
            let masks = self.photo().settings.masks.get();
            let templates: Vec<_> = masks.masks.iter().filter_map(DevelopPreset::adaptive_template).collect();
            let skipped = masks.masks.len() - templates.len();
            (templates, skipped)
        } else {
            (Vec::new(), 0)
        };
        let panel = cx.new(|cx| {
            let mut subscriptions = Vec::new();
            let name = (!matches!(ask, Ask::DeleteFolder(..))).then(|| {
                let placeholder = match ask {
                    Ask::New | Ask::Rename(_) => "Preset name",
                    _ => "Group name",
                };
                cx.new(|cx| {
                    let mut field = TextField::new(cx).with_label(placeholder).with_placeholder(placeholder);
                    field.set_value(name, cx);
                    field.select_all();
                    field
                })
            });
            let (folder, new_folder, boxes) = if ask == Ask::New {
                let mut options: Vec<OptionItem> = folders.iter().map(|f| OptionItem::new(f.clone(), f.clone())).collect();
                options.push(OptionItem::new(NEW_GROUP, "New group…"));
                let folder = cx.new(|_| Select::new("Group", options, folders.first().cloned()));
                let new_folder = cx.new(|cx| TextField::new(cx).with_label("New group").with_placeholder("New group name"));
                let boxes: Vec<(Group, Entity<Checkbox>)> = PRESET_GROUPS
                    .into_iter()
                    .map(|g| (g, cx.new(|_| Checkbox::new(g.label(), ticked.contains(&g)))))
                    .collect();
                subscriptions.push(cx.subscribe(&folder, |_, _, _: &select::ValueChanged, cx| cx.notify()));
                subscriptions.push(cx.subscribe(&new_folder, |_, _, _: &text_field::InputChanged, cx| cx.notify()));
                for (_, b) in &boxes {
                    subscriptions.push(cx.subscribe(b, |_, _, _: &checkbox::ChangeRequested, cx| cx.notify()));
                }
                (Some(folder), Some(new_folder), boxes)
            } else {
                (None, None, Vec::new())
            };
            if let Some(field) = &name {
                subscriptions.push(cx.subscribe(field, |_, _, _: &text_field::InputChanged, cx| cx.notify()));
            }
            let adaptive = templates.into_iter().map(|mask| {
                let label = format!("{} · {} · {}%", mask.name, mask.components[0].shape.label(), mask.adjust.amount());
                let checkbox = cx.new(|_| Checkbox::new(label, false));
                subscriptions.push(cx.subscribe(&checkbox, |_, _, _: &checkbox::ChangeRequested, cx| cx.notify()));
                (mask, checkbox)
            }).collect();
            PresetPanel { app, ask: ask.clone(), name, folder, new_folder, boxes, adaptive, skipped_masks, _subscriptions: subscriptions }
        });
        let title = match &ask {
            Ask::New => "New preset",
            Ask::Rename(_) => "Rename preset",
            Ask::RenameFolder(_) => "Rename group",
            Ask::MoveToNewFolder(_) => "Move to a new group",
            Ask::DeleteFolder(..) => "Delete group",
        };
        let stops: Vec<_> = panel.read(cx).name.iter().map(|field| field.read(cx).focus_handle(cx)).collect();
        let focus = self.focus.clone();
        let dialog = cx
            .new(|_| Dialog::with_content(title, move || panel.clone()).focus_stops(stops).return_focus_to(&focus));
        let subscription = cx.subscribe(&dialog, |this, _, e: &OpenChanged, cx| {
            if !e.0 {
                this.preset_dialog = None;
                cx.notify();
            }
        });
        self.preset_dialog = Some((dialog, subscription));
        cx.notify();
    }

    pub fn close_preset_dialog(&mut self, cx: &mut Context<Self>) {
        self.preset_dialog = None;
        cx.notify();
    }

    fn finish_preset_dialog(&mut self, ask: Ask, answer: Answer, cx: &mut Context<Self>) {
        self.close_preset_dialog(cx);
        match ask {
            Ask::New => {
                let photo = self.photo();
                let mut preset = DevelopPreset::capture(&answer.name, &answer.folder, &photo.settings, photo.as_shot, &answer.groups);
                preset.adaptive_masks = answer.adaptive_masks;
                self.presets.last_groups = Some(answer.groups);
                let id = self.presets.add(preset);
                let folder = self.presets.get(&id).map(|p| p.folder).unwrap_or_default();
                self.presets.collapsed.remove(&folder);
                self.show_notice(format!("Saved preset “{}” in {folder}", answer.name), cx);
            }
            Ask::Rename(id) => {
                if let Some(preset) = self.presets.user_mut(&id) {
                    preset.name = answer.name;
                }
            }
            Ask::RenameFolder(old) => self.presets.rename_folder(&old, &answer.name),
            Ask::MoveToNewFolder(id) => self.presets.move_to(&id, &answer.name),
            Ask::DeleteFolder(name, _) => {
                let count = self.presets.remove_folder(&name);
                self.show_notice(format!("Deleted “{name}” and {count} preset{}", if count == 1 { "" } else { "s" }), cx);
            }
        }
        self.save_presets(cx);
    }

    // ---------------------------------------------------------------- menus

    pub(crate) fn preset_menu(&self, id: &str) -> Vec<MenuItem> {
        let Some(preset) = self.presets.get(id) else { return Vec::new() };
        let favourite = self.presets.is_favourite(id);
        let mut items =
            vec![MenuItem::new("favourite", crate::strings::translated(self.prefs.language(),
                if favourite { "Remove from favourites" } else { "Add to favourites" }))];
        if !preset.builtin {
            items.push(MenuItem::new("rename", "Rename…"));
            items.push(MenuItem::new("update", "Update with current settings"));
            let mut groups: Vec<MenuItem> = self
                .presets
                .folders
                .iter()
                .filter(|f| **f != preset.folder)
                .map(|f| MenuItem::new(format!("move:{f}"), f.clone()))
                .collect();
            groups.push(MenuItem::new("move-new", "New group…"));
            items.push(MenuItem::new("move", "Move to group").submenu(groups));
        }
        if host::FILES && preset.adaptive_masks.is_empty() {
            items.push(MenuItem::new("export", "Export for Lightroom…"));
        }
        if !preset.builtin {
            items.push(MenuItem::new("delete", "Delete"));
        }
        items
    }

    pub(crate) fn preset_menu_chosen(&mut self, id: &str, item: &str, cx: &mut Context<Self>) {
        let Some(preset) = self.presets.get(id) else { return };
        match item {
            "favourite" => {
                self.presets.toggle_favourite(id);
                self.presets.collapsed.remove(FAVOURITES);
            }
            "rename" => return self.open_preset_dialog(Ask::Rename(id.into()), preset.name, cx),
            "update" => {
                let (settings, as_shot) = (self.photo().settings, self.photo().as_shot);
                if let Some(preset) = self.presets.user_mut(id) {
                    preset.recapture(&settings, as_shot);
                }
                self.show_notice(format!("Updated “{}” with the current settings", preset.name), cx);
            }
            "move-new" => return self.open_preset_dialog(Ask::MoveToNewFolder(id.into()), String::new(), cx),
            "export" => return self.export_preset(preset, cx),
            "delete" => {
                self.presets.remove(id);
                self.show_notice(format!("Deleted preset “{}”", preset.name), cx);
            }
            other => match other.strip_prefix("move:") {
                Some(folder) => self.presets.move_to(id, folder),
                None => return,
            },
        }
        self.save_presets(cx);
    }

    pub(crate) fn preset_folder_menu_chosen(&mut self, name: &str, item: &str, cx: &mut Context<Self>) {
        let count = self.presets.user.iter().filter(|p| p.folder == name).count();
        match item {
            "rename-group" => self.open_preset_dialog(Ask::RenameFolder(name.into()), name.into(), cx),
            // An empty group goes without asking.
            "delete-group" if count == 0 => {
                self.presets.remove_folder(name);
                self.save_presets(cx);
            }
            "delete-group" => self.open_preset_dialog(Ask::DeleteFolder(name.into(), count), String::new(), cx),
            _ => {}
        }
    }

    // ---------------------------------------------------------------- Lightroom files

    /// Take the Lightroom presets out of dropped or opened files and import them; returns the
    /// rest (photos and folders).
    pub fn take_preset_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) -> Vec<PathBuf> {
        let (presets, rest): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| is_preset_file(p));
        if !presets.is_empty() {
            self.import_preset_files(&presets, cx);
        }
        rest
    }

    /// Import Lightroom presets, and say what came in and what was left out.
    pub fn import_preset_files(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let mut imported: Vec<DevelopPreset> = Vec::new();
        let mut metadata = Vec::new();
        let mut ignored: Vec<String> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        for path in paths {
            let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let stem = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let read = std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|text| {
                    if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("lrtemplate")) {
                        presets::from_legacy_lightroom(&text, &stem)
                    } else {
                        presets::from_lightroom(&text, &stem).map(LegacyPreset::Develop)
                    }
                });
            match read {
                Ok(LegacyPreset::Develop(Imported { preset, ignored: features })) => {
                    let id = self.presets.add(preset);
                    if let Some(preset) = self.presets.get(&id) {
                        self.presets.collapsed.remove(&preset.folder);
                        imported.push(preset);
                    }
                    for feature in features {
                        if !ignored.contains(&feature) {
                            ignored.push(feature);
                        }
                    }
                }
                Ok(LegacyPreset::Metadata { name, values, ignored: features }) => {
                    metadata.push((name, values));
                    for feature in features {
                        if !ignored.contains(&feature) { ignored.push(feature); }
                    }
                }
                Err(reason) => failed.push(format!("{file}: {reason}")),
            }
        }
        let mut text = match imported.as_slice() {
            [] => String::new(),
            [one] => format!("Imported preset “{}” into {}.", one.name, one.folder),
            many => format!("Imported {} presets.", many.len()),
        };
        if !metadata.is_empty() {
            let count = metadata.len();
            if self.change_preferences(cx, |prefs| {
                let target = prefs.edit(&crate::settings::METADATA_PRESETS);
                for (name, values) in metadata {
                    let mut key = name.clone();
                    let mut suffix = 2;
                    while target.keys().any(|existing| existing.eq_ignore_ascii_case(&key)) {
                        key = format!("{name} ({suffix})");
                        suffix += 1;
                    }
                    target.insert(key, values);
                }
            }) {
                text.push_str(&format!(" Imported {count} metadata preset{}.", if count == 1 { "" } else { "s" }));
            } else {
                text.push_str(" Couldn't save the metadata presets.");
            }
        }
        if !ignored.is_empty() {
            text.push_str(&format!(" Not available in Laika yet, so left out: {}.", ignored.join(", ")));
        }
        if !failed.is_empty() {
            text.push_str(&format!(" Couldn't import {}.", failed.join("; ")));
        }
        self.save_presets(cx);
        self.show_notice(text.trim().to_string(), cx);
    }

    fn choose_presets_to_import(&mut self, cx: &mut Context<Self>) {
        if !host::FILES {
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import presets".into()),
        });
        self.tasks.push(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            this.update(cx, |this, cx| this.import_preset_files(&paths, cx)).ok();
        }));
    }

    fn export_preset(&mut self, preset: DevelopPreset, cx: &mut Context<Self>) {
        if !host::FILES {
            return;
        }
        let file: String =
            preset.name.chars().map(|c| if matches!(c, '/' | ':' | '\\') { '-' } else { c }).collect::<String>() + ".xmp";
        let target = cx.prompt_for_new_path(&crate::export::default_folder(), Some(&file));
        self.tasks.push(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = target.await else { return };
            let written = std::fs::write(&path, presets::to_lightroom(&preset)).map_err(|e| e.to_string());
            this.update(cx, |this, cx| match written {
                Ok(()) => this.show_notice(format!("Exported “{}” to {}", preset.name, path.display()), cx),
                Err(e) => this.show_notice(format!("Couldn't export “{}”: {e}", preset.name), cx),
            })
            .ok();
        }));
    }

    // ---------------------------------------------------------------- the panel

    pub fn render_presets(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let photo = self.photo();
        let (settings, as_shot) = (photo.settings, photo.as_shot);
        let applied = self.applied_preset();
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut index = 0;
        for folder in self.presets.folders() {
            let collapsed = self.presets.collapsed.contains(&folder.name);
            let name = folder.name.clone();
            let chevron = if collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
            let header = div()
                .id(gpui_pre::ElementId::Name(format!("preset-group-{name}").into()))
                .debug_selector(|| format!("preset-group-{name}"))
                .flex_none()
                .h(px(t.controls.small))
                .px(px(t.spacing.xsmall))
                .flex()
                .items_center()
                .gap(px(t.spacing.xsmall))
                .rounded(px(t.radii.small))
                .cursor_pointer()
                .hover(move |s| s.bg(p.muted))
                .child(icon(chevron, layout::ICON_SMALL, p.text_muted))
                .child(group_label(name.clone(), cx).flex_1().min_w(px(0.0)).truncate())
                .when(collapsed || folder.presets.is_empty(), |e| e.child(numeric(folder.presets.len().to_string(), cx)))
                .on_click(cx.listener({
                    let name = name.clone();
                    move |this, _, _, cx| {
                        if !this.presets.collapsed.remove(&name) {
                            this.presets.collapsed.insert(name.clone());
                        }
                        this.save_presets(cx);
                    }
                }))
                .when(folder.user, |e| {
                    let name = name.clone();
                    e.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            this.open_menu(MenuTarget::PresetFolder(name.clone()), e.position, window, cx)
                        }),
                    )
                });
            rows.push(crate::develop_help::on(header, &name, "Expand or collapse this group of presets.", "Click to toggle").into_any_element());
            if collapsed {
                continue;
            }
            for preset in folder.presets {
                let active = preset.is_applied(&settings, as_shot);
                let update = preset.has_adaptive_application(&settings);
                let preview = preset.apply(&settings, as_shot);
                let source = HoverSource::Preset(index);
                let starred = folder.name != FAVOURITES && self.presets.is_favourite(&preset.id);
                let (apply_id, menu_id) = (preset.id.clone(), preset.id.clone());
                let row = list_row(format!("preset-row-{index}"), active, cx)
                    .debug_selector(|| format!("preset-row-{index}"))
                    .flex_none()
                    .pl(px(t.spacing.large))
                    .child(div().truncate().child(preset.name.clone()))
                    .when(update, |row| row.child(div().text_color(p.text_muted).child("Update masks")))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(t.spacing.xsmall))
                            .when(starred, |e| e.child(icon(Icon::StarFilled, layout::ICON_SMALL, p.text_muted)))
                            .when(active, |e| e.child(icon(Icon::Check, layout::ICON_SMALL, p.text))),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus, cx);
                        this.apply_preset(&apply_id, cx)
                    }))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered { this.hover(source, preview, cx) } else { this.unhover(Some(source), cx) }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            this.open_menu(MenuTarget::Preset(menu_id.clone()), e.position, window, cx)
                        }),
                    );
                rows.push(crate::develop_help::on(row, &preset.name, "Apply this group of adjustments to the photo.", "Click to apply · Right-click for more actions").into_any_element());
                index += 1;
            }
        }
        let amount = applied.map(|applied| {
            let percent = (applied.amount * 100.0).round() as i32;
            let slider = self.develop_slider(self.preset_amount.clone(), cx);
            Tooltip::new(
                format!("How strongly “{}” is applied.", applied.preset.name),
                div()
                    .id("preset-amount")
                    .h(px(t.controls.small))
                    .px(px(t.spacing.xsmall))
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.small))
                    .child(div().flex_none().text_color(p.text_muted).child("Amount"))
                    .child(div().flex_1().min_w(px(0.0)).child(slider.help("tip-preset-amount", "Preset Amount", "Blend the applied preset with the adjustments you had before.", SLIDER)))
                    .child(
                        div()
                            .w(ui::scaled(layout::VALUE_WIDTH, cx))
                            .flex_none()
                            .flex()
                            .justify_end()
                            .font_family(MONO)
                            .text_size(px(t.typography.caption))
                            .text_color(if percent == 100 { p.text_muted } else { p.text })
                            .child(percent.to_string()),
                    ),
            )
            .id(ui::id("preset-amount-tip"))
        });
        div()
            .flex_initial()
            .min_h(px(4.0 * t.controls.small))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .p(px(t.spacing.small))
            .border_b_1()
            .border_color(p.border)
            .child(
                workspace_header(Side::DevelopLeft, Section::Presets, section_title("Presets", cx).h(px(t.controls.small)).px(px(t.spacing.xsmall)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(t.spacing.xsmall))
                        // Lightroom's presets are files.
                        .children(host::FILES.then(|| {
                            let tip = "Import Lightroom presets (.xmp)";
                            let button = IconButton::new("Import presets", icon(Icon::Download, layout::ICON, p.text_muted))
                                .id(ui::id("import-presets"))
                                .variant(IconVariant::Ghost)
                                .size(IconSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| this.choose_presets_to_import(cx)));
                            Tooltip::new(tip, button).id(ui::id("import-presets-tip"))
                        }))
                        .child({
                            let button = IconButton::new("Create preset", icon(Icon::Plus, layout::ICON, p.text_muted))
                                .id(ui::id("create-preset"))
                                .variant(IconVariant::Ghost)
                                .size(IconSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| this.new_preset(cx)));
                            Tooltip::new(crate::develop_help::text("New preset", "Save the selected adjustments as a reusable preset.", Command::NewPreset.label(cx)), button).id(ui::id("create-preset-tip"))
                        }),
                ), cx),
            )
            .children(amount)
            .child(
                div()
                    .id("presets")
                    .flex_1()
                    .min_h(px(0.0))
                    .max_h(px(LIST_HEIGHT))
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
    }
}
