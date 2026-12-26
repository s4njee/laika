//! Generate the desktop settings reference from the same definitions the app reads.

use std::{fmt::Write as _, path::Path};

use serde_json::Value;

use crate::{
    host::Platform,
    settings::{Apply, Definition, REGISTRY, Scope, Section},
};

pub(crate) fn update(path: &Path, check: bool) -> Result<(), String> {
    let reference = generate()?;
    if std::fs::read_to_string(path).is_ok_and(|saved| saved == reference) {
        return Ok(());
    }
    if check {
        return Err("The settings reference is out of date. Run cargo run --bin laika -- --write-settings-guide.".into());
    }
    std::fs::write(path, reference).map_err(|error| error.to_string())
}

fn generate() -> Result<String, String> {
    let mut text = String::from(concat!(
        "# Settings reference\n\n",
        "<!-- Generated from the settings registry. Run laika --write-settings-guide to update. -->\n\n",
        "Open Settings with ⌘, on macOS or Ctrl+, on Linux. Search for a setting by name or select a section. ",
        "The command palette can change switches and choices. Use This Catalog for values that apply only to the open catalog.\n\n",
        "Defaults below are the saved defaults before any catalog override or environment override. ",
        "Unset values follow the setting’s documented fallback. Platform names describe where each setting is supported by the registry.\n"
    ));
    for def in REGISTRY {
        if def.label.trim().is_empty() || def.help.trim().is_empty() {
            return Err(format!(
                "Setting {} requires a label and help text.",
                def.id
            ));
        }
    }
    for section in Section::VISIBLE.into_iter().chain([Section::Internal]) {
        let heading = if section == Section::Internal {
            "Internal state"
        } else {
            section.label()
        };
        write!(text, "\n## {heading}\n").unwrap();
        if let Some(intro) = section_intro(section) {
            write!(text, "\n{intro}\n").unwrap();
        }
        for def in REGISTRY
            .iter()
            .copied()
            .filter(|def| def.section == section)
        {
            write!(
                text,
                "\n### {}\n\n{}\n\n",
                def.label.trim(),
                def.help.trim()
            )
            .unwrap();
            let scope = match def.scope {
                Scope::App => "App",
                Scope::Catalog if section == Section::ThisCatalog => "This catalog",
                Scope::Catalog => "App default or catalog override",
                Scope::Workspace => "Workspace",
            };
            let apply = match def.apply {
                Apply::Live => "Live",
                Apply::Restart => "At next launch",
            };
            let platforms = def
                .platforms
                .iter()
                .map(|platform| match platform {
                    Platform::MacOs => "macOS",
                    Platform::Linux => "Linux",
                    Platform::Windows => "Windows",
                    Platform::Browser => "Browser",
                })
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                text,
                "Default · {} | {scope} | {apply} | {platforms} | {}",
                default_value(def),
                def.id
            )
            .unwrap();
        }
    }
    Ok(text)
}

fn default_value(def: &Definition) -> String {
    if def.id == crate::settings::UPDATE_CHANNEL.definition.id {
        return "Stable, or Nightly in a nightly build".into();
    }
    match (def.default_json)() {
        Value::Null => "Unset".into(),
        Value::Bool(true) => "On".into(),
        Value::Bool(false) => "Off".into(),
        Value::String(text) if text.is_empty() => "Empty text".into(),
        Value::String(text) => text,
        Value::Array(items) if items.is_empty() => "Empty list".into(),
        Value::Object(fields) if fields.is_empty() => "Empty object".into(),
        value => value.to_string(),
    }
}

fn section_intro(section: Section) -> Option<&'static str> {
    Some(match section {
        Section::General => {
            "Set startup behaviour, the app’s language and region, and catalog backup defaults. Use Export Settings or Import Settings to move settings and presets between machines."
        }
        Section::Files => {
            "Choose external editors and how Laika hands them finished photos or originals. Set the offline map archive here."
        }
        Section::Appearance => {
            "Set the interface theme, accessibility options, and which information appears in photo cells and Loupe."
        }
        Section::Library => {
            "Choose what happens as you review photos, navigate the catalog, and remove rejected entries."
        }
        Section::Develop => {
            "Set editing defaults, interaction behaviour, clipping indicators, and comparison layout."
        }
        Section::Performance => {
            "Choose rendering and cache limits for this machine. Storage shows how much disk space the stores currently use."
        }
        Section::Storage => {
            "Inspect disk use by store. Reveal or move a managed folder, purge its files, or use Set Limit to open the relevant limit in Performance or This Catalog."
        }
        Section::Import => {
            "Choose the starting values for the import sheet. Catalog overrides can keep separate destinations and import behaviour. Add watched folders and choose their presets and subfolder rules for the current catalog."
        }
        Section::Export => {
            "Choose the starting values for photo exports and how Laika hands off an exported file."
        }
        Section::Metadata => {
            "Choose how Laika writes XMP and manages keywords, capture time, and metadata in exported copies."
        }
        Section::Display => {
            "Choose display colour management, monitor overrides, and soft-proof settings."
        }
        Section::Privacy => {
            "Choose which features may use the network. Work offline pauses those requests. Preview Diagnostics reviews the local files before they are saved."
        }
        Section::Models => {
            "Review the size and licence of each local inference model, or delete its download. Removing a model pauses new analysis. The Models section manages downloads. Storage shows the similarity index for the open catalog."
        }
        Section::Advanced => {
            "Set diagnostic logging and the Lensfun location. This section identifies active environment overrides and lists experimental features that you can opt into."
        }
        Section::Keyboard => {
            "Choose a shortcut set, then search by command or key. Editing a built-in set creates a named copy. Export Set and Import Set transfer bindings between machines."
        }
        Section::ThisCatalog => {
            "Set overrides for the open catalog. Each row shows the effective value and its source. Use app default removes the override. Settings marked App default or catalog override in this reference are available here."
        }
        Section::Internal => {
            "These entries describe stored application state. Their values are recorded by Laika."
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_guide_is_current_and_all_settings_have_help() {
        let reference = generate().unwrap();
        assert_eq!(
            reference,
            include_str!("../docs/help/settings.md"),
            "run laika --write-settings-guide"
        );
        for def in REGISTRY {
            assert!(
                reference.contains(&format!(" | {}\n", def.id)),
                "{}",
                def.id
            );
        }
    }
}
