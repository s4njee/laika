//! Saved sequences of Library and Develop commands shared by desktop and the CLI.

mod editor;
mod engine;
mod workspace;

use std::{collections::HashSet, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::shortcuts::Binding;
pub(crate) use engine::{Inputs, Plan};
pub(crate) use workspace::Workspace;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Workflow {
    pub id: String,
    pub name: String,
    pub steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<Binding>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Step {
    Develop {
        preset: String,
    },
    Keyword {
        keyword: String,
    },
    Export {
        preset: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<PathBuf>,
    },
    Move {
        collection: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Library {
    pub entries: Vec<Workflow>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Hooks {
    pub after_import: Option<String>,
    pub after_export: Option<String>,
}

#[derive(Clone, Copy)]
pub(crate) enum Trigger {
    Import,
    Export,
}

impl Hooks {
    pub(crate) fn get(&self, event: Trigger) -> Option<&str> {
        match event {
            Trigger::Import => self.after_import.as_deref(),
            Trigger::Export => self.after_export.as_deref(),
        }
    }
}

fn text(value: &str) -> bool {
    !value.trim().is_empty() && !value.chars().any(char::is_control)
}

impl Workflow {
    pub(crate) fn valid(&self) -> bool {
        uuid::Uuid::parse_str(&self.id).is_ok()
            && text(&self.name)
            && !self.steps.is_empty()
            && self.shortcut.as_ref().is_none_or(Binding::valid)
            && self.steps.iter().all(|step| match step {
                Step::Develop { preset } => text(preset),
                Step::Keyword { keyword } => text(keyword),
                Step::Export { preset, folder } => {
                    text(preset) && folder.as_ref().is_none_or(|path| path.is_absolute())
                }
                Step::Move { collection } => text(collection),
            })
    }
}

impl Library {
    pub(crate) fn get(&self, id: &str) -> Option<&Workflow> {
        self.entries.iter().find(|action| action.id == id)
    }

    pub(crate) fn find(&self, name: &str) -> Option<&Workflow> {
        self.get(name).or_else(|| {
            self.entries
                .iter()
                .find(|action| action.name.eq_ignore_ascii_case(name))
        })
    }

    pub(crate) fn valid(&self) -> bool {
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        let mut shortcuts: Vec<&Binding> = Vec::new();
        self.entries.iter().all(|action| {
            action.valid()
                && ids.insert(&action.id)
                && names.insert(action.name.trim().to_lowercase())
                && action.shortcut.as_ref().is_none_or(|key| {
                    if shortcuts.iter().any(|other| key.equivalent(other)) {
                        return false;
                    }
                    shortcuts.push(key);
                    true
                })
        })
    }

    /// Match an imported action by identity or name, preserving local actions and hook IDs.
    pub(crate) fn merge(&mut self, incoming: &Self) {
        for mut action in incoming.entries.iter().cloned() {
            let matching_id = self.entries.iter().position(|old| old.id == action.id);
            let matching_name = self
                .entries
                .iter()
                .position(|old| old.name.trim().eq_ignore_ascii_case(action.name.trim()));
            if matching_id
                .zip(matching_name)
                .is_some_and(|(id, name)| id != name)
            {
                continue;
            }
            let replaced = matching_id.or(matching_name);
            if action.shortcut.as_ref().is_some_and(|key| {
                self.entries.iter().enumerate().any(|(index, old)| {
                    Some(index) != replaced
                        && old
                            .shortcut
                            .as_ref()
                            .is_some_and(|other| other.equivalent(key))
                })
            }) {
                action.shortcut = None;
            }
            if let Some(index) = replaced {
                action.id.clone_from(&self.entries[index].id);
                self.entries[index] = action;
            } else {
                self.entries.push(action);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, gpui_pre::Action)]
#[action(namespace = laika, no_json)]
pub(crate) struct RunAction {
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, gpui_pre::Action)]
#[action(namespace = laika, no_json)]
pub(crate) struct RunMenuAction {
    pub id: String,
}

#[cfg(test)]
mod tests;
