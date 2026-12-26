use std::collections::{BTreeMap, BTreeSet};

use gpui_pre::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, IntoElement, Subscription,
    WeakEntity, Window, div, prelude::*, px,
};
use mkit::button::{Button, Size, Variant};
use mkit::checkbox::Checkbox;
use mkit::context_menu::MenuItem;
use mkit::dialog::{Dialog, OpenChanged};
use mkit::select::{self, OptionItem, Select};
use mkit::text_area::{self, TextArea};
use mkit::text_field::{self, TextField};

use super::{Category, Field, Values};
use crate::settings::{METADATA_PRESETS};
use crate::app::{Laika, Module};
use crate::catalog::PhotoId;
use crate::history::MenuTarget;
use crate::ui::{self, palette, theme};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum View {
    #[default]
    Default,
    Exif,
    Iptc,
    Location,
    Minimal,
}

impl View {
    const ALL: [(Self, &'static str, &'static str); 5] = [
        (Self::Default, "default", "Default"),
        (Self::Exif, "exif", "EXIF"),
        (Self::Iptc, "iptc", "IPTC"),
        (Self::Location, "location", "Location"),
        (Self::Minimal, "minimal", "Minimal"),
    ];

    pub(crate) fn parse(value: Option<&str>) -> Self {
        Self::ALL
            .into_iter()
            .find_map(|(view, id, _)| (value == Some(id)).then_some(view))
            .unwrap_or_default()
    }

    pub(crate) fn id(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(view, _, _)| *view == self)
            .expect("metadata view")
            .1
    }

    fn includes(self, field: Field) -> bool {
        match self {
            Self::Default => matches!(
                field,
                Field::Title | Field::Caption | Field::Creator | Field::Copyright
            ),
            Self::Exif => false,
            Self::Iptc => true,
            Self::Location => field.category() == Category::Location,
            Self::Minimal => field == Field::Title,
        }
    }
}

#[derive(Clone)]
enum Input {
    Line(Entity<TextField>),
    Area(Entity<TextArea>),
}

impl Input {
    fn new<T: 'static>(field: Field, cx: &mut Context<T>) -> Self {
        if field.multiline() {
            Self::Area(cx.new(|cx| TextArea::new(cx).with_label(field.label())))
        } else {
            Self::Line(cx.new(|cx| TextField::new(cx).with_label(field.label())))
        }
    }

    fn focus(&self, cx: &App) -> FocusHandle {
        match self {
            Self::Line(input) => input.read(cx).focus_handle(cx),
            Self::Area(input) => input.read(cx).focus_handle(cx),
        }
    }

    fn value<'a>(&self, cx: &'a App) -> &'a str {
        match self {
            Self::Line(input) => input.read(cx).text(),
            Self::Area(input) => input.read(cx).text(),
        }
    }

    fn set<T: 'static>(&self, value: &str, cx: &mut Context<T>) {
        match self {
            Self::Line(input) => input.update(cx, |control, cx| control.set_value(value, cx)),
            Self::Area(input) => input.update(cx, |control, cx| control.set_value(value, cx)),
        }
    }

    fn element(&self) -> AnyElement {
        match self {
            Self::Line(input) => input.clone().into_any_element(),
            Self::Area(input) => input.clone().into_any_element(),
        }
    }
}

