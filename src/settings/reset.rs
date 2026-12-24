//! A reset preview is also the set of changes the user authorized.

use serde_json::Value;

use super::{Definition, Prefs, Section};

#[derive(Clone)]
pub(crate) struct Change {
    pub definition: &'static Definition,
    pub before: Value,
    pub after: Value,
}

impl Change {
    pub fn app(
        definition: &'static Definition,
        prefs: &Prefs,
        stored: Option<&Value>,
    ) -> Option<Self> {
        let effective = (definition.read)(prefs);
        let after = (definition.default_json)();
        let invalid = stored.is_some_and(|raw| !(definition.decode)(&mut Prefs::default(), raw));
        (invalid || effective != after).then(|| Self {
            definition,
            before: stored.cloned().unwrap_or(effective),
            after,
        })
    }

    pub fn description(&self) -> String {
        format!("{} · {}", self.definition.label, self.values_description())
    }

    pub fn values_description(&self) -> String {
        format!(
            "{} → {}",
            value_label(self.definition, &self.before),
            value_label(self.definition, &self.after)
        )
    }

    pub fn apply(&self, prefs: &mut Prefs) {
        (self.definition.decode)(prefs, &self.after);
        prefs.edited.insert(self.definition.id);
    }
}

pub fn visible(def: &Definition) -> bool {
    def.available() && Section::VISIBLE.contains(&def.section)
}

fn value_label(def: &Definition, value: &Value) -> String {
    use super::*;
    if value.is_null() {
        return match def.id {
            id if id == AUTO_WRITE_XMP.definition.id => "Off",
            id if id == BACKUP_SCHEDULE.definition.id => "Weekly",
            id if id == BACKUP_FOLDER.definition.id => "Catalog folder",
            id if id.starts_with("import.") => "Last import",
            _ => "None",
        }
        .into();
    }
    match value {
        Value::Bool(true) => "On".into(),
        Value::Bool(false) => "Off".into(),
        Value::String(text) => text.clone(),
        Value::Array(values) if values.is_empty() => "Empty list".into(),
        Value::Array(values) if matches!(def.kind, Kind::Paths | Kind::LabelNames) => values
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", "),
        Value::Object(fields) => {
            if let Some(mode) = fields.get("mode").and_then(Value::as_str) {
                let mode = mode.replace('_', " ");
                fields
                    .get("path")
                    .or_else(|| fields.get("prefix"))
                    .and_then(Value::as_str)
                    .map_or_else(|| mode.clone(), |value| format!("{mode} ({value})"))
            } else {
                value.to_string()
            }
        }
        _ => value.to_string(),
    }
}

#[cfg(test)]
pub(crate) fn summary(changes: &[Change]) -> String {
    changes
        .iter()
        .map(Change::description)
        .collect::<Vec<_>>()
        .join("\n")
}
