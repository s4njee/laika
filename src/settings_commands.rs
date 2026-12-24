//! Settings actions shown in the desktop command palette.

use gpui_pre::{Context, Window};
use mkit::command_palette::CommandAction;
use serde_json::{Value, json};

use crate::{app::Laika, settings::*};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Edit {
    Set(Value),
    OpenSetting,
    ChooseIcc,
    EditHandoff(&'static str, Value),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Action {
    pub id: String,
    setting: &'static str,
    catalog: bool,
    label: String,
    edit: Edit,
}

impl Action {
    pub(super) fn command(&self) -> CommandAction {
        let def = definition(self.setting);
        let group = if self.catalog {
            "This Catalog"
        } else {
            def.section.label()
        };
        CommandAction::new(&self.id, &self.label)
            .group(format!("Settings · {group}"))
            .keywords(
                def.keywords
                    .iter()
                    .copied()
                    .chain([def.id, def.label, def.help, "settings"]),
            )
    }

    pub(super) fn apply(self, app: &mut Laika, window: &mut Window, cx: &mut Context<Laika>) {
        let def = definition(self.setting);
        match self.edit {
            Edit::OpenSetting if self.catalog => app.open_catalog_setting_at(def, cx),
            Edit::OpenSetting => app.open_settings_at(def.id, cx),
            Edit::ChooseIcc => app.choose_display_profile(cx),
            Edit::EditHandoff(field, value) => {
                let mut options = app.edit_in.options.to_json();
                options[field] = value;
                if app.change_preferences(cx, |prefs| {
                    def.set_json(prefs, &options);
                }) {
                    app.edit_in.options = app.prefs.value(&EDIT_OPTIONS).unwrap_or_default();
                }
            }
            Edit::Set(value) if self.catalog => {
                if app.db.is_some() && def.scope == Scope::Catalog {
                    app.change_catalog_preferences(cx, |prefs| {
                        def.set_json(prefs, &value);
                    });
                }
            }
            Edit::Set(value) => {
                let on = value.as_bool().unwrap_or_default();
                match def.id {
                    id if id == GPU.definition.id => app.set_gpu_preference(on, cx),
                    id if id == WORK_OFFLINE.definition.id => app.set_work_offline(on, cx),
                    id if id == UPDATE_AUTOMATIC.definition.id => app.set_automatic_updates(on, cx),
                    id if id == MAP_ONLINE.definition.id => app.set_map_consent(on, window, cx),
                    id if id == DISPLAY.definition.id => {
                        let preference = if value["mode"] == "srgb" {
                            DisplayPreference::Srgb
                        } else {
                            DisplayPreference::System
                        };
                        app.set_display_preference(preference, cx);
                    }
                    _ => {
                        app.change_preferences(cx, |prefs| {
                            def.set_json(prefs, &value);
                        });
                    }
                }
            }
        }
    }
}

fn definition(id: &str) -> &'static Definition {
    REGISTRY
        .iter()
        .copied()
        .find(|def| def.id == id)
        .expect("settings command uses a registered setting")
}

pub(super) fn all(app: &Laika) -> Vec<Action> {
    let catalog = app
        .db
        .as_ref()
        .map(|_| app.catalog.settings.resolve(&app.prefs));
    let mut result = Vec::new();
    for def in REGISTRY.iter().copied().filter(|def| reset::visible(def)) {
        if def.section != Section::ThisCatalog {
            result.extend(for_setting(def, &app.prefs, false));
        }
        if def.scope == Scope::Catalog
            && let Some(prefs) = &catalog
        {
            result.extend(for_setting(def, prefs, true));
        }
    }
    result
}