pub(crate) struct MetadataPanel {
    pub(crate) view: View,
    selector: Entity<Select>,
    fields: BTreeMap<Field, Input>,
    mixed: BTreeSet<Field>,
    synced: Option<(u64, u64, u64, PhotoId, View)>,
    pub(crate) preset_dialog: Option<(Entity<Dialog>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl MetadataPanel {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Laika>) -> Self {
        let selector = cx.new(|_| {
            Select::controlled(
                "Metadata view",
                View::ALL
                    .into_iter()
                    .map(|(_, id, label)| OptionItem::new(id, label))
                    .collect(),
                Some(View::Default.id().into()),
            )
        });
        let mut subscriptions =
            vec![
                cx.subscribe(&selector, |app, _, event: &select::ValueChanged, cx| {
                    app.metadata_panel
                        .set_view(View::parse(event.0.as_deref()), cx);
                }),
            ];
        let fields = Field::ALL
            .iter()
            .copied()
            .filter(|field| super::SUPPORTED || matches!(field, Field::Title | Field::Caption))
            .map(|field| {
                let input = Input::new(field, cx);
                subscriptions.push(match &input {
                    Input::Line(input) => {
                        cx.subscribe(input, move |app, _, e: &text_field::InputChanged, cx| {
                            app.edit_metadata_field(field, &e.0, cx);
                        })
                    }
                    Input::Area(input) => {
                        cx.subscribe(input, move |app, _, e: &text_area::InputChanged, cx| {
                            app.edit_metadata_field(field, &e.0, cx);
                        })
                    }
                });
                subscriptions.push(cx.on_blur(&input.focus(cx), window, |app, _, cx| {
                    app.undo_log.end_text_edit();
                    cx.notify();
                }));
                (field, input)
            })
            .collect();
        Self {
            view: View::Default,
            selector,
            fields,
            mixed: BTreeSet::new(),
            synced: None,
            preset_dialog: None,
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn set_view(&mut self, view: View, cx: &mut Context<Laika>) {
        self.view = if super::SUPPORTED {
            view
        } else {
            View::Default
        };
        self.selector.update(cx, |selector, cx| {
            selector.set_value(Some(self.view.id().into()), cx)
        });
        cx.notify();
    }
}

impl Laika {
    fn metadata_targets(&self) -> Vec<PhotoId> {
        if super::SUPPORTED && self.module == Module::Library {
            self.selected_photos()
        } else if self.has_photos() {
            vec![self.selected]
        } else {
            Vec::new()
        }
    }

    pub(crate) fn sync_metadata_panel(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() || self.module != Module::Library {
            return;
        }
        let key = (
            self.generation,
            self.catalog.revision(),
            self.selection.revision(),
            self.selected,
            self.metadata_panel.view,
        );
        if self.metadata_panel.synced == Some(key) {
            return;
        }
        let ids = self.metadata_targets();
        let panel = &mut self.metadata_panel;
        panel.mixed.clear();
        for (&field, input) in &panel.fields {
            if !panel.view.includes(field) {
                continue;
            }
            let active = field.on_photo(self.catalog.photo(self.selected));
            let mixed = ids
                .iter()
                .any(|&id| field.on_photo(self.catalog.photo(id)) != active);
            if mixed {
                panel.mixed.insert(field);
            }
            input.set(if mixed { "" } else { active }, cx);
        }
        panel.synced = Some(key);
    }

    fn edit_metadata_field(&mut self, field: Field, value: &str, cx: &mut Context<Self>) {
        let targets = self.metadata_targets();
        let value = field.normalize(value);
        let changed: Vec<_> = targets
            .iter()
            .copied()
            .filter(|&id| field.differs(self.catalog.photo(id), &value))
            .collect();
        if changed.is_empty() {
            return;
        }
        let group = Some(crate::undo::Group::Metadata(field, targets));
        self.mark_photos(&changed, "edit metadata", group, cx, |photo| {
            field.set_on_photo(photo, value.clone())
        });
    }

    pub(crate) fn metadata_presets_menu(&self) -> Vec<MenuItem> {
        let mut menu = vec![MenuItem::new("new", "New metadata preset…")];
        for name in self.prefs.get(&METADATA_PRESETS).keys() {
            menu.push(
                MenuItem::new(format!("preset:{name}"), name.clone()).submenu(vec![
                    MenuItem::new(format!("apply:{name}"), "Apply to selection")
                        .disabled(!self.has_photos()),
                    MenuItem::new(format!("write:{name}"), "Apply and write to files")
                        .disabled(!self.has_photos()),
                    MenuItem::new(format!("edit:{name}"), "Edit preset…"),
                    MenuItem::new(format!("delete:{name}"), "Delete preset"),
                ]),
            );
        }
        menu
    }

    pub(crate) fn metadata_presets_chosen(&mut self, item: &str, cx: &mut Context<Self>) {
        if item == "new" {
            self.open_metadata_preset(None, cx);
            return;
        }
        let Some((command, name)) = item.split_once(':') else {
            return;
        };
        if !self.prefs.get(&METADATA_PRESETS).contains_key(name) {
            return;
        }
        match command {
            "apply" | "write" => self.apply_metadata_preset(name, command == "write", cx),
            "edit" => self.open_metadata_preset(Some(name), cx),
            "delete" => {
                self.change_preferences(cx, |prefs| {
                    prefs.edit(&METADATA_PRESETS).remove(name);
                });
            }
            _ => {}
        }
    }

    pub(crate) fn apply_metadata_preset(
        &mut self,
        name: &str,
        write_files: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(preset) = self.prefs.get(&METADATA_PRESETS).get(name).cloned() else {
            return;
        };
        let targets = self.metadata_targets();
        let changed: Vec<_> = targets
            .iter()
            .copied()
            .filter(|&id| preset.changes(self.catalog.photo(id)))
            .collect();
        if !changed.is_empty() {
            self.mark_photos(&changed, "apply metadata preset", None, cx, |photo| {
                preset.apply(photo)
            });
            self.show_notice(
                format!(
                    "Applied “{name}” to {} {}",
                    changed.len(),
                    if changed.len() == 1 {
                        "photo"
                    } else {
                        "photos"
                    }
                ),
                cx,
            );
        }
        if write_files {
            let writable: Vec<_> = targets
                .into_iter()
                .filter(|&id| {
                    let photo = self.catalog.photo(id);
                    crate::metadata::writable_path(photo).is_some()
                        && match self.metadata_status(photo) {
                            crate::metadata::Status::CatalogNewer => {
                                !self.auto_write_xmp || !changed.contains(&id)
                            }
                            crate::metadata::Status::Failed => true,
                            _ => false,
                        }
                })
                .collect();
            if writable.is_empty() && changed.is_empty() {
                self.show_notice("No selected files have changes ready to write.", cx);
            }
            self.save_metadata(writable, crate::xmp_sync::Overwrite::CatalogChanges, cx);
        }
    }

    fn open_metadata_preset(&mut self, existing: Option<&str>, cx: &mut Context<Self>) {
        if self.metadata_panel.preset_dialog.is_some() {
            return;
        }
        let preset = existing
            .and_then(|id| self.prefs.get(&METADATA_PRESETS).get(id).cloned())
            .unwrap_or_else(|| {
                let mut fields = Values::default();
                if self.has_photos() {
                    for &field in Field::ALL {
                        let value = field.on_photo(self.photo());
                        if !value.is_empty() {
                            fields.insert(field, value.into());
                        }
                    }
                }
                fields
            });
        let app = cx.weak_entity();
        let editing = existing.map(str::to_owned);
        let focus = self.focus.clone();
        let title = if editing.is_some() {
            "Edit metadata preset"
        } else {
            "New metadata preset"
        };
        let panel = cx.new(|cx| PresetEditor::new(app, editing, preset, cx));
        let input_focus = panel.read(cx).name.read(cx).focus_handle(cx);
        let dialog = cx.new(|_| {
            Dialog::with_content(title, move || panel.clone())
                .focus_stops(vec![input_focus])
                .return_focus_to(&focus)
        });
        let closed = cx.subscribe(&dialog, |app, _, event: &OpenChanged, cx| {
            if !event.0 {
                app.metadata_panel.preset_dialog = None;
                cx.notify();
            }
        });
        self.metadata_panel.preset_dialog = Some((dialog, closed));
        cx.notify();
    }

    pub(crate) fn render_metadata_fields(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        self.sync_metadata_panel(cx);
        let t = theme(cx);
        let p = palette(cx);
        let view = self.metadata_panel.view;
        let rows = Category::ALL
            .into_iter()
            .filter_map(|category| {
                let fields: Vec<_> = self
                    .metadata_panel
                    .fields
                    .iter()
                    .filter(|(field, _)| field.category() == category && view.includes(**field))
                    .map(|(&field, input)| {
                        div()
                            .id(field.id())
                            .debug_selector(move || format!("metadata-{}", field.id()))
                            .child(input.element())
                            .when(self.metadata_panel.mixed.contains(&field), |row| {
                                row.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .debug_selector(move || {
                                                    format!("metadata-mixed-{}", field.id())
                                                })
                                                .text_color(p.text_muted)
                                                .text_size(px(t.typography.caption))
                                                .child("Mixed"),
                                        )
                                        .child(
                                            Button::new("Clear on selection")
                                                .id(ui::id(&format!("clear-{}", field.id())))
                                                .size(Size::Small)
                                                .variant(Variant::Ghost)
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    app.edit_metadata_field(field, "", cx)
                                                })),
                                        ),
                                )
                            })
                    })
                    .collect();
                (!fields.is_empty()).then(|| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(t.spacing.small))
                        .when(view == View::Iptc, |group| {
                            group.child(
                                div()
                                    .text_color(p.text_muted)
                                    .text_size(px(t.typography.caption))
                                    .child(category.title()),
                            )
                        })
                        .children(fields)
                })
            })
            .collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            .when(super::SUPPORTED, |panel| {
                panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(t.spacing.small))
                        .child(
                            div()
                                .id("metadata-view")
                                .debug_selector(|| "metadata-view".into())
                                .flex_1()
                                .min_w(px(0.0))
                                .child(self.metadata_panel.selector.clone()),
                        )
                        .child(
                            Button::new("Presets")
                                .id(ui::id("metadata-presets"))
                                .size(Size::Small)
                                .variant(Variant::Outline)
                                .on_click(cx.listener(
                                    |app, event: &gpui_pre::ClickEvent, window, cx| {
                                        app.open_menu(
                                            MenuTarget::MetadataPresets,
                                            event.position(),
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                        ),
                )
            })
            .children(rows)
    }
}

