//! Portable shortcut sets and validation against the same focus stacks used by GPUI tests.

#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::collections::BTreeSet;
use std::{collections::BTreeMap, sync::LazyLock};

use gpui_pre::{KeyBindingContextPredicate, KeyContext, Keystroke};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use serde::{Deserialize, Serialize};

use super::{Command, Platform, Scope};

pub(crate) const LAIKA: &str = "Laika";
pub(crate) const LIGHTROOM: &str = "Lightroom-style";
const MAX_SETS: usize = 128;
pub(crate) const MAX_KEYS: usize = 12;
const MAX_NAME: usize = 80;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    any(target_os = "macos", target_os = "linux"),
    derive(Serialize, Deserialize),
    serde(rename_all = "snake_case")
)]
enum Style {
    #[default]
    Laika,
    Lightroom,
}

impl Style {
    fn bindings(self, command: Command) -> Vec<Binding> {
        let mut result: Vec<_> = command
            .definition()
            .1
            .iter()
            .map(|key| Binding {
                macos: key.mac.unwrap_or(key.common).into(),
                linux: key.common.into(),
            })
            .collect();
        if self == Self::Lightroom {
            let extra = match command {
                Command::ShowLibrary => "secondary-alt-1",
                Command::ShowDevelop => "secondary-alt-2",
                Command::ToggleBefore => "y",
                _ => return result,
            };
            result.push(Binding::same(extra));
        }
        result
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    any(target_os = "macos", target_os = "linux"),
    derive(Serialize, Deserialize),
    serde(deny_unknown_fields)
)]
pub(crate) struct Binding {
    macos: String,
    linux: String,
}

impl Binding {
    fn same(key: &str) -> Self {
        Self {
            macos: key.into(),
            linux: key.into(),
        }
    }

    pub(crate) fn key(&self, platform: Platform) -> String {
        platform.binding(match platform {
            Platform::Mac => &self.macos,
            Platform::Pc => &self.linux,
        })
    }

    pub(crate) fn label(&self, platform: Platform) -> String {
        super::format_key(&self.key(platform), platform)
    }

    pub(crate) fn record(key: &Keystroke, platform: Platform) -> Option<Self> {
        let modifiers = key.modifiers;
        let secondary = match platform {
            Platform::Mac => modifiers.platform && !modifiers.control,
            Platform::Pc => modifiers.control && !modifiers.platform,
        };
        let mut parts = Vec::new();
        if secondary {
            parts.push("secondary");
        } else {
            if modifiers.control {
                parts.push("ctrl");
            }
            if modifiers.platform {
                parts.push("super");
            }
        }
        if modifiers.alt {
            parts.push("alt");
        }
        if modifiers.shift {
            parts.push("shift");
        }
        if modifiers.function {
            parts.push("fn");
        }
        parts.push(&key.key);
        let binding = Self::same(&parts.join("-"));
        binding.valid().then_some(binding)
    }

    pub(crate) fn valid(&self) -> bool {
        [&self.macos, &self.linux].into_iter().all(|key| {
            !key.is_empty()
                && key.len() <= 100
                && !key.contains(|c: char| c.is_whitespace() || c.is_control())
        }) && Platform::ALL.into_iter().all(|platform| {
            Keystroke::parse(&self.key(platform)).is_ok_and(|key| {
                !matches!(
                    key.key.as_str(),
                    "" | "shift"
                        | "control"
                        | "ctrl"
                        | "alt"
                        | "platform"
                        | "function"
                        | "meta"
                        | "super"
                        | "capslock"
                )
            })
        })
    }

    pub(crate) fn matches(&self, key: &Keystroke, platform: Platform) -> bool {
        Keystroke::parse(&self.key(platform)).is_ok_and(|binding| same_key(&binding, key))
    }

    pub(crate) fn equivalent(&self, other: &Self) -> bool {
        Platform::ALL.into_iter().any(|platform| {
            Keystroke::parse(&self.key(platform)).is_ok_and(|key| other.matches(&key, platform))
        })
    }
}

fn same_key(a: &Keystroke, b: &Keystroke) -> bool {
    a.key.eq_ignore_ascii_case(&b.key) && a.modifiers == b.modifiers
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    any(target_os = "macos", target_os = "linux"),
    derive(Serialize, Deserialize),
    serde(deny_unknown_fields)
)]
struct UserSet {
    base: Style,
    bindings: BTreeMap<String, Vec<Binding>>,
}

impl UserSet {
    fn bindings(&self, command: Command) -> Vec<Binding> {
        self.bindings
            .get(command.id())
            .cloned()
            .unwrap_or_else(|| self.base.bindings(command))
    }