fn for_setting(def: &'static Definition, prefs: &Prefs, catalog: bool) -> Vec<Action> {
    let mut result = Vec::new();
    let mut push = |key: &str, mut label: String, edit| {
        let scope = if catalog { "catalog" } else { "app" };
        if catalog {
            label.push_str(" (This Catalog)");
        }
        result.push(Action {
            id: format!("setting:{scope}:{}:{key}", def.id),
            setting: def.id,
            catalog,
            label,
            edit,
        });
    };
    match def.kind {
        Kind::Switch => {
            let current = def.checked(prefs);
            for on in [true, false].into_iter().filter(|on| Some(*on) != current) {
                let verb = if on { "On" } else { "Off" };
                push(
                    &on.to_string(),
                    format!("Turn {verb} {}", title_case(def.label)),
                    Edit::Set(json!(on)),
                );
            }
            if def.optional && current.is_some() && def.section == Section::Import {
                push(
                    "default",
                    format!("{}: Use Last Import", def.label),
                    Edit::Set(Value::Null),
                );
            }
        }
        Kind::Choice(choices) => {
            for &choice in choices {
                if def.id == SAVE_COPY_FORMAT.definition.id
                    && !crate::export::FileType::from_id(choice).offered()
                {
                    continue;
                }
                push(
                    choice,
                    format!("{}: {}", def.label, choice_label(def, choice)),
                    Edit::Set(json!(choice)),
                );
            }
            if def.optional {
                let label = match def.section {
                    Section::Import => "Use Last Import",
                    Section::Export if def.id == SAVE_COPY_FORMAT.definition.id => "Use Preset",
                    Section::Export => "Use Preset or Last Export",
                    _ => "Use Default",
                };
                push(
                    "default",
                    format!("{}: {label}", def.label),
                    Edit::Set(Value::Null),
                );
            }
        }
        Kind::Object { choices, .. }
            if def.id == DISPLAY.definition.id || def.id == LAUNCH_CATALOG.definition.id =>
        {
            for &choice in choices {
                let edit = match choice {
                    "profile" => Edit::ChooseIcc,
                    "specific" => Edit::OpenSetting,
                    _ => Edit::Set(json!({ "mode": choice })),
                };
                let label = match choice {
                    "profile" => "Choose ICC Profile…".into(),
                    "specific" => "Choose Catalog…".into(),
                    _ => choice_label(def, choice),
                };
                push(choice, format!("{}: {label}", def.label), edit);
            }
        }
        Kind::Object { choices, .. } if def.id == IMPORT_NAMING.definition.id => {
            for &choice in choices {
                let naming = def.json(prefs);
                let label = format!("{}: {}", def.label, choice_label(def, choice));
                let edit = match choice {
                    "template" if naming["pattern"].as_str().is_none() => Edit::OpenSetting,
                    "template" => Edit::Set(naming),
                    "custom" if naming["prefix"].as_str().is_none_or(str::is_empty) => {
                        Edit::OpenSetting
                    }
                    "custom" => Edit::Set(json!({ "mode": "custom", "prefix": naming["prefix"] })),
                    _ => Edit::Set(json!({ "mode": choice })),
                };
                push(choice, label, edit);
            }
            push(
                "default",
                format!("{}: Use Last Import", def.label),
                Edit::Set(Value::Null),
            );
        }
        Kind::Object { .. } if def.id == EDIT_OPTIONS.definition.id => {
            for what in crate::external::What::ALL {
                push(
                    what.id(),
                    format!("Send to Editor: {}", what.label()),
                    Edit::EditHandoff("what", json!(what.id())),
                );
            }
            for colour in crate::imaging::output::ColorSpace::ALL {
                push(
                    colour.id(),
                    format!("Editor Colour Space: {}", colour.label()),
                    Edit::EditHandoff("space", json!(colour.id())),
                );
            }
            let options = prefs.value(&EDIT_OPTIONS).unwrap_or_default();
            let on = !options.sixteen_bit;
            let verb = if on { "On" } else { "Off" };
            push(
                "depth",
                format!("Turn {verb} 16-bit TIFF for Edit In"),
                Edit::EditHandoff("sixteen_bit", json!(on)),
            );
        }
        Kind::Text if def.id == GPU_ADAPTER.definition.id => {
            push("default", format!("{}: Automatic", def.label), Edit::Set(Value::Null));
            for (id, label) in crate::imaging::gpu::adapter_choices() {
                push(id, format!("{}: {label}", def.label), Edit::Set(json!(id)));
            }
            push("choose", format!("Choose {}…", def.label), Edit::OpenSetting);
        }
        Kind::Text if [
            EXPORT_PRESET.definition.id,
            SAVE_COPY_PRESET.definition.id,
            CLIPBOARD_PRESET.definition.id,
            ALBUM_ENCODING_PRESET.definition.id,
            IMPORT_DEVELOP_PRESET.definition.id,
            IMPORT_METADATA_PRESET.definition.id,
        ].contains(&def.id) => {
            push("choose", format!("Choose {}…", def.label), Edit::OpenSetting);
        }
        Kind::MonitorPreferences | Kind::InfoLines => {
            push("choose", format!("Configure {}…", def.label), Edit::OpenSetting);
        }
        _ => {}
    }
    result
}