struct PresetEditor {
    app: WeakEntity<Laika>,
    editing: Option<String>,
    name: Entity<TextField>,
    rows: Vec<(Field, Entity<Checkbox>, Input)>,
    error: Option<&'static str>,
}

impl PresetEditor {
    fn new(
        app: WeakEntity<Laika>,
        editing: Option<String>,
        values: Values,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            let mut input = TextField::new(cx).with_label("Preset name");
            input.set_value(editing.as_deref().unwrap_or_default(), cx);
            input.select_all();
            input
        });
        let rows = Field::ALL
            .iter()
            .map(|&field| {
                let checked = cx.new(|_| {
                    Checkbox::new(
                        format!("Include {}", field.label().to_lowercase()),
                        values.get(field).is_some(),
                    )
                });
                let input = Input::new(field, cx);
                input.set(values.get(field).unwrap_or_default(), cx);
                (field, checked, input)
            })
            .collect();
        Self {
            app,
            editing,
            name,
            rows,
            error: None,
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_owned();
        let mut fields = Values::default();
        for (field, include, input) in &self.rows {
            if include.read(cx).is_checked() {
                fields.insert(*field, field.normalize(input.value(cx)));
            }
        }
        self.error = if name.is_empty() {
            Some("Enter a preset name.")
        } else if fields.is_empty() {
            Some("Choose at least one field to include.")
        } else {
            let old = self.editing.clone();
            self.app
                .update(cx, move |app, cx| {
                    let folded = name.to_lowercase();
                    let duplicate = app
                        .prefs.get(&METADATA_PRESETS)
                        .keys()
                        .any(|key| Some(key) != old.as_ref() && key.to_lowercase() == folded);
                    if duplicate {
                        return Some("A metadata preset already uses that name.");
                    }
                    if app.change_preferences(cx, |prefs| {
                        if let Some(old) = old {
                            prefs.edit(&METADATA_PRESETS).remove(&old);
                        }
                        prefs.edit(&METADATA_PRESETS).insert(name, fields);
                    }) {
                        app.metadata_panel.preset_dialog = None;
                        cx.notify();
                    }
                    None
                })
                .unwrap_or(None)
        };
        cx.notify();
    }
}

