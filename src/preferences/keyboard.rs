//! The Keyboard settings section. The command registry supplies the rows and focus rules.

use gpui_pre::{
    AppContext, Context, Focusable, FontWeight, IntoElement, KeyDownEvent, Keystroke, Modifiers,
    Subscription, Window, div, point, prelude::*, px,
};
use mkit::{
    select::{OptionItem, Select, ValueChanged},
    text_field::TextField,
};

use super::{CONTEXT, CloseSettings, Panel};
use crate::{
    settings::{SHORTCUTS, Section},
    strings,
    shortcuts::{Binding, Command, Group, Keymaps, Platform, active, key_label},
    ui::{palette, theme},
};

#[derive(Default)]
pub(super) struct Editor {
    picker: Option<gpui_pre::Entity<Select>>,
    _picker_subscription: Option<Subscription>,
    picker_names: Vec<String>,
    filter: Option<Keystroke>,
    pub(super) dialog: Option<Dialog>,
}

pub(super) enum Dialog {
    Capture(Option<(Command, Option<usize>)>),
    Conflict {
        command: Command,
        keys: Vec<Binding>,
        affected: Vec<Command>,
    },
    Duplicate(gpui_pre::Entity<TextField>),
    ResetSet,
}

impl Panel {
    pub(super) fn keyboard_content(&mut self, cx: &mut Context<Self>) -> Vec<gpui_pre::AnyElement> {
        let maps = active(cx).clone();
        let names: Vec<_> = maps.names().map(str::to_owned).collect();
        if self.keyboard.picker_names != names {
            let selector = cx.new(|_| {
                Select::controlled(
                    "Active shortcut set",
                    names
                        .iter()
                        .map(|name| OptionItem::new(name.clone(), name.clone()))
                        .collect(),
                    Some(maps.active().into()),
                )
            });
            self.keyboard._picker_subscription = Some(cx.subscribe(
                &selector,
                |panel, _, event: &ValueChanged, cx| {
                    if let Some(name) = event.0.as_deref() {
                        panel.edit_shortcuts(cx, |next| {
                            next.select(name)
                                .then_some(())
                                .ok_or_else(|| "Shortcut set is unavailable.".into())
                        });
                    }
                },
            ));
            self.keyboard.picker = Some(selector);
            self.keyboard.picker_names = names;
        }
        let picker = self.keyboard.picker.as_ref().expect("set picker").clone();
        if picker.read(cx).value() != Some(maps.active()) {
            picker.update(cx, |picker, cx| {
                picker.set_value(Some(maps.active().into()), cx)
            });
        }
        let t = theme(cx);
        let p = palette(cx);
        let filter = self.keyboard.filter.as_ref();
        let mut content = vec![
            div()
                .flex()
                .flex_col()
                .gap(px(t.spacing.small))
                .child(
                    div()
                        .id("keyboard-heading")
                        .role(gpui_pre::accesskit::Role::Heading)
                        .text_size(px(t.typography.heading))
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex().items_center().gap(px(t.spacing.small))
                        .child("Keyboard").child(self.section_help(Section::Keyboard, cx)),
                )
                .child(
                    div()
                        .w(px(240.))
                        .max_w_full()
                        .debug_selector(|| "settings-keyboard-set".into())
                        .child(picker),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(t.spacing.small))
                        .child(self.button(
                            "settings-keyboard-duplicate",
                            "Duplicate Set…",
                            false,
                            |panel, window, cx| {
                                let name = active(cx).copy_name();
                                let field = cx.new(|cx| {
                                    let mut field =
                                        TextField::new(cx).with_label("Shortcut set name");
                                    field.set_value(name, cx);
                                    field
                                });
                                panel.open_keyboard_dialog(
                                    Dialog::Duplicate(field.clone()),
                                    window,
                                    cx,
                                );
                                window.focus(&field.read(cx).focus_handle(cx), cx);
                            },
                            cx,
                        ))
                        .child(self.button(
                            "settings-keyboard-reset-set",
                            "Reset Set…",
                            !maps.has_changes(),
                            |panel, window, cx| {
                                panel.open_keyboard_dialog(Dialog::ResetSet, window, cx);
                            },
                            cx,
                        ))
                        .child(self.button(
                            "settings-keyboard-export",
                            "Export Set…",
                            self.transfer_busy,
                            |panel, _, cx| {
                                panel.export_shortcut_set(cx);
                            },
                            cx,
                        ))
                        .child(self.button(
                            "settings-keyboard-import",
                            "Import Set…",
                            self.transfer_busy,
                            |panel, _, cx| {
                                panel.pick_import(true, cx);
                            },
                            cx,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(t.spacing.small))
                        .child(self.button(
                            "settings-keyboard-find-key",
                            "Find by Key…",
                            false,
                            |panel, window, cx| {
                                panel.open_keyboard_dialog(Dialog::Capture(None), window, cx);
                            },
                            cx,
                        ))
                        .when_some(filter, |row, key| {
                            row.child(self.button(
                                "settings-keyboard-clear-key",
                                format!("{} · Clear key filter", key_label(&key.unparse())),
                                false,
                                |panel, _, cx| {
                                    panel.keyboard.filter = None;
                                    panel.scroll.set_offset(point(px(0.), px(0.)));
                                    cx.notify();
                                },
                                cx,
                            ))
                        }),
                )
                .into_any_element(),
        ];
        let terms: Vec<_> = self
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        for &top in Group::TOP_LEVEL {
            for group in std::iter::once(top).chain(top.submenus().iter().copied()) {
                let rows: Vec<_> = Command::ALL
                    .iter()
                    .copied()
                    .filter(|command| command.available() && command.group() == group)
                    .filter_map(|command| {
                        let keys = maps.bindings(command);
                        let search =
                            format!("{} {} {}", command.title(), group.name(), command.id())
                                .to_lowercase();
                        let changed = maps.changed(command);
                        if (self.changed_only && !changed)
                            || terms.iter().any(|term| !search.contains(term))
                            || filter.is_some_and(|key| {
                                !keys
                                    .iter()
                                    .any(|binding| binding.matches(key, Platform::CURRENT))
                            })
                        {
                            return None;
                        }
                        let id = command.id();
                        Some(
                            div()
                                .id(format!("settings-keyboard-command-{id}"))
                                .debug_selector(move || format!("settings-keyboard-command-{id}"))
                                .p(px(t.spacing.small))
                                .bg(p.surface)
                                .rounded(px(t.radii.small))
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(px(t.spacing.small))
                                .child(div().min_w(px(100.0)).flex_1().child(super::highlight(
                                    strings::text(cx, command.title()),
                                    &terms,
                                    cx,
                                )))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(t.spacing.xsmall))
                                        .when(keys.is_empty(), |row| {
                                            row.child(
                                                div().text_color(p.text_muted).child("Unassigned"),
                                            )
                                        })
                                        .children(keys.iter().enumerate().map(|(index, key)| {
                                            self.button(
                                                format!("settings-keyboard-binding-{id}-{index}"),
                                                key.label(Platform::CURRENT),
                                                false,
                                                move |panel, window, cx| {
                                                    panel.open_keyboard_dialog(
                                                        Dialog::Capture(Some((
                                                            command,
                                                            Some(index),
                                                        ))),
                                                        window,
                                                        cx,
                                                    )
                                                },
                                                cx,
                                            )
                                        }))
                                        .child(self.button(
                                            format!("settings-keyboard-add-{id}"),
                                            "Add…",
                                            keys.len() >= crate::shortcuts::MAX_KEYS,
                                            move |panel, window, cx| {
                                                panel.open_keyboard_dialog(
                                                    Dialog::Capture(Some((command, None))),
                                                    window,
                                                    cx,
                                                )
                                            },
                                            cx,
                                        ))
                                        .when(changed, |row| {
                                            row.child(self.button(
                                                format!("settings-keyboard-reset-{id}"),
                                                "Reset",
                                                false,
                                                move |panel, window, cx| {
                                                    let defaults =
                                                        active(cx).base_bindings(command);
                                                    panel.propose_shortcuts(
                                                        command, defaults, window, cx,
                                                    );
                                                },
                                                cx,
                                            ))
                                        }),
                                ),
                        )
                    })
                    .collect();
                if !rows.is_empty() {
                    let title = if group == top {
                        strings::text(cx, top.name()).into()
                    } else {
                        format!("{} / {}", strings::text(cx, top.name()), strings::text(cx, group.name()))
                    };
                    content.push(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title)
                            .into_any_element(),
                    );
                    content.extend(rows.into_iter().map(|row| row.into_any_element()));
                }
            }
        }
        if content.len() == 1 {
            content.push(
                div()
                    .text_color(p.text_muted)
                    .child("No commands match.")
                    .into_any_element(),
            );
        }
        content
    }

    fn edit_shortcuts(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Keymaps) -> Result<(), String>,
    ) -> bool {
        let result = self.owner.update(cx, |app, cx| {
            let before = app.prefs.get(&SHORTCUTS).clone();
            let mut next = before.clone();
            edit(&mut next)?;
            let mut current = false;
            let saved = app.change_preferences(cx, |prefs| {
                current = prefs.get(&SHORTCUTS) == &before;
                if current {
                    prefs.set(&SHORTCUTS, next);
                }
            });
            if !saved {
                return Err("Couldn’t save the shortcut set.".into());
            }
            if !current {
                return Err(
                    "The shortcut sets changed. Review the current bindings and try again.".into(),
                );
            }
            Ok(())
        });
        match result {
            Ok(Ok(())) => {
                self.status = None;
                cx.notify();
                true
            }
            Ok(Err(error)) => {
                self.status = Some(error);
                cx.notify();
                false
            }
            Err(_) => false,
        }
    }

    fn open_keyboard_dialog(
        &mut self,
        dialog: Dialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keyboard.dialog = Some(dialog);
        self.status = None;
        window.focus(&self.root_focus, cx);
        cx.notify();
    }

    fn close_keyboard_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keyboard.dialog = None;
        cx.on_next_frame(window, |panel, window, cx| panel.focus_search(window, cx));
        cx.notify();
    }

    fn propose_shortcuts(
        &mut self,
        command: Command,
        keys: Vec<Binding>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let maps = active(cx);
        let affected = maps.conflicts(command, &keys);
        if !affected.is_empty() {
            self.open_keyboard_dialog(
                Dialog::Conflict {
                    command,
                    keys,
                    affected,
                },
                window,
                cx,
            );
        } else if self.edit_shortcuts(cx, |next| next.assign(command, keys, false)) {
            self.close_keyboard_dialog(window, cx);
        }
    }

    fn capture_key(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Capture(target)) = self.keyboard.dialog else {
            return;
        };
        let Some(binding) = Binding::record(key, Platform::CURRENT) else {
            self.status = Some("Press a key, with modifiers if needed.".into());
            cx.notify();
            return;
        };
        let Some((command, slot)) = target else {
            self.keyboard.filter = Some(key.clone());
            self.scroll.set_offset(point(px(0.), px(0.)));
            self.close_keyboard_dialog(window, cx);
            return;
        };
        let mut keys = active(cx).bindings(command);
        match slot {
            Some(index) if index < keys.len() => keys[index] = binding,
            Some(_) => {
                self.status = Some("This binding changed. Try again from the command row.".into());
                self.close_keyboard_dialog(window, cx);
                return;
            }
            None => keys.push(binding),
        }
        self.propose_shortcuts(command, keys, window, cx);
    }

    fn remove_shortcut(
        &mut self,
        command: Command,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut keys = active(cx).bindings(command);
        if index < keys.len() {
            keys.remove(index);
            self.propose_shortcuts(command, keys, window, cx);
        }
    }

    pub(super) fn render_keyboard_dialog(
        &self,
        dialog: &Dialog,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let p = palette(cx);
        let t = theme(cx);
        let (title, detail) = match dialog {
            Dialog::Capture(None) => (
                "Find a Shortcut".into(),
                "Press a key combination to show its commands.".into(),
            ),
            Dialog::Capture(Some((command, _))) => (
                command.title().to_owned(),
                "Press the new key combination.".into(),
            ),
            Dialog::Conflict { affected, .. } => (
                "Shortcut already assigned".into(),
                format!(
                    "Reassign the shortcut from {}?",
                    affected
                        .iter()
                        .map(|command| command.title())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ),
            Dialog::Duplicate(_) => (
                "Duplicate Shortcut Set".into(),
                "Choose a name for your copy.".into(),
            ),
            Dialog::ResetSet => (
                "Reset Shortcut Set".into(),
                format!("Restore the original bindings in {}?", active(cx).active()),
            ),
        };
        let capture = matches!(dialog, Dialog::Capture(_));
        let actions = div()
            .flex()
            .flex_wrap()
            .gap(px(t.spacing.small))
            .child(self.button(
                "settings-keyboard-cancel",
                "Cancel",
                false,
                |panel, window, cx| panel.close_keyboard_dialog(window, cx),
                cx,
            ))
            .children(match dialog {
                Dialog::Capture(target) => {
                    let mut buttons = vec![self.button(
                        "settings-keyboard-use-escape",
                        "Use Esc",
                        false,
                        |panel, window, cx| {
                            panel.capture_key(
                                &Keystroke::parse("escape").expect("Escape"),
                                window,
                                cx,
                            )
                        },
                        cx,
                    )];
                    if let Some((command, Some(index))) = *target {
                        buttons.push(self.button(
                            "settings-keyboard-remove",
                            "Remove Binding",
                            false,
                            move |panel, window, cx| {
                                panel.remove_shortcut(command, index, window, cx)
                            },
                            cx,
                        ));
                    }
                    buttons
                }
                Dialog::Conflict {
                    command,
                    keys,
                    affected,
                } => {
                    let command = *command;
                    let keys = keys.clone();
                    let affected = affected.clone();
                    vec![self.button(
                        "settings-keyboard-reassign",
                        "Reassign",
                        false,
                        move |panel, window, cx| {
                            if panel.edit_shortcuts(cx, |next| {
                                if next.conflicts(command, &keys) != affected {
                                    return Err(
                                        "Shortcut conflicts changed. Review the command again."
                                            .into(),
                                    );
                                }
                                next.assign(command, keys.clone(), true)
                            }) {
                                panel.close_keyboard_dialog(window, cx);
                            }
                        },
                        cx,
                    )]
                }
                Dialog::Duplicate(field) => {
                    let field = field.clone();
                    vec![self.button(
                        "settings-keyboard-create-set",
                        "Duplicate",
                        false,
                        move |panel, window, cx| {
                            let name = field.read(cx).text().to_string();
                            if panel.edit_shortcuts(cx, |next| next.duplicate(&name)) {
                                panel.close_keyboard_dialog(window, cx);
                            }
                        },
                        cx,
                    )]
                }
                Dialog::ResetSet => vec![self.button(
                    "settings-keyboard-confirm-reset",
                    "Reset Set",
                    false,
                    |panel, window, cx| {
                        if panel.edit_shortcuts(cx, |next| {
                            next.reset_set();
                            Ok(())
                        }) {
                            panel.close_keyboard_dialog(window, cx);
                        }
                    },
                    cx,
                )],
            });
        div()
            .id("settings-keyboard-dialog")
            .debug_selector(|| "settings-keyboard-dialog".into())
            .key_context(if capture {
                "LaikaShortcutCapture"
            } else {
                CONTEXT
            })
            .track_focus(&self.root_focus)
            .on_action(cx.listener(|panel, _: &CloseSettings, window, cx| {
                panel.close_keyboard_dialog(window, cx)
            }))
            .when(capture, |root| {
                root.on_key_down(cx.listener(|panel, event: &KeyDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();
                    if !event.is_held {
                        if event.keystroke.key == "escape"
                            && event.keystroke.modifiers == Modifiers::default()
                        {
                            panel.close_keyboard_dialog(window, cx);
                        } else {
                            panel.capture_key(&event.keystroke, window, cx);
                        }
                    }
                }))
            })
            .size_full()
            .p(px(t.spacing.large))
            .gap(px(t.spacing.medium))
            .flex()
            .flex_col()
            .bg(p.background)
            .text_color(p.text)
            .child(
                div()
                    .id("keyboard-dialog-title")
                    .role(gpui_pre::accesskit::Role::Heading)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(t.typography.heading))
                    .child(title),
            )
            .child(div().child(detail))
            .children(self.status.iter().map(|status| {
                div()
                    .id("keyboard-dialog-status")
                    .role(gpui_pre::accesskit::Role::Status)
                    .child(status.clone())
            }))
            .when_some(
                match dialog {
                    Dialog::Duplicate(field) => Some(field.clone()),
                    _ => None,
                },
                |root, field| {
                    root.child(
                        div()
                            .debug_selector(|| "settings-keyboard-set-name".into())
                            .w(px(300.))
                            .child(field),
                    )
                },
            )
            .child(actions)
    }
}
