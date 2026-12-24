//! Edit In presets and their shortcut capture in Settings.

use std::path::PathBuf;

use gpui_pre::{
    AppContext, Context, Div, Entity, FocusHandle, KeyDownEvent, Modifiers, PathPromptOptions,
    Subscription, Window, div, prelude::*, px,
};
use mkit::{
    checkbox::Checkbox,
    select::{OptionItem, Select, ValueChanged},
    text_field::TextField,
};

use super::Panel;
use crate::{
    external::{self, EditorPreset, HandoffFormat, MAX_HANDOFF_EDGE},
    imaging::output::ColorSpace,
    settings::{EDITOR_PRESETS, Prefs, SHORTCUTS},
    shortcuts::{self, Binding, Platform},
};

pub(super) struct Draft {
    id: Option<u64>,
    name: Entity<TextField>,
    application: Entity<TextField>,
    edge: Entity<TextField>,
    suffix: Entity<TextField>,
    format: Entity<Select>,
    depth: Entity<Select>,
    space: Entity<Select>,
    stack: Entity<Checkbox>,
    shortcut: Option<Binding>,
    capture_focus: FocusHandle,
    recording: bool,
    _format_change: Subscription,
}

impl Draft {
    fn new(existing: Option<&EditorPreset>, default_space: ColorSpace, cx: &mut Context<Panel>) -> Self {
        let text = |label: &str, value: &str, cx: &mut Context<Panel>| {
            cx.new(|cx| {
                let mut field = TextField::new(cx).with_label(label);
                field.set_value(value, cx);
                field
            })
        };
        let format = cx.new(|_| {
            Select::new(
                "File type",
                HandoffFormat::ALL
                    .iter()
                    .map(|format| {
                        let kind = format.file_type();
                        OptionItem::new(kind.id(), kind.label())
                    })
                    .collect(),
                Some(
                    existing
                        .map_or(HandoffFormat::Tiff, |preset| preset.format)
                        .file_type()
                        .id()
                        .into(),
                ),
            )
        });
        let format_change = cx.subscribe(&format, |_, _, _: &ValueChanged, cx| cx.notify());
        let depth = cx.new(|_| {
            Select::new(
                "Bit depth",
                vec![
                    OptionItem::new("8", "8 bits per channel"),
                    OptionItem::new("16", "16 bits per channel"),
                ],
                Some(
                    if existing.is_none_or(|preset| preset.sixteen_bit) {
                        "16"
                    } else {
                        "8"
                    }
                    .into(),
                ),
            )
        });
        let space = cx.new(|_| {
            Select::new(
                "Colour space",
                ColorSpace::ALL
                    .iter()
                    .map(|space| OptionItem::new(space.id(), space.label()))
                    .collect(),
                Some(
                    existing
                        .map_or(default_space, |preset| preset.space)
                        .id()
                        .into(),
                ),
            )
        });
        Self {
            id: existing.map(|preset| preset.id),
            name: text(
                "Preset name",
                existing.map_or("", |preset| &preset.name),
                cx,
            ),
            application: text(
                "Application path",
                &existing.map_or_else(String::new, |preset| {
                    preset.application.display().to_string()
                }),
                cx,
            ),
            edge: text(
                "Maximum long edge in pixels (blank for full size)",
                &existing
                    .and_then(|preset| preset.long_edge)
                    .map_or_else(String::new, |edge| edge.to_string()),
                cx,
            ),
            suffix: text(
                "File-name suffix",
                existing.map_or("-Edit", |preset| &preset.suffix),
                cx,
            ),
            format,
            depth,
            space,
            stack: cx.new(|_| {
                Checkbox::new(
                    "Stack with original",
                    existing.is_none_or(|preset| preset.stack),
                )
            }),
            shortcut: existing.and_then(|preset| preset.shortcut.clone()),
            capture_focus: cx.focus_handle().tab_stop(false),
            recording: false,
            _format_change: format_change,
        }
    }

    fn format(&self, cx: &Context<Panel>) -> HandoffFormat {
        let value = self.format.read(cx).value();
        HandoffFormat::ALL
            .into_iter()
            .find(|format| Some(format.file_type().id()) == value)
            .unwrap_or(HandoffFormat::Tiff)
    }

