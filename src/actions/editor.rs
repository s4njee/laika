use gpui_pre::{
    AppContext, Context, Entity, IntoElement, Render, Subscription, WeakEntity, Window, div,
    prelude::*, px,
};
use mkit::{
    button::{Button, Size, Variant},
    dialog::{Dialog, OpenChanged},
    text_field::TextField,
};

use crate::{
    app::Laika,
    settings::{ACTION_HOOKS, ACTIONS, EDITOR_PRESETS, SHORTCUTS},
    shortcuts::{self, Binding, Platform},
    ui::{self, palette, theme},
};

use super::{Hooks, Library, Step, Workflow};

#[derive(Clone, Copy)]
enum Command {
    Develop,
    Keyword,
    Export,
    Move,
}

impl Command {
    const ALL: [Self; 4] = [Self::Develop, Self::Keyword, Self::Export, Self::Move];

    fn label(self) -> &'static str {
        match self {
            Self::Develop => "Apply Develop preset",
            Self::Keyword => "Add keyword",
            Self::Export => "Export with preset",
            Self::Move => "Move to collection",
        }
    }

    fn parameter(self) -> &'static str {
        match self {
            Self::Develop => "Develop preset name or ID",
            Self::Keyword => "Keyword",
            Self::Export => "Export preset name",
            Self::Move => "Collection name or ID",
        }
    }
}

struct Row {
    command: Command,
    value: Entity<TextField>,
    folder: Option<Entity<TextField>>,
}

impl Row {
    fn new(command: Command, value: &str, folder: &str, cx: &mut Context<Editor>) -> Self {
        Self {
            command,
            value: field(command.parameter(), value, cx),
            folder: matches!(command, Command::Export)
                .then(|| field("Output folder (optional)", folder, cx)),
        }
    }

    fn read(&self, cx: &Context<Editor>) -> Step {
        let value = self.value.read(cx).text().trim().to_owned();
        match self.command {
            Command::Develop => Step::Develop { preset: value },
            Command::Keyword => Step::Keyword { keyword: value },
            Command::Export => Step::Export {
                preset: value,
                folder: self
                    .folder
                    .as_ref()
                    .map(|field| field.read(cx).text().trim())
                    .filter(|path| !path.is_empty())
                    .map(Into::into),
            },
            Command::Move => Step::Move { collection: value },
        }
    }
}

fn field(label: &str, value: &str, cx: &mut Context<Editor>) -> Entity<TextField> {
    cx.new(|cx| {
        let mut field = TextField::new(cx).with_label(label).with_placeholder(label);
        field.set_value(value, cx);
        field
    })
}

struct Editor {
    owner: WeakEntity<Laika>,
    library: Library,
    hooks: Hooks,
    id: String,
    name: Entity<TextField>,
    shortcut: Entity<TextField>,
    rows: Vec<Row>,
    after_import: bool,
    after_export: bool,
    error: Option<String>,
}

pub(super) fn open(
    app: &Laika,
    window: &Window,
    cx: &mut Context<Laika>,
) -> (Entity<Dialog>, Subscription) {
    let restore = window.focused(cx).unwrap_or_else(|| app.focus.clone());
    let owner = cx.weak_entity();
    let library = app.prefs.get(&ACTIONS).clone();
    let hooks = app.prefs.get(&ACTION_HOOKS).clone();
    let panel = cx.new(|cx| {
        let mut panel = Editor {
            owner,
            library,
            hooks,
            id: String::new(),
            name: field("Action name", "", cx),
            shortcut: cx.new(|cx| {
                TextField::new(cx)
                    .with_label("Shortcut (optional)")
                    .with_placeholder("secondary-alt-1")
            }),
            rows: Vec::new(),
            after_import: false,
            after_export: false,
            error: None,
        };
        panel.load(panel.library.entries.first().cloned(), cx);
        panel
    });
    let dialog = cx
        .new(|_| Dialog::with_content("Actions", move || panel.clone()).return_focus_to(&restore));
    let closed = cx.subscribe(&dialog, |app, _, changed: &OpenChanged, cx| {
        if !changed.0 {
            app.actions.editor = None;
            cx.notify();
        }
    });
    (dialog, closed)
}