fn choice_label(def: &Definition, choice: &str) -> String {
    use crate::region::*;
    if def.id == SAVE_COPY_FORMAT.definition.id {
        return crate::export::FileType::from_id(choice).label().into();
    }
    let names = match def.id {
        id if id == LAUNCH_WELCOME.definition.id => Welcome::OPTIONS,
        id if id == UI_LANGUAGE.definition.id => UiLanguage::OPTIONS,
        id if id == DATE_ORDER.definition.id => DateOrder::OPTIONS,
        id if id == TIME_FORMAT.definition.id => TimeFormat::OPTIONS,
        id if id == WEEK_START.definition.id => WeekStart::OPTIONS,
        id if id == DISTANCE_UNITS.definition.id => Distance::OPTIONS,
        id if id == ANNOTATION_FONTS.definition.id => crate::imaging::lettering::FontSource::OPTIONS,
        id if id == ALTITUDE_UNITS.definition.id => Altitude::OPTIONS,
        id if id == AUTO_ADVANCE.definition.id => crate::library_behavior::Advance::OPTIONS,
        id if id == TIMELINE_DAY_BOUNDARY.definition.id => {
            crate::library_behavior::DayBoundary::OPTIONS
        }
        id if id == RETURN_OPENS.definition.id || id == DOUBLE_CLICK_OPENS.definition.id => {
            crate::library_behavior::OpenPhoto::OPTIONS
        }
        id if id == DELETE_CONFIRMATION.definition.id => {
            crate::library_behavior::DeleteConfirmation::OPTIONS
        }
        id if id == REMOVE_FILL.definition.id => crate::imaging::retouch::Fill::OPTIONS,
        id if id == MERGE_PROJECTION.definition.id => crate::imaging::merge::Projection::OPTIONS,
        id if id == DEFAULT_SORT.definition.id => crate::app::Sort::OPTIONS,
        id if id == DEFAULT_LIBRARY_VIEW.definition.id => crate::app::LibraryView::OPTIONS,
        id if id == DRAG_PHOTO.definition.id || id == DRAG_PHOTO_ALT.definition.id => {
            crate::export::DragPhotoAs::OPTIONS
        }
        id if id == BACKUP_RETENTION.definition.id => {
            &[("count", "Keep by count"), ("age", "Keep by age")]
        }
        id if id == UPDATE_DELIVERY.definition.id => &[
            ("notify", "Notify only"),
            ("download", "Download and offer to install"),
        ],
        id if id == IMPORT_NAMING.definition.id => &[
            ("original", "Original filename"),
            ("date", "Date and original filename"),
            ("custom", "Custom prefix…"),
            ("template", "Filename template…"),
        ],
        _ => &[],
    };
    if let Some((_, label)) = names.iter().find(|(id, _)| *id == choice) {
        return (*label).into();
    }
    match choice {
        "srgb" => "sRGB".into(),
        "p3" => "Display P3".into(),
        "adobe-rgb" => "Adobe RGB".into(),
        "prophoto" => "ProPhoto RGB".into(),
        "finder" => crate::file_manager::LABEL.into(),
        "open" => "Open in Application".into(),
        "quit" if def.id == BACKUP_SCHEDULE.definition.id => "Every Time Laika Quits".into(),
        _ => title_case(&choice.replace(['_', '-'], " ")),
    }
}

fn title_case(value: &str) -> String {
    value
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .into_iter()
                .flat_map(char::to_uppercase)
                .chain(chars)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_palette_has_actions_for_every_visible_switch_and_choice() {
        let prefs = Prefs::default();
        for def in REGISTRY.iter().copied().filter(|def| reset::visible(def)) {
            let options = for_setting(def, &prefs, false);
            let has_value = |value: Value| {
                options
                    .iter()
                    .any(|action| action.edit == Edit::Set(value.clone()))
            };
            match def.kind {
                Kind::Switch => {
                    assert!(
                        has_value(json!(!def.checked(&prefs).unwrap_or(false))),
                        "{}",
                        def.id
                    );
                }
                Kind::Choice(choices) => {
                    for &choice in choices {
                        if def.id == EXPORT_WATERMARK.definition.id
                            && choice == "text"
                            && !cfg!(target_os = "macos")
                        {
                            continue;
                        }
                        assert!(has_value(json!(choice)), "{}: {choice}", def.id);
                    }
                }
                _ => continue,
            }
            if def.scope == Scope::Catalog {
                assert!(
                    for_setting(def, &prefs, true)
                        .iter()
                        .all(|action| action.catalog)
                );
                assert!(!for_setting(def, &prefs, true).is_empty(), "{}", def.id);
            }
        }
    }
}
