//! Import preferences with a last-used option for each value.

use gpui_pre::{AppContext, Context, Div, Entity, Subscription, Window, div, prelude::*, px};
use mkit::select::{OptionItem, Select, ValueChanged};
use serde_json::{Value, json};

use super::{Panel, Picker};
use crate::{filename, ingest::Naming, settings::*};

pub(super) struct PickerControl {
    options: Vec<OptionItem>,
    select: Entity<Select>,
    _subscription: Subscription,
}

impl Panel {
    pub(super) fn import_control(
        &mut self,
        def: &'static Definition,
        prefs: &Prefs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let value = def.json(prefs);
        let id = def.id;
        if matches!(def.kind, Kind::Path) {
            let (path, picker) = if id == IMPORT_SECOND_FOLDER.definition.id {
                (prefs.get(&IMPORT_SECOND_FOLDER), Picker::SecondImport)
            } else {
                (prefs.get(&IMPORT_DESTINATION), Picker::Import)
            };
            return self
                .path_row(path.as_deref(), picker, path.is_some(), cx)
                .when(path.is_none(), |row| {
                    row.child(self.note("Using the last import.", cx))
                });
        }
        if matches!(def.kind, Kind::Switch | Kind::Choice(_))
            || [
                IMPORT_DEVELOP_PRESET.definition.id,
                IMPORT_METADATA_PRESET.definition.id,
            ]
            .contains(&id)
        {
            return self.import_choice(def, prefs, value, window, cx);
        }
        let use_last = self.button(
            format!("settings-use-last-{id}"),
            "Use Last Import",
            value.is_null(),
            move |panel, _, cx| panel.save_picker_value(def, Value::Null, cx),
            cx,
        );
        let save_row = |save: Div| {
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.0))
                .child(save)
                .child(use_last)
        };
        if id == IMPORT_NAMING.definition.id {
            let saved = prefs
                .get(&IMPORT_NAMING)
                .as_ref()
                .unwrap_or(&Naming::Original);
            let template = self.text_field(id, "Filename template", saved.pattern(), cx);
            let custom = self.text_field("import-name-text", "Custom text", saved.prefix(), cx);
            return div().flex().flex_col().gap(px(8.0))
                .child(filename::editor(template.clone(), filename::FILE_TOKENS, cx))
                .child(custom.clone())
                .child(save_row(self.button("settings-import-save-template", "Save Template", false,
                    move |panel, _, cx| {
                        let pattern = template.read(cx).text().trim();
                        if pattern.is_empty() || !filename::valid(pattern, filename::FILE_TOKENS) {
                            panel.status = Some("Use the listed filename tokens.".into());
                            cx.notify();
                            return;
                        }
                        panel.save_picker_value(def, json!({"mode": "template", "pattern": pattern, "prefix": custom.read(cx).text()}), cx);
                    }, cx)))
                .when(value.is_null(), |row| row.child(self.note("Using the last import.", cx)));
        }
        let text = value
            .as_str()
            .map(str::to_owned)
            .or_else(|| value.as_u64().map(|n| n.to_string()))
            .unwrap_or_else(|| {
                if id == IMPORT_DATE_PATTERN.definition.id {
                    crate::ingest::DATED_PATTERN.into()
                } else {
                    String::new()
                }
            });
        let field = self.text_field(id, def.label, &text, cx);
        let control = if id == IMPORT_DATE_PATTERN.definition.id {
            filename::editor(field.clone(), filename::DATE_TOKENS, cx)
        } else {
            div().child(field.clone())
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(control)
            .child(save_row(self.button(
                format!("settings-save-{id}"),
                "Save Default",
                false,
                move |panel, _, cx| {
                    let text = field.read(cx).text().trim();
                    let value = if matches!(def.kind, Kind::Unsigned { .. }) {
                        let Ok(number) = text.parse::<u64>() else {
                            panel.status = Some(
                                "Enter a whole file size in KiB. Use zero for every size.".into(),
                            );
                            cx.notify();
                            return;
                        };
                        json!(number)
                    } else if id == IMPORT_DATE_PATTERN.definition.id
                        && !filename::valid_folder(text)
                    {
                        panel.status = Some(
                            "Use a relative dated folder pattern with the listed tokens.".into(),
                        );
                        cx.notify();
                        return;
                    } else {
                        json!(text)
                    };
                    panel.save_picker_value(def, value, cx);
                },
                cx,
            )))
            .when(value.is_null(), |row| {
                row.child(self.note("Using the last import.", cx))
            })
    }

    fn import_choice(
        &mut self,
        def: &'static Definition,
        prefs: &Prefs,
        current: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = def.id;
        let mut options = vec![OptionItem::new("last", "Use Last Import")];
        let selected = if def.kind == Kind::Switch {
            let (on, off) = if id == IMPORT_JPEG_ON_TOP.definition.id {
                ("JPEG on top", "RAW on top")
            } else {
                ("On", "Off")
            };
            options.extend([OptionItem::new("true", on), OptionItem::new("false", off)]);
            current
                .as_bool()
                .map_or_else(|| "last".into(), |on| on.to_string())
        } else {
            let choices = if id == IMPORT_MODE.definition.id {
                [("add", "Add"), ("copy", "Copy"), ("move", "Move")]
                    .map(|(id, name)| (id.into(), name.into()))
                    .to_vec()
            } else {
                let mut presets = vec![(String::new(), "None".into())];
                if id == IMPORT_DEVELOP_PRESET.definition.id {
                    if let Some(app) = self.owner.upgrade() {
                        presets.extend(app.read(cx).preset_options());
                    }
                } else {
                    presets.extend(
                        prefs
                            .get(&METADATA_PRESETS)
                            .keys()
                            .map(|name| (name.clone(), name.clone())),
                    );
                }
                presets
            };
            options.extend(
                choices
                    .into_iter()
                    .map(|(id, label)| OptionItem::new(format!("value:{id}"), label)),
            );
            current
                .as_str()
                .map_or_else(|| "last".into(), |value| format!("value:{value}"))
        };
        self.setting_picker(def, options, selected, "settings-import-option", window, cx)
    }

    pub(super) fn metadata_control(
        &mut self,
        def: &'static Definition,
        prefs: &Prefs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let id = def.id;
        let current = def.json(prefs);
        if [IMPORT_CREATOR.definition.id, IMPORT_COPYRIGHT.definition.id].contains(&id) {
            let input = self.text_field(id, def.label, current.as_str().unwrap_or_default(), cx);
            return Some(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(input.clone())
                    .child(self.button(
                        format!("settings-save-{id}"),
                        "Save",
                        false,
                        move |panel, _, cx| {
                            let text = input.read(cx).text().trim().to_owned();
                            panel.save_picker_value(
                                def,
                                json!((!text.is_empty()).then_some(text)),
                                cx,
                            );
                        },
                        cx,
                    )),
            );
        }
        use crate::metadata_policy::{KeywordStyle, Placement};
        let (options, value): (&[(&str, &str)], String) = if id == XMP_KEYWORD_STYLE.definition.id {
            (
                KeywordStyle::OPTIONS,
                format!("value:{}", current.as_str().unwrap_or("leaf")),
            )
        } else if [
            XMP_JPEG.definition.id,
            XMP_TIFF.definition.id,
            XMP_PNG.definition.id,
            XMP_DNG.definition.id,
        ]
        .contains(&id)
        {
            (
                Placement::OPTIONS,
                format!("value:{}", current.as_str().unwrap_or("automatic")),
            )
        } else if id == XMP_READ_AUTO.definition.id {
            (
                &[("false", "Ask"), ("true", "Read Automatically")],
                current.as_bool().unwrap_or(false).to_string(),
            )
        } else if id == ACCEPT_PLACE_NAMES.definition.id {
            (
                &[("false", "Ask"), ("true", "Accept")],
                current.as_bool().unwrap_or(false).to_string(),
            )
        } else if id == EXPORT_STRIP_LOCATION.definition.id {
            (
                &[
                    ("last", "Use Export Settings"),
                    ("false", "Keep Outside Private Places"),
                    ("true", "Strip Locations"),
                ],
                current
                    .as_bool()
                    .map_or("last".into(), |value| value.to_string()),
            )
        } else {
            return None;
        };
        let options = options
            .iter()
            .map(|&(id, label)| {
                let id = if matches!(id, "true" | "false" | "last") {
                    id.into()
                } else {
                    format!("value:{id}")
                };
                OptionItem::new(id, label)
            })
            .collect();
        Some(self.setting_picker(def, options, value, "settings-metadata-option", window, cx))
    }

    pub(in crate::preferences) fn setting_picker(
        &mut self,
        def: &'static Definition,
        mut options: Vec<OptionItem>,
        selected: String,
        selector: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = def.id;
        if !options.iter().any(|option| option.id == selected) {
            options.push(OptionItem::new(selected.clone(), "Preset unavailable").disabled(true));
        }
        let controls = &mut self.controls.import_choices;
        if controls
            .get(id)
            .is_none_or(|control| control.options != options)
        {
            let select = cx.new(|_| Select::controlled(def.label, options.clone(), None));
            let subscription =
                cx.subscribe_in(&select, window, move |panel, _, e: &ValueChanged, _, cx| {
                    let Some(id) = e.0.as_deref() else { return };
                    let value = match id {
                        "last" => Value::Null,
                        "true" => json!(true),
                        "false" => json!(false),
                        _ => json!(id.strip_prefix("value:").unwrap_or_default()),
                    };
                    panel.save_picker_value(def, value, cx);
                });
            controls.insert(
                id,
                PickerControl {
                    options,
                    select,
                    _subscription: subscription,
                },
            );
        }
        let select = controls[id].select.clone();
        if select.read(cx).value() != Some(&selected) {
            select.update(cx, |select, cx| select.set_value(Some(selected), cx));
        }
        div()
            .debug_selector(move || format!("{selector}-{id}"))
            .child(select)
    }

    fn save_picker_value(
        &mut self,
        def: &'static Definition,
        value: Value,
        cx: &mut Context<Self>,
    ) {
        if !def.set_json(&mut Prefs::default(), &value) {
            self.status = Some(format!("Enter a valid value for {}.", def.label));
            cx.notify();
            return;
        }
        let read_automatically = def.id == XMP_READ_AUTO.definition.id && value == json!(true);
        if self.write_scoped(cx, |prefs| {
            def.set_json(prefs, &value);
        }) && read_automatically
        {
            self.owner
                .update(cx, |app, cx| app.check_files(None, cx))
                .ok();
        }
    }
}