impl Editor {
    fn load(&mut self, saved: Option<Workflow>, cx: &mut Context<Self>) {
        self.error = None;
        let (id, name, key, steps) = saved.map_or_else(
            || {
                (
                    uuid::Uuid::new_v4().to_string(),
                    String::new(),
                    String::new(),
                    Vec::new(),
                )
            },
            |action| {
                (
                    action.id,
                    action.name,
                    action
                        .shortcut
                        .map_or_else(String::new, |key| key.key(Platform::CURRENT)),
                    action.steps,
                )
            },
        );
        self.id = id;
        self.after_import = self.hooks.after_import.as_deref() == Some(&self.id);
        self.after_export = self.hooks.after_export.as_deref() == Some(&self.id);
        self.name.update(cx, |field, cx| field.set_value(name, cx));
        self.shortcut
            .update(cx, |field, cx| field.set_value(key, cx));
        self.rows = steps
            .iter()
            .map(|step| match step {
                Step::Develop { preset } => Row::new(Command::Develop, preset, "", cx),
                Step::Keyword { keyword } => Row::new(Command::Keyword, keyword, "", cx),
                Step::Export { preset, folder } => Row::new(
                    Command::Export,
                    preset,
                    &folder
                        .as_ref()
                        .map(|p| p.to_string_lossy())
                        .unwrap_or_default(),
                    cx,
                ),
                Step::Move { collection } => Row::new(Command::Move, collection, "", cx),
            })
            .collect();
        cx.notify();
    }

