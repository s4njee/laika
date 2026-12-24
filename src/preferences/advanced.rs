//! Advanced settings and the source of their effective values.

use super::{Panel, Snapshot};
use crate::{runtime_options::EnvSwitch, settings::*};
use gpui_pre::{AnyElement, Context, Div, FontWeight, IntoElement, div, prelude::*, px};

#[derive(Clone, Copy)]
enum Override {
    Environment(EnvSwitch),
    Verbose,
}

fn preference_override(id: &str) -> Option<Override> {
    use EnvSwitch::*;
    let source = match id {
        id if id == GPU.definition.id => Gpu,
        id if id == DISPLAY.definition.id || id == DISPLAY_OVERRIDES.definition.id => Display,
        id if id == EDITOR.definition.id => Editor,
        id if id == LAUNCH_CATALOG.definition.id => Catalog,
        id if id == LENSFUN_FOLDER.definition.id => Lensfun,
        id if id == LOG_FOLDER.definition.id => Logs,
        id if id == FRAME_TIMING.definition.id => Timing,
        id if id == TILE_TRACING.definition.id => TileTrace,
        id if id == LOG_LEVEL.definition.id => return Some(Override::Verbose),
        _ => return None,
    };
    Some(Override::Environment(source))
}

fn environment_message(source: EnvSwitch, state: &Snapshot) -> (bool, String) {
    use EnvSwitch::*;
    let value = source.value();
    let name = source.name();
    let describe = |value: String| (true, format!("Overridden by {name} · {value}"));
    let path = |path: &std::ffi::OsStr| std::path::Path::new(path).display().to_string();

    match source {
        Gpu if crate::runtime_options::gpu_forced_off() => describe("GPU acceleration off".into()),
        Display if crate::runtime_options::display_forced_srgb() => describe("sRGB".into()),
        Editor if let Some(editor) = crate::external::override_editor() => {
            describe(editor.path.display().to_string())
        }
        Catalog if let Some((name, target)) = crate::runtime_options::catalog_override() => {
            if state.safe_mode {
                (false, format!("{name} is suspended in Safe Mode."))
            } else {
                (true, format!("Overridden by {name} · {}", target.display()))
            }
        }
        Lensfun
            if let Some(ref folder) = value
                && (std::path::Path::new(folder).is_dir()
                    || crate::imaging::lens::active_folder()
                        == Some(std::path::Path::new(folder))) =>
        {
            describe(path(folder))
        }
        Logs if let Some(ref location) = value => describe(path(location)),
        Timing if let Some(ref location) = value => describe(format!("On · {}", path(location))),
        TileTrace if value.is_some() => describe("On".into()),
        _ if value.is_some() => (false, format!("{name} was ignored. Check its value.")),
        _ => (false, name.into()),
    }
}

impl Panel {
    pub(super) fn runtime_note(
        &self,
        def: &Definition,
        state: &Snapshot,
        in_advanced: bool,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let source = preference_override(def.id)?;
        let (active, message) = match source {
            Override::Environment(source) => environment_message(source, state),
            Override::Verbose
                if crate::diagnostics::verbose_override()
                    && state
                        .prefs
                        .get(&LOG_LEVEL)
                        .parse::<log::LevelFilter>()
                        .is_ok_and(|level| level < log::LevelFilter::Debug) =>
            {
                (true, "Overridden by --verbose · Debug".into())
            }
            Override::Verbose => return None,
        };
        let present = match source {
            Override::Environment(EnvSwitch::Catalog) => {
                crate::runtime_options::catalog_override().is_some()
            }
            Override::Environment(source) => source.value().is_some(),
            _ => true,
        };
        if !in_advanced && !present {
            return None;
        }
        let id = def.id;
        Some(self.note(message, cx).debug_selector(move || {
            format!(
                "settings-runtime-{id}-{}",
                if active { "overridden" } else { "default" },
            )
        }))
    }