    fn update(&mut self, command: Command, keys: Vec<Binding>) {
        if keys == self.base.bindings(command) {
            self.bindings.remove(command.id());
        } else {
            self.bindings.insert(command.id().into(), keys);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    any(target_os = "macos", target_os = "linux"),
    derive(Serialize, Deserialize),
    serde(deny_unknown_fields)
)]
pub(crate) struct Keymaps {
    active: String,
    sets: BTreeMap<String, UserSet>,
}

pub(crate) static DEFAULT: LazyLock<Keymaps> = LazyLock::new(Keymaps::default);

impl Default for Keymaps {
    fn default() -> Self {
        Self {
            active: LAIKA.into(),
            sets: BTreeMap::new(),
        }
    }
}

fn style(name: &str) -> Option<Style> {
    match name {
        LAIKA => Some(Style::Laika),
        LIGHTROOM => Some(Style::Lightroom),
        _ => None,
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name.chars().count() <= MAX_NAME
        && !name.chars().any(char::is_control)
}

impl Keymaps {
    pub(crate) fn active(&self) -> &str {
        &self.active
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        [LAIKA, LIGHTROOM]
            .into_iter()
            .chain(self.sets.keys().map(String::as_str))
    }

    pub(crate) fn select(&mut self, name: &str) -> bool {
        if style(name).is_none() && !self.sets.contains_key(name) {
            return false;
        }
        self.active = name.into();
        true
    }

    pub(crate) fn bindings(&self, command: Command) -> Vec<Binding> {
        self.sets.get(self.active()).map_or_else(
            || style(self.active()).unwrap_or_default().bindings(command),
            |set| set.bindings(command),
        )
    }

    pub(crate) fn base_bindings(&self, command: Command) -> Vec<Binding> {
        self.sets
            .get(self.active())
            .map_or_else(|| style(self.active()).unwrap_or_default(), |set| set.base)
            .bindings(command)
    }

    pub(crate) fn changed(&self, command: Command) -> bool {
        self.sets
            .get(self.active())
            .is_some_and(|set| set.bindings.contains_key(command.id()))
    }

    pub(crate) fn has_changes(&self) -> bool {
        self.sets
            .get(self.active())
            .is_some_and(|set| !set.bindings.is_empty())
    }

    fn has_name(&self, name: &str) -> bool {
        let folded = name.to_lowercase();
        self.names()
            .any(|existing| existing.to_lowercase() == folded)
    }

    fn unique_name(&self, name: &str, suffix: &str) -> String {
        (1..)
            .map(|number| suffixed_name(name, suffix, number))
            .find(|candidate| !self.has_name(candidate))
            .expect("a free name")
    }

    pub(crate) fn copy_name(&self) -> String {
        self.unique_name(self.active(), "Copy")
    }

    pub(crate) fn duplicate(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if !valid_name(name) {
            return Err("Enter a shortcut set name of up to 80 characters.".into());
        }
        if self.has_name(name) {
            return Err("A shortcut set already has that name.".into());
        }
        if self.sets.len() >= MAX_SETS {
            return Err("The shortcut set library is full.".into());
        }
        let set = self
            .sets
            .get(self.active())
            .cloned()
            .unwrap_or_else(|| UserSet {
                base: style(self.active()).unwrap_or_default(),
                bindings: BTreeMap::new(),
            });
        self.sets.insert(name.into(), set);
        self.active = name.into();
        Ok(())
    }

    pub(crate) fn reset_set(&mut self) {
        if let Some(set) = self.sets.get_mut(&self.active) {
            set.bindings.clear();
        }
    }

    pub(crate) fn conflicts(&self, command: Command, keys: &[Binding]) -> Vec<Command> {
        Command::ALL
            .iter()
            .copied()
            .filter(|other| {
                *other != command
                    && contexts_overlap(command.definition().0, other.definition().0)
                    && self
                        .bindings(*other)
                        .iter()
                        .any(|binding| keys.iter().any(|key| key.equivalent(binding)))
            })
            .collect()
    }

    pub(crate) fn assign(
        &mut self,
        command: Command,
        keys: Vec<Binding>,
        reassign: bool,
    ) -> Result<(), String> {
        if keys.len() > MAX_KEYS
            || keys.iter().enumerate().any(|(index, key)| {
                !key.valid() || keys[..index].iter().any(|other| key.equivalent(other))
            })
        {
            return Err("Use up to 12 distinct shortcuts per command.".into());
        }
        let conflicts = self.conflicts(command, &keys);
        if !reassign && !conflicts.is_empty() {
            return Err("A shortcut is already assigned in this context.".into());
        }
        if self.bindings(command) == keys {
            return Ok(());
        }
        if !self.sets.contains_key(&self.active) {
            self.duplicate(&self.copy_name())?;
        }
        let set = self.sets.get_mut(&self.active).expect("an editable set");
        for other in conflicts {
            let retained = set
                .bindings(other)
                .into_iter()
                .filter(|binding| !keys.iter().any(|key| key.equivalent(binding)))
                .collect();
            set.update(other, retained);
        }
        set.update(command, keys);
        Ok(())
    }

    pub(crate) fn active_only(&self) -> Self {
        Self {
            active: self.active.clone(),
            sets: self
                .sets
                .get(&self.active)
                .cloned()
                .into_iter()
                .map(|set| (self.active.clone(), set))
                .collect(),
        }
    }

    /// Reuse identical sets, and give an imported set its own name if a local set differs.
    pub(crate) fn merge(&mut self, incoming: &Self) -> Result<Vec<(String, String)>, String> {
        let mut added = Vec::new();
        let mut active = incoming.active.clone();
        for (name, set) in &incoming.sets {
            let existing = std::iter::once(name.clone())
                .chain((1..=MAX_SETS).map(|number| suffixed_name(name, "(Imported)", number)))
                .find(|candidate| self.sets.get(candidate) == Some(set));
            let dest = if let Some(matched) = existing {
                matched
            } else {
                if self.sets.len() >= MAX_SETS {
                    return Err("The shortcut set library is full.".into());
                }
                let dest = if self.has_name(name) {
                    self.unique_name(name, "(Imported)")
                } else {
                    name.clone()
                };
                self.sets.insert(dest.clone(), set.clone());
                added.push((name.clone(), dest.clone()));
                dest
            };
            if name == &incoming.active {
                active = dest;
            }
        }
        self.select(&active);
        Ok(added)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn checked(value: &serde_json::Value) -> Option<Self> {
        let maps: Self = serde_json::from_value(value.clone()).ok()?;
        if maps.sets.len() > MAX_SETS || !maps.names().any(|name| name == maps.active) {
            return None;
        }
        let mut names = BTreeSet::from([LAIKA.to_lowercase(), LIGHTROOM.to_lowercase()]);
        for (name, set) in &maps.sets {
            if !valid_name(name) || !names.insert(name.to_lowercase()) || !valid_set(set) {
                return None;
            }
        }
        Some(maps)
    }
}

fn suffixed_name(name: &str, suffix: &str, number: usize) -> String {
    let ending = if number == 1 {
        format!(" {suffix}")
    } else {
        format!(" {suffix} {number}")
    };
    let root: String = name
        .chars()
        .take(MAX_NAME - ending.chars().count())
        .collect();
    format!("{root}{ending}")
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    fn keyboard_builtins_are_valid_and_capture_primary_modifiers_portably() {
        for base in [Style::Laika, Style::Lightroom] {
            assert!(valid_set(&UserSet {
                base,
                bindings: BTreeMap::new()
            }));
        }
        let mut maps = Keymaps::default();
        assert!(maps.select(LIGHTROOM));
        assert_eq!(
            maps.bindings(Command::ToggleBefore).last(),
            Some(&Binding::same("y"))
        );
        let extra = maps.bindings(Command::ShowLibrary).pop().unwrap();
        assert_eq!(extra.key(Platform::Mac), "cmd-alt-1");
        assert_eq!(extra.key(Platform::Pc), "ctrl-alt-1");
        for (platform, chord) in [(Platform::Mac, "cmd-alt-1"), (Platform::Pc, "ctrl-alt-1")] {
            assert_eq!(
                Binding::record(&Keystroke::parse(chord).unwrap(), platform),
                Some(extra.clone())
            );
        }
        assert!(Binding::record(&Keystroke::parse("shift").unwrap(), Platform::CURRENT).is_none());
    }

    #[test]
    fn keyboard_conflicts_respect_focus_and_reassign_only_matching_alternates() {
        let mut maps = Keymaps::default();
        let s = Binding::same("s");
        let h = Binding::same("h");
        assert!(
            maps.conflicts(Command::ToggleStack, std::slice::from_ref(&s))
                .is_empty()
        );
        let conflicts = maps.conflicts(Command::TogglePick, std::slice::from_ref(&s));
        assert!(conflicts.contains(&Command::ToggleStack));
        assert!(conflicts.contains(&Command::ToggleSoftProofing));
        maps.assign(Command::ToggleStack, vec![s.clone(), h.clone()], false)
            .unwrap();
        assert!(
            maps.assign(Command::TogglePick, vec![s.clone()], false)
                .is_err()
        );
        maps.assign(Command::TogglePick, vec![s], true).unwrap();
        assert_eq!(maps.bindings(Command::ToggleStack), vec![h]);
        assert!(maps.bindings(Command::ToggleSoftProofing).is_empty());

        let pick = maps.base_bindings(Command::TogglePick);
        maps.assign(Command::TogglePick, pick.clone(), false)
            .unwrap();
        assert!(!maps.changed(Command::TogglePick));
        maps.reset_set();
        assert_eq!(maps.bindings(Command::TogglePick), pick);
        assert_eq!(
            maps.bindings(Command::ToggleSoftProofing),
            vec![Binding::same("s")]
        );
        assert!(!maps.has_changes());
    }

    #[test]
    fn keyboard_import_preserves_local_sets_and_reuses_imported_copy() {
        let name = "É".repeat(MAX_NAME);
        let mut incoming = Keymaps::default();
        incoming.duplicate(&name).unwrap();
        incoming
            .assign(Command::TogglePick, vec![Binding::same("h")], false)
            .unwrap();
        incoming.duplicate("Other").unwrap();
        assert!(incoming.select(&name));
        let wire = serde_json::to_value(incoming.active_only()).unwrap();
        let incoming = Keymaps::checked(&wire).expect("valid portable shortcut set");
        assert!(!incoming.names().any(|name| name == "Other"));

        let mut local = Keymaps::default();
        local.duplicate(&name).unwrap();
        let added = local.merge(&incoming).unwrap();
        assert_eq!(added.len(), 1);
        let copy = local.active().to_owned();
        assert_eq!(copy.chars().count(), MAX_NAME);
        assert!(copy.ends_with(" (Imported)"));
        assert_eq!(
            local.bindings(Command::TogglePick),
            vec![Binding::same("h")]
        );
        assert!(local.select(&name));
        assert_eq!(
            local.bindings(Command::TogglePick),
            vec![Binding::same("p")]
        );
        assert!(local.merge(&incoming).unwrap().is_empty());
        assert_eq!(local.active(), copy);
    }
}

fn valid_set(set: &UserSet) -> bool {
    if set.bindings.iter().any(|(id, bindings)| {
        Command::by_id(id).is_none()
            || bindings.len() > MAX_KEYS
            || bindings.iter().any(|binding| !binding.valid())
    }) {
        return false;
    }
    for platform in Platform::ALL {
        let mut used: BTreeMap<String, Vec<(Keystroke, Scope)>> = BTreeMap::new();
        for &command in Command::ALL {
            let scope = command.definition().0;
            for binding in set.bindings(command) {
                let Ok(key) = Keystroke::parse(&binding.key(platform)) else {
                    return false;
                };
                let entries = used.entry(key.key.to_ascii_lowercase()).or_default();
                if entries
                    .iter()
                    .any(|(prior, other)| same_key(prior, &key) && contexts_overlap(scope, *other))
                {
                    return false;
                }
                entries.push((key, scope));
            }
        }
    }
    true
}

// One shared focus matrix for the editor, imports and the registry uniqueness test.
pub(super) const CONTEXTS: &[&[&str]] = &[
    &["Laika"],
    &["Laika LaikaDevelop", "Viewport"],
    &["Laika LaikaDevelop", "TextField"],
    &["Laika LaikaSurvey"],
    &["Laika LaikaCull"],
    &["Laika LaikaAlbum"],
    &["Laika LaikaAlbum", "TextField"],
    &["Laika LaikaAlbum", "TextArea"],
    &["Laika LaikaStack", "Viewport"],
    &["Laika LaikaTimeline LaikaStack"],
    &["Laika LaikaTimeline LaikaStack", "TimelineCalendar"],
    &["Laika", "CurveEditor"],
    &["Laika", "Viewport"],
    &["Laika", "TextField"],
    &["Laika", "TagInput"],
    &["Laika", "SearchField"],
    &["Laika", "ScrubbableNumberField"],
    &["Laika", "ContextMenu"],
    &["Laika", "Dialog"],
    &["Laika", "Dialog", "TextField"],
];

pub(super) fn scope_matches(scope: Scope, stack: &[KeyContext]) -> bool {
    let predicate =
        KeyBindingContextPredicate::parse(scope.predicate()).expect("registered focus predicate");
    (1..=stack.len()).any(|depth| predicate.eval_inner(&stack[..depth], stack))
}

fn contexts_overlap(one: Scope, two: Scope) -> bool {
    static MASKS: LazyLock<BTreeMap<Scope, u32>> = LazyLock::new(|| {
        let contexts: Vec<Vec<_>> = CONTEXTS
            .iter()
            .map(|path| {
                path.iter()
                    .map(|context| KeyContext::parse(context).expect("registered focus context"))
                    .collect()
            })
            .collect();
        Command::ALL
            .iter()
            .map(|command| {
                let scope = command.definition().0;
                let mask = contexts
                    .iter()
                    .enumerate()
                    .filter(|(_, stack)| scope_matches(scope, stack))
                    .fold(0, |mask, (index, _)| mask | 1 << index);
                (scope, mask)
            })
            .collect()
    });
    MASKS[&one] & MASKS[&two] != 0
}