    fn draft(&self, cx: &Context<Self>) -> Result<Workflow, String> {
        let raw = self.shortcut.read(cx).text().trim();
        let shortcut = if raw.is_empty() {
            None
        } else {
            let keystroke = gpui_pre::Keystroke::parse(raw)
                .ok()
                .and_then(|key| Binding::record(&key, Platform::CURRENT));
            Some(keystroke.ok_or("Enter one shortcut such as secondary-alt-1.")?)
        };
        let draft = Workflow {
            id: self.id.clone(),
            name: self.name.read(cx).text().trim().to_owned(),
            steps: self.rows.iter().map(|row| row.read(cx)).collect(),
            shortcut,
        };
        if !draft.valid() {
            return Err(
                "Name the Action and fill in each step. An output folder must be an absolute path."
                    .into(),
            );
        }
        Ok(draft)
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let draft = match self.draft(cx) {
            Ok(draft) => draft,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        let id = draft.id.clone();
        let after_import = self.after_import;
        let after_export = self.after_export;
        let saved = self.owner.update(cx, |app, cx| {
            let mut library = app.prefs.get(&ACTIONS).clone();
            if let Some(key) = &draft.shortcut
                && shortcuts::reserved_action_key(
                    key,
                    app.prefs.get(&SHORTCUTS),
                    app.prefs.get(&EDITOR_PRESETS),
                )
            {
                return Err(
                    "That shortcut is already assigned to a command or external editor.".into(),
                );
            }
            if let Some(old) = library
                .entries
                .iter_mut()
                .find(|action| action.id == draft.id)
            {
                *old = draft;
            } else {
                library.entries.push(draft);
            }
            if !library.valid() {
                return Err("Each Action needs a distinct name and shortcut.".into());
            }
            let mut hooks = app.prefs.get(&ACTION_HOOKS).clone();
            for (hook, enabled) in [
                (&mut hooks.after_import, after_import),
                (&mut hooks.after_export, after_export),
            ] {
                if enabled {
                    *hook = Some(id.clone());
                } else if hook.as_ref() == Some(&id) {
                    *hook = None;
                }
            }
            app.change_preferences(cx, |prefs| {
                prefs.set(&ACTIONS, library.clone());
                prefs.set(&ACTION_HOOKS, hooks.clone());
            })
            .then_some((library, hooks))
            .ok_or_else(|| "Couldn’t save Actions.".into())
        });
        match saved {
            Ok(Ok((library, hooks))) => {
                self.library = library;
                self.hooks = hooks;
                self.error = None;
            }
            Ok(Err(error)) => self.error = Some(error),
            Err(_) => self.error = Some("The workspace closed.".into()),
        }
        cx.notify();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let id = self.id.clone();
        let result = self.owner.update(cx, |app, cx| {
            let mut library = app.prefs.get(&ACTIONS).clone();
            let mut hooks = app.prefs.get(&ACTION_HOOKS).clone();
            library.entries.retain(|action| action.id != id);
            for hook in [&mut hooks.after_import, &mut hooks.after_export] {
                if hook.as_deref() == Some(&id) {
                    *hook = None;
                }
            }
            app.change_preferences(cx, |prefs| {
                prefs.set(&ACTIONS, library.clone());
                prefs.set(&ACTION_HOOKS, hooks.clone());
            })
            .then_some((library, hooks))
        });
        if let Ok(Some((library, hooks))) = result {
            self.library = library;
            self.hooks = hooks;
            self.load(self.library.entries.first().cloned(), cx);
        }
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let p = palette(cx);
        let saved = self.library.get(&self.id).is_some();
        fn small(label: &'static str, id: &str) -> Button {
            Button::new(label)
                .id(ui::id(id))
                .size(Size::Small)
                .variant(Variant::Ghost)
        }
        let sidebar = div()
            .id("action-list")
            .w(px(160.0))
            .min_w(px(0.0))
            .max_h(window.viewport_size().height * 0.65)
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .child(
                small("New Action", "action-new")
                    .on_click(cx.listener(|panel, _, _, cx| panel.load(None, cx))),
            )
            .children(self.library.entries.iter().map(|action| {
                let id = action.id.clone();
                div()
                    .id(("select-action", ui::id(&id)))
                    .min_w(px(0.0))
                    .truncate()
                    .cursor_pointer()
                    .px(px(8.0))
                    .py(px(5.0))
                    .when(self.id == id, |row| row.bg(p.surface))
                    .child(action.name.clone())
                    .on_click(cx.listener(move |panel, _, _, cx| {
                        panel.load(panel.library.get(&id).cloned(), cx)
                    }))
            }));
        let rows = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                div()
                    .flex()
                    .items_end()
                    .gap(px(5.0))
                    .py(px(5.0))
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(div().text_color(p.text_muted).child(row.command.label()))
                            .child(
                                div()
                                    .debug_selector(move || format!("action-parameter-{index}"))
                                    .child(row.value.clone()),
                            )
                            .children(row.folder.clone()),
                    )
                    .child(
                        small("↑", &format!("action-up-{index}"))
                            .disabled(index == 0)
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                if index > 0 && index < panel.rows.len() {
                                    panel.rows.swap(index, index - 1);
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        small("↓", &format!("action-down-{index}"))
                            .disabled(index + 1 == self.rows.len())
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                if index + 1 < panel.rows.len() {
                                    panel.rows.swap(index, index + 1);
                                    cx.notify();
                                }
                            })),
                    )
                    .child(small("Remove", &format!("action-remove-{index}")).on_click(
                        cx.listener(move |panel, _, _, cx| {
                            if index < panel.rows.len() {
                                panel.rows.remove(index);
                                cx.notify();
                            }
                        }),
                    ))
            })
            .collect::<Vec<_>>();
        let hooks = [
            ("After import", true, self.after_import),
            ("After export", false, self.after_export),
        ];
        div()
            .w(px(720.0))
            .flex()
            .gap(px(t.spacing.medium))
            .child(sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .debug_selector(|| "action-name".into())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(self.name.clone()),
                            )
                            .child(div().w(px(150.0)).child(self.shortcut.clone())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(4.0))
                            .children(Command::ALL.map(|command| {
                                div()
                                    .debug_selector(move || {
                                        format!("action-add-{}", command.label())
                                    })
                                    .child(small(command.label(), command.label()).on_click(
                                        cx.listener(move |panel, _, _, cx| {
                                            panel.rows.push(Row::new(command, "", "", cx));
                                            cx.notify();
                                        }),
                                    ))
                            })),
                    )
                    .child(
                        div()
                            .id("action-steps")
                            .max_h(window.viewport_size().height * 0.46)
                            .overflow_y_scroll()
                            .children(rows),
                    )
                    .child(div().flex().gap(px(8.0)).children(hooks.into_iter().map(
                        |(label, import, active)| {
                            Button::new(if active {
                                format!("✓ {label}")
                            } else {
                                label.into()
                            })
                            .id(ui::id(label))
                            .size(Size::Small)
                            .variant(if active {
                                Variant::Outline
                            } else {
                                Variant::Ghost
                            })
                            .on_click(cx.listener(
                                move |panel, _, _, cx| {
                                    let hook = if import {
                                        &mut panel.after_import
                                    } else {
                                        &mut panel.after_export
                                    };
                                    *hook = !*hook;
                                    cx.notify();
                                },
                            ))
                        },
                    )))
                    .children(
                        self.error
                            .clone()
                            .map(|error| div().text_color(p.text).child(error)),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(6.0))
                            .when(saved, |row| {
                                row.child(
                                    small("Delete Action", "action-delete")
                                        .on_click(cx.listener(|panel, _, _, cx| panel.remove(cx))),
                                )
                            })
                            .child(
                                div().debug_selector(|| "action-commit".into()).child(
                                    Button::new("Save Action")
                                        .id(ui::id("action-save"))
                                        .size(Size::Small)
                                        .on_click(cx.listener(|panel, _, _, cx| panel.save(cx))),
                                ),
                            ),
                    ),
            )
    }
}