impl Render for PresetEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let p = palette(cx);
        div().id("metadata-preset-editor").debug_selector(|| "metadata-preset-editor".into())
            .w(px(480.0)).flex().flex_col().gap(px(t.spacing.medium))
            .child(self.name.clone())
            .child(div().text_size(px(t.typography.caption)).text_color(p.text_muted)
                .child("Choose the fields the preset should change. Included empty fields clear their values."))
            .child(div().id("metadata-preset-fields").max_h(px(375.0)).overflow_y_scroll()
                .flex().flex_col().gap(px(t.spacing.medium))
                .children(self.rows.iter().map(|(field, include, input)| {
                    div().id(field.id()).flex().flex_col().gap(px(t.spacing.xsmall))
                        .child(include.clone()).child(input.element())
                })))
            .when_some(self.error, |panel, error| panel.child(div().text_color(p.text_muted).child(error)))
            .child(div().flex().justify_end().gap(px(t.spacing.small))
                .child(Button::new("Cancel").id(ui::id("cancel-metadata-preset")).variant(Variant::Outline)
                    .on_click(cx.listener(|_, _, window, cx| window.dispatch_action(Box::new(mkit::dialog::Dismiss), cx))))
                .child(Button::new("Save").id(ui::id("save-metadata-preset"))
                    .on_click(cx.listener(|panel, _, _, cx| panel.save(cx)))))
    }
}