    fn preset(&self, id: u64, cx: &Context<Panel>) -> Result<EditorPreset, String> {
        let name = self.name.read(cx).text().trim().to_owned();
        if name.is_empty() {
            return Err("Enter a preset name.".into());
        }
        let application = PathBuf::from(self.application.read(cx).text().trim());
        if !application.is_absolute() || !external::launchable(&application) {
            return Err(
                "Choose an installed application or enter the absolute path to an executable."
                    .into(),
            );
        }
        let edge = self.edge.read(cx).text().trim();
        let long_edge = if edge.is_empty() {
            None
        } else {
            Some(edge.parse::<u32>().ok().filter(|px| (1..=MAX_HANDOFF_EDGE).contains(px))
                .ok_or_else(|| format!("Enter a long edge between 1 and {MAX_HANDOFF_EDGE} pixels, or leave it blank."))?)
        };
        let format = self.format(cx);
        let preset = EditorPreset {
            id,
            name,
            application,
            format,
            sixteen_bit: format.supports_sixteen_bit() && self.depth.read(cx).value() == Some("16"),
            space: ColorSpace::from_id(self.space.read(cx).value().unwrap_or_default()),
            long_edge,
            suffix: self.suffix.read(cx).text().trim().to_owned(),
            stack: self.stack.read(cx).is_checked(),
            shortcut: self.shortcut.clone(),
        };
        if !preset.valid() {
            return Err("Use a name without control characters and a suffix without path separators or colons.".into());
        }
        Ok(preset)
    }
}

