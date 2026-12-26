//! Settings archive controls and the import review shown before any writes.

use std::path::{Path, PathBuf};

use gpui_pre::{
    Context, FontWeight, IntoElement, PathPromptOptions, Window, div, prelude::*, px,
};

use super::{CONTEXT, CloseSettings, Panel, Snapshot};
use crate::{
    settings::transfer::{Archive, Group, Plan, archive_path},
    ui::{palette, theme},
};

pub(super) enum View {
    Export(Vec<Group>),
    Import {
        path: PathBuf,
        archive: Archive,
        plan: Plan,
        catalog: Option<String>,
    },
    Locations(Vec<(&'static str, PathBuf)>),
}

impl Panel {
    pub(super) fn transfer_controls(
        &self,
        state: &Snapshot,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let p = palette(cx);
        let t = theme(cx);
        let unavailable = self.transfer_busy || state.safe_mode;
        div()
            .p(px(t.spacing.medium))
            .bg(p.surface)
            .rounded(px(t.radii.medium))
            .border_1()
            .border_color(p.border)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(t.spacing.small))
            .child(self.button(
                "settings-export",
                "Export Settings…",
                unavailable,
                |panel, window, cx| {
                    let mut selected = Group::ALL.to_vec();
                    if !panel
                        .owner
                        .upgrade()
                        .is_some_and(|app| app.read(cx).db.is_some())
                    {
                        selected.retain(|group| *group != Group::Keywords);
                    }
                    panel.show_transfer(View::Export(selected), window, cx);
                },
                cx,
            ))
            .child(self.button(
                "settings-import",
                "Import Settings…",
                unavailable,
                |panel, _, cx| {
                    panel.pick_import(false, cx);
                },
                cx,
            ))
            .child(self.button(
                "settings-locations",
                "Settings Files…",
                false,
                |panel, window, cx| {
                    let mut paths = vec![
                        (
                            "App settings, metadata and external editors",
                            crate::prefs::default_path(),
                        ),
                        ("Export presets", crate::export::presets_path()),
                        ("Develop presets", crate::presets::presets_path()),
                    ];
                    if let Some(app) = panel.owner.upgrade()
                        && app.read(cx).db.is_some()
                    {
                        paths.push((
                            "Keyword sets in this catalog",
                            app.read(cx).catalog_path.clone(),
                        ));
                    }
                    panel.show_transfer(View::Locations(paths), window, cx);
                },
                cx,
            ))
    }

    fn show_transfer(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        self.status = None;
        self.transfer = Some(view);
        window.focus(&self.root_focus, cx);
        cx.notify();
    }

    pub(super) fn pick_import(&mut self, shortcuts_only: bool, cx: &mut Context<Self>) {
        if self.transfer_busy {
            return;
        }
        self.transfer_busy = true;
        self.status = None;
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(if shortcuts_only { "Import Shortcut Set" } else { "Import Settings" }.into()),
        });
        let background = cx.background_executor().clone();
        cx.spawn(async move |panel, cx| {
            let loaded = match answer.await {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        Some(
                            background
                                .spawn(async move {
                                    Archive::read(&path).and_then(|archive| if shortcuts_only { archive.only_shortcuts() } else { Ok(archive) }).map(|archive| (path, archive))
                                })
                                .await,
                        )
                    } else {
                        None
                    }
                }
                Ok(Ok(None)) => None,
                _ => Some(Err("The file picker could not be opened.".into())),
            };
            panel
                .update(cx, |panel, cx| {
                    panel.transfer_busy = false;
                    match loaded {
                        Some(Ok((path, archive))) => {
                            if let Some(owner) = panel.owner.upgrade() {
                                let app = owner.read(cx);
                                let catalog = (archive.has_keywords() && app.db.is_some())
                                    .then(|| app.catalog.name.clone());
                                match archive.plan(app) {
                                    Ok(plan) => {
                                        panel.transfer = Some(View::Import {
                                            path,
                                            archive,
                                            plan,
                                            catalog,
                                        });
                                        // Search controls are no longer in the element tree.
                                        if let Some(handle) = app.preferences {
                                            cx.defer(move |cx| {
                                                handle
                                                    .update(cx, |panel, window, cx| {
                                                        if matches!(
                                                            panel.transfer,
                                                            Some(View::Import { .. })
                                                        ) {
                                                            window.focus(&panel.root_focus, cx);
                                                        }
                                                    })
                                                    .ok();
                                            });
                                        }
                                    }
                                    Err(error) => {
                                        panel.status = Some(format!(
                                            "Couldn’t review the settings archive. {error}"
                                        ))
                                    }
                                }
                            }
                        }
                        Some(Err(error)) => {
                            panel.status =
                                Some(format!("Couldn’t open the settings archive. {error}"))
                        }
                        None => {}
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn pick_export(&mut self, cx: &mut Context<Self>) {
        let Some(View::Export(selected)) = self.transfer.as_ref() else {
            return;
        };
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let archive = match Archive::capture(owner.read(cx), selected) {
            Ok(archive) => archive,
            Err(error) => {
                self.status = Some(format!("Couldn’t read the settings to export. {error}"));
                cx.notify();
                return;
            }
        };
        self.save_archive(archive, "Laika.laikasettings", cx);
    }

    pub(super) fn export_shortcut_set(&mut self, cx: &mut Context<Self>) {
        let archive = Archive::shortcut_set(crate::shortcuts::active(cx));
        self.save_archive(archive, "Laika Shortcuts.laikasettings", cx);
    }

    fn save_archive(&mut self, archive: Archive, suggestion: &str, cx: &mut Context<Self>) {
        let start = crate::app_paths::user_dir();
        self.transfer_busy = true;
        let answer = cx.prompt_for_new_path(&start, Some(suggestion));
        let background = cx.background_executor().clone();
        cx.spawn(async move |panel, cx| {
            let written = match answer.await {
                Ok(Ok(Some(path))) => Some(
                    background
                        .spawn(async move { archive.write(&archive_path(path)) })
                        .await,
                ),
                Ok(Ok(None)) => None,
                _ => Some(Err("The file picker could not be opened.".into())),
            };
            panel
                .update(cx, |panel, cx| {
                    panel.transfer_busy = false;
                    panel.status = written.map(|result| match result {
                        Ok(()) => {
                            panel.transfer = None;
                            "Settings archive saved.".into()
                        }
                        Err(error) => format!("Couldn’t save the settings archive. {error}"),
                    });
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn apply_transfer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(View::Import {
            path,
            archive,
            plan,
            ..
        }) = self.transfer.take()
        else {
            return;
        };
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let app = owner.read(cx);
        match archive.plan(app) {
            Ok(refreshed) if refreshed.rows != plan.rows => {
                let catalog =
                    (archive.has_keywords() && app.db.is_some()).then(|| app.catalog.name.clone());
                self.transfer = Some(View::Import {
                    path,
                    archive,
                    plan: refreshed,
                    catalog,
                });
                self.status = Some("The destination changed. Review the updated import.".into());
                cx.notify();
                return;
            }
            Err(error) => {
                self.status = Some(format!("Couldn’t review the settings archive. {error}"));
                cx.notify();
                return;
            }
            Ok(_) => {}
        }
        self.status = Some(match owner.update(cx, |app, cx| plan.apply(app, cx)) {
            Ok(0) => "Settings imported.".into(),
            Ok(skipped) => format!("Settings imported. {skipped} entries skipped."),
            Err(error) => error,
        });
        self.controls.reset_text();
        cx.on_next_frame(window, |panel, window, cx| panel.focus_search(window, cx));
        cx.notify();
    }

    pub(super) fn render_transfer(&self, view: &View, cx: &Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let t = theme(cx);
        let (title, subtitle) = match view {
            View::Export(_) => (
                "Export Settings",
                "Choose what to include in the archive.".to_string(),
            ),
            View::Import { path, catalog, .. } => (
                "Review Settings Import",
                catalog.as_ref().map_or_else(
                    || path.display().to_string(),
                    |name| format!("{} · Keyword sets go to {name}", path.display()),
                ),
            ),
            View::Locations(_) => (
                "Settings Files",
                "The Laika shortcut set is built into the app.".to_string(),
            ),
        };
        let body = div()
            .id("settings-transfer-content")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .overflow_x_scroll()
            .flex()
            .flex_col()
            .gap(px(t.spacing.small));
        let (body, action) = match view {
            View::Export(groups) => {
                let body = body.children(Group::ALL.into_iter().map(|group| {
                    let selected = groups.contains(&group);
                    let has_catalog = self
                        .owner
                        .upgrade()
                        .is_some_and(|app| app.read(cx).db.is_some());
                    let label = if group == Group::Keywords && !has_catalog {
                        "Keyword sets · Open a catalog to include its sets".to_string()
                    } else if selected {
                        format!("✓ {}", group.label())
                    } else {
                        group.label().to_string()
                    };
                    self.button(
                        format!("settings-export-group-{}", group.id()),
                        label,
                        group == Group::Keywords && !has_catalog,
                        move |panel, _, cx| {
                            if let Some(View::Export(groups)) = &mut panel.transfer {
                                if groups.contains(&group) {
                                    groups.retain(|selected| *selected != group);
                                } else {
                                    groups.push(group);
                                }
                            }
                            cx.notify();
                        },
                        cx,
                    )
                }));
                let action = self.button(
                    "settings-export-save",
                    "Choose Destination…",
                    groups.is_empty() || self.transfer_busy,
                    |panel, _, cx| panel.pick_export(cx),
                    cx,
                );
                (body, Some(action))
            }
            View::Import { plan, .. } => {
                let body = body
                    .when(plan.rows.is_empty(), |body| {
                        body.child("This archive has no changes for this installation.")
                    })
                    .children(plan.rows.iter().enumerate().map(|(index, row)| {
                        div()
                            .debug_selector(move || format!("settings-import-row-{index}"))
                            .flex_none()
                            .bg(p.surface)
                            .rounded(px(t.radii.small))
                            .p(px(t.spacing.small))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                                "{} · {}",
                                row.group.label(),
                                row.label
                            )))
                            .child(div().text_color(p.text_muted).child(if row.skipped {
                                format!("Skip · {}", row.detail)
                            } else {
                                row.detail.clone()
                            }))
                    }));
                let action = self.button(
                    "settings-import-apply",
                    "Apply Changes",
                    !plan.has_changes(),
                    |panel, window, cx| {
                        panel.apply_transfer(window, cx);
                    },
                    cx,
                );
                (body, Some(action))
            }
            View::Locations(paths) => {
                let body = body.children(paths.iter().enumerate().map(|(index, (label, path))| {
                    let target = reveal_target(path);
                    div()
                        .flex_none()
                        .bg(p.surface)
                        .rounded(px(t.radii.small))
                        .p(px(t.spacing.small))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(t.spacing.small))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w(px(0.))
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(*label))
                                .child(
                                    div()
                                        .text_color(p.text_muted)
                                        .child(path.display().to_string()),
                                ),
                        )
                        .child(self.button(
                            format!("settings-location-reveal-{index}"),
                            "Reveal",
                            target.is_none(),
                            move |panel, _, cx| {
                                if let Some(path) = &target
                                    && let Err(error) = super::super::reveal(path.clone())
                                {
                                    panel.status =
                                        Some(format!("Couldn’t reveal the settings file. {error}"));
                                    cx.notify();
                                }
                            },
                            cx,
                        ))
                }));
                (body, None)
            }
        };
        div()
            .id("settings-transfer")
            .debug_selector(|| "settings-transfer".into())
            .key_context(CONTEXT)
            .track_focus(&self.root_focus)
            .on_action(cx.listener(|panel, _: &CloseSettings, window, cx| panel.close(window, cx)))
            .size_full()
            .bg(p.background)
            .text_color(p.text)
            .p(px(t.spacing.large))
            .gap(px(t.spacing.medium))
            .flex()
            .flex_col()
            .child(
                div()
                    .id("settings-transfer-heading")
                    .role(gpui_pre::accesskit::Role::Heading)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(t.typography.heading))
                    .child(title),
            )
            .child(div().text_color(p.text_muted).child(subtitle))
            .children(self.status.as_ref().map(|status| {
                div()
                    .id("settings-transfer-status")
                    .role(gpui_pre::accesskit::Role::Status)
                    .child(status.clone())
            }))
            .child(body)
            .child(
                div()
                    .flex()
                    .gap(px(t.spacing.small))
                    .justify_end()
                    .child(self.button(
                        "settings-transfer-close",
                        if action.is_some() { "Cancel" } else { "Done" },
                        false,
                        |panel, window, cx| panel.close(window, cx),
                        cx,
                    ))
                    .children(action),
            )
    }
}

fn reveal_target(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|candidate| !candidate.as_os_str().is_empty() && candidate.exists())
        .map(Path::to_path_buf)
}