    pub(super) fn advanced_actions(&self, hidden: u8, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.0))
            .child(self.button(
                "settings-open-settings-file",
                "Open Settings File",
                false,
                |panel, _, cx| panel.open_settings_file(cx),
                cx,
            ))
            .child(self.button(
                "settings-advanced-reset-warnings",
                "Reset All Warnings",
                hidden == 0,
                |panel, _, cx| panel.restore_notices(u8::MAX, cx),
                cx,
            ))
    }

    pub(super) fn runtime_rows(
        &self,
        state: &Snapshot,
        terms: &[String],
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let t = crate::ui::theme(cx);
        let p = crate::ui::palette(cx);
        let mut rows = Vec::new();
        for (source, target, search) in [
            (
                EnvSwitch::Gpu,
                GPU.definition,
                "performance adapter off cpu",
            ),
            (
                EnvSwitch::Display,
                DISPLAY.definition,
                "display color srgb icc",
            ),
            (
                EnvSwitch::Editor,
                EDITOR.definition,
                "files edit in external editing",
            ),
            (
                EnvSwitch::Catalog,
                LAUNCH_CATALOG.definition,
                "startup catalog launch",
            ),
            (
                EnvSwitch::Logs,
                LOG_FOLDER.definition,
                "logs log folder open diagnostics",
            ),
        ] {
            let label = if source == EnvSwitch::Logs {
                "Log folder"
            } else {
                target.label
            };
            let haystack = format!("{label} {search} {}", source.name()).to_lowercase();
            if !terms.iter().all(|term| haystack.contains(term)) {
                continue;
            }
            let log_path =
                (source == EnvSwitch::Logs).then(crate::diagnostics::managed_log_directory);
            let mut row = div()
                .flex()
                .flex_col()
                .gap(px(t.spacing.small))
                .p(px(t.spacing.medium))
                .border_1()
                .border_color(p.border)
                .rounded(px(t.radii.medium))
                .debug_selector(move || format!("settings-environment-{}", source.name()))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                .children(self.runtime_note(target, state, true, cx));
            if let Some(path) = log_path {
                row = row
                    .child(self.note(path.display().to_string(), cx))
                    .child(self.button(
                        "settings-open-log-folder",
                        "Open Log Folder",
                        false,
                        |panel, _, cx| {
                            let folder = crate::diagnostics::managed_log_directory();
                            if folder.is_dir() {
                                cx.open_with_system(&folder);
                            } else {
                                panel.status = Some("The log folder is unavailable.".into());
                                cx.notify();
                            }
                        },
                        cx,
                    ));
            } else {
                row = row.child(self.button(
                    format!("settings-go-to-{}", target.id),
                    "Open Setting…",
                    false,
                    move |panel, window, cx| panel.go_to(target, window, cx),
                    cx,
                ));
            }
            rows.push(row.into_any_element());
        }
        rows
    }

    pub(super) fn lensfun_path_note(&self, cx: &Context<Self>) -> Div {
        self.note(
            crate::imaging::lens::active_folder().map_or_else(
                || "The active database is selected at launch.".into(),
                |path| format!("Loaded from {}", path.display()),
            ),
            cx,
        )
    }

    fn open_settings_file(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let app = owner.read(cx);
        let persistent = app.prefs_enabled;
        #[cfg(test)]
        let path = app
            .test_preferences_path
            .clone()
            .unwrap_or_else(crate::prefs::default_path);
        #[cfg(not(test))]
        let path = crate::prefs::default_path();
        if path.is_file() {
            cx.open_with_system(&path);
        } else if persistent {
            match Prefs::modify(&path, |_| {}) {
                Ok(_) => cx.open_with_system(&path),
                Err(error) => {
                    self.status = Some(format!("Couldn’t open the settings file. {error}"))
                }
            }
        } else {
            self.status = Some(
                "No saved settings file is available. This session’s settings are temporary."
                    .into(),
            );
        }
        cx.notify();
    }
}