impl Panel {
    pub(in crate::preferences) fn editor_presets_control(&self, prefs: &Prefs, cx: &Context<Self>) -> Div {
        let presets = prefs.get(&EDITOR_PRESETS);
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(presets.iter().map(|preset| {
                let edit = preset.clone();
                let id = preset.id;
                let detail = format!(
                    "{} · {} · {}",
                    preset.format.file_type().label(),
                    if preset.sixteen_bit {
                        "16-bit"
                    } else {
                        "8-bit"
                    },
                    preset.space.label()
                );
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .child(preset.name.clone())
                            .child(self.note(detail, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.0))
                            .child(self.button(
                                format!("settings-edit-editor-{id}"),
                                "Edit…",
                                false,
                                move |panel, _, cx| panel.open_editor_draft(Some(&edit), cx),
                                cx,
                            ))
                            .child(self.button(
                                format!("settings-remove-editor-{id}"),
                                "Remove",
                                false,
                                move |panel, _, cx| {
                                    if panel.write(cx, |prefs| {
                                        prefs.edit(&EDITOR_PRESETS).retain(|preset| preset.id != id)
                                    }) && panel
                                        .editor_draft
                                        .as_ref()
                                        .is_some_and(|draft| draft.id == Some(id))
                                    {
                                        panel.editor_draft = None;
                                    }
                                },
                                cx,
                            )),
                    )
            }))
            .child(self.button(
                "settings-add-edit-in-preset",
                "Add Editor…",
                false,
                |panel, _, cx| panel.open_editor_draft(None, cx),
                cx,
            ))
            .children(
                self.editor_draft
                    .as_ref()
                    .map(|draft| self.editor_form(draft, cx)),
            )
    }

    pub(super) fn editor_shortcuts(&self, prefs: &Prefs, cx: &Context<Self>) -> Div {
        let presets = prefs.get(&EDITOR_PRESETS);
        let maps = prefs.get(&SHORTCUTS);
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child("Edit In")
            .children(presets.iter().map(|preset| {
                let edit = preset.clone();
                let shortcut = match &preset.shortcut {
                    Some(key) => {
                        let label = key.label(Platform::CURRENT);
                        match shortcuts::editor_conflict(maps, key) {
                            Some(command) => {
                                format!("{label} is used by {} in this set", command.title())
                            }
                            None => label,
                        }
                    }
                    None => "Unassigned".into(),
                };
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .child(preset.name.clone())
                            .child(self.note(shortcut, cx)),
                    )
                    .child(self.button(
                        format!("settings-editor-shortcut-{}", preset.id),
                        "Edit Shortcut…",
                        false,
                        move |panel, window, cx| {
                            panel.open_editor_draft(Some(&edit), cx);
                            panel.go_to(EDITOR_PRESETS.definition, window, cx);
                        },
                        cx,
                    ))
            }))
    }

    fn open_editor_draft(&mut self, preset: Option<&EditorPreset>, cx: &mut Context<Self>) {
        let fallback = self.owner.upgrade().and_then(|owner| {
            owner.read(cx).prefs.value(&crate::settings::EDITOR_COLOR_SPACE)
        }).unwrap_or(ColorSpace::Srgb);
        self.editor_draft = Some(Draft::new(preset, fallback, cx));
        self.status = None;
        cx.notify();
    }

    fn editor_form(&self, draft: &Draft, cx: &Context<Self>) -> impl IntoElement {
        let application = draft.application.clone();
        let shortcut = draft
            .shortcut
            .as_ref()
            .map_or_else(|| "Unassigned".into(), |key| key.label(Platform::CURRENT));
        let record = if draft.recording {
            "Press a Shortcut"
        } else {
            "Record Shortcut"
        };
        div()
            .id("settings-editor-form")
            .debug_selector(|| "settings-editor-form".into())
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(draft.name.clone())
            .child(draft.application.clone())
            .child(self.button(
                "settings-browse-editor-app",
                "Choose Application…",
                false,
                move |panel, _, cx| panel.choose_editor_application(application.clone(), cx),
                cx,
            ))
            .child(draft.format.clone())
            .when(draft.format(cx).supports_sixteen_bit(), |form| {
                form.child(draft.depth.clone())
            })
            .child(draft.space.clone())
            .child(draft.edge.clone())
            .child(draft.suffix.clone())
            .child(draft.stack.clone())
            .child(
                div()
                    .id("settings-editor-shortcut-capture")
                    .track_focus(&draft.capture_focus)
                    .key_context(if draft.recording {
                        "LaikaShortcutCapture"
                    } else {
                        super::super::CONTEXT
                    })
                    .when(draft.recording, |row| {
                        row.on_key_down(cx.listener(|panel, event: &KeyDownEvent, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            if !event.is_held {
                                panel.capture_editor_shortcut(event, window, cx);
                            }
                        }))
                    })
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(self.note(shortcut, cx))
                    .child(self.button(
                        "settings-record-editor-shortcut",
                        record,
                        false,
                        |panel, window, cx| {
                            if let Some(draft) = &mut panel.editor_draft {
                                draft.recording = true;
                                window.focus(&draft.capture_focus, cx);
                                cx.notify();
                            }
                        },
                        cx,
                    ))
                    .child(self.button(
                        "settings-clear-editor-shortcut",
                        "Clear Shortcut",
                        draft.shortcut.is_none(),
                        |panel, _, cx| {
                            if let Some(draft) = &mut panel.editor_draft {
                                draft.shortcut = None;
                                cx.notify();
                            }
                        },
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(self.button(
                        "settings-save-editor-preset",
                        "Save Editor",
                        false,
                        |panel, _, cx| panel.save_editor_draft(cx),
                        cx,
                    ))
                    .child(self.button(
                        "settings-cancel-editor-preset",
                        "Cancel",
                        false,
                        |panel, _, cx| {
                            panel.editor_draft = None;
                            panel.status = None;
                            cx.notify();
                        },
                        cx,
                    )),
            )
    }

    fn choose_editor_application(&mut self, field: Entity<TextField>, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose Application".into()),
        });
        cx.spawn(async move |panel, cx| {
            let Ok(Ok(Some(paths))) = answer.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            panel
                .update(cx, |panel, cx| {
                    if panel
                        .editor_draft
                        .as_ref()
                        .is_some_and(|draft| draft.application == field)
                    {
                        field.update(cx, |field, cx| field.set_value(path.to_string_lossy(), cx));
                    }
                })
                .ok();
        })
        .detach();
    }

    fn capture_editor_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = &mut self.editor_draft else {
            return;
        };
        let key = &event.keystroke;
        if key.key != "escape" || key.modifiers != Modifiers::default() {
            let Some(binding) = Binding::record(key, Platform::CURRENT) else {
                return;
            };
            draft.shortcut = Some(binding);
        }
        draft.recording = false;
        self.focus_row(EDITOR_PRESETS.definition.id, window, cx);
        cx.notify();
    }

    fn save_editor_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.editor_draft.as_ref() else {
            return;
        };
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let prefs = &owner.read(cx).prefs;
        let mut presets = prefs.get(&EDITOR_PRESETS).clone();
        let id = draft.id.unwrap_or_else(|| {
            (1..)
                .find(|id| presets.iter().all(|preset| preset.id != *id))
                .expect("free editor ID")
        });
        let preset = match draft.preset(id, cx) {
            Ok(preset) => preset,
            Err(error) => {
                self.status = Some(error);
                cx.notify();
                return;
            }
        };
        let conflict = preset.shortcut.as_ref().and_then(|key| {
            shortcuts::editor_conflict(prefs.get(&SHORTCUTS), key)
                .map(|command| command.title().to_owned())
                .or_else(|| {
                    presets
                        .iter()
                        .find(|other| {
                            other.id != id
                                && other
                                    .shortcut
                                    .as_ref()
                                    .is_some_and(|prior| key.equivalent(prior))
                        })
                        .map(|other| other.name.clone())
                })
        });
        if let Some(conflict) = conflict {
            self.status = Some(format!(
                "That shortcut is already assigned to “{conflict}”."
            ));
        } else if presets
            .iter()
            .any(|other| other.id != id && other.name.to_lowercase() == preset.name.to_lowercase())
        {
            self.status = Some("Choose a distinct name for this editor preset.".into());
        } else {
            if let Some(existing) = presets.iter_mut().find(|other| other.id == id) {
                *existing = preset;
            } else {
                presets.push(preset);
            }
            if self.write(cx, |prefs| prefs.set(&EDITOR_PRESETS, presets)) {
                self.editor_draft = None;
            }
        }
        cx.notify();
    }
}
