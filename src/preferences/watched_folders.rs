//! Controls for the current catalog's watched folders.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use gpui_pre::{
    AppContext, Context, Div, Entity, FontWeight, PathPromptOptions, Subscription, div, prelude::*,
    px,
};
use mkit::select::{OptionItem, Select, ValueChanged};

use super::Panel;
use crate::{
    app::Laika,
    folders::WatchFolder,
    settings::METADATA_PRESETS,
    ui::{palette, theme},
};

#[derive(Default)]
pub(super) struct Watches {
    selects: HashMap<(PathBuf, Preset), WatchSelect>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Preset {
    Develop,
    Metadata,
}

impl Preset {
    fn label(self) -> &'static str {
        match self {
            Self::Develop => "Develop preset",
            Self::Metadata => "Metadata preset",
        }
    }
}

struct WatchSelect {
    options: Vec<OptionItem>,
    select: Entity<Select>,
    _subscription: Subscription,
}

impl Panel {
    pub(super) fn watched_folders_control(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(app) = self.owner.upgrade() else {
            return div();
        };
        let (cfg, develop, metadata, catalog, reviews) = {
            let app = app.read(cx);
            if app.db.is_none() || app.sample_session.is_some() {
                return self.note("Open a catalog to watch folders.", cx);
            }
            (
                app.folder_watch_settings(),
                app.preset_options(),
                app.prefs
                    .get(&METADATA_PRESETS)
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>(),
                app.catalog.name.clone(),
                app.folder_watch_reviews(),
            )
        };
        self.controls
            .watches
            .selects
            .retain(|(path, _), _| cfg.folders.iter().any(|folder| &folder.path == path));
        let rows: Vec<_> = cfg
            .folders
            .iter()
            .map(|folder| {
                let offline = app.read(cx).watch_folder_offline(&folder.path);
                self.watch_row(folder, &develop, &metadata, offline, cx)
            })
            .collect();
        let paused = cfg.paused;
        div()
            .flex()
            .flex_col()
            .gap(px(theme(cx).spacing.small))
            .child(self.note(format!("Catalog · {catalog}"), cx))
            .when(rows.is_empty(), |e| {
                e.child(self.note("No watched folders.", cx))
            })
            .children(rows)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(self.button(
                        "settings-add-watched-folder",
                        "Add Folder…",
                        false,
                        |panel, _, cx| panel.pick_watch_folder(cx),
                        cx,
                    ))
                    .child(self.button(
                        "settings-pause-watched-folders",
                        if paused {
                            "Resume Watching"
                        } else {
                            "Pause All Watching"
                        },
                        cfg.folders.is_empty(),
                        move |panel, _, cx| {
                            panel
                                .owner
                                .update(cx, |app, cx| {
                                    app.edit_folder_watches(cx, |config| config.paused = !paused)
                                })
                                .ok();
                            cx.notify();
                        },
                        cx,
                    ))
                    .when(reviews > 0, |row| {
                        row.child(self.button(
                            "settings-review-watch-changes",
                            "Review Changes…",
                            false,
                            |panel, _, cx| {
                                panel
                                    .origin
                                    .update(cx, |app, window, cx| {
                                        window.activate_window();
                                        app.open_watch_review(cx);
                                    })
                                    .ok();
                            },
                            cx,
                        ))
                    }),
            )
    }

    fn watch_row(
        &mut self,
        folder: &WatchFolder,
        develop: &[(String, String)],
        metadata: &[String],
        offline: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = theme(cx);
        let develop = develop
            .iter()
            .map(|(id, name)| OptionItem::new(id, name))
            .collect();
        let metadata = metadata
            .iter()
            .map(|name| OptionItem::new(name, name))
            .collect();
        let develop = self.watch_preset(
            &folder.path,
            Preset::Develop,
            folder.develop.as_deref(),
            develop,
            cx,
        );
        let metadata = self.watch_preset(
            &folder.path,
            Preset::Metadata,
            folder.metadata.as_deref(),
            metadata,
            cx,
        );
        let path = folder.path.clone();
        let remove = path.clone();
        let locate = path.clone();
        let recursive = folder.recursive;
        let name = folder
            .path
            .file_name()
            .unwrap_or(folder.path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let path_label = folder.path.display().to_string();
        let key = crate::ui::id(&path_label);
        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .border_t_1()
            .border_color(palette(cx).border)
            .pt(px(t.spacing.small))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
            .child(self.note(path_label, cx))
            .when(offline, |row| {
                row.child(self.note("Folder unavailable", cx))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(div().w(px(195.)).child(develop))
                    .child(div().w(px(195.)).child(metadata)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .when(offline, |row| {
                        row.child(self.button(
                            format!("settings-locate-watch-{key}"),
                            "Locate Folder…",
                            false,
                            move |panel, _, cx| {
                                panel
                                    .origin
                                    .update(cx, |app, window, cx| {
                                        window.activate_window();
                                        app.locate_folder(locate.clone(), cx);
                                    })
                                    .ok();
                            },
                            cx,
                        ))
                    })
                    .child(self.button(
                        format!("settings-watch-recursive-{key}"),
                        if recursive {
                            "Exclude Subfolders"
                        } else {
                            "Include Subfolders"
                        },
                        false,
                        move |panel, _, cx| {
                            let path = path.clone();
                            panel.edit_watch_folder(&path, cx, |folder| {
                                folder.recursive = !recursive
                            });
                        },
                        cx,
                    ))
                    .child(self.button(
                        format!("settings-remove-watch-{key}"),
                        "Stop Watching",
                        false,
                        move |panel, _, cx| {
                            panel
                                .owner
                                .update(cx, |app, cx| app.remove_folder_watch(&remove, cx))
                                .ok();
                            cx.notify();
                        },
                        cx,
                    )),
            )
    }

    fn watch_preset(
        &mut self,
        path: &Path,
        kind: Preset,
        selected: Option<&str>,
        items: Vec<OptionItem>,
        cx: &mut Context<Self>,
    ) -> Entity<Select> {
        let mut options = vec![OptionItem::new("", "None")];
        options.extend(items);
        if let Some(id) =
            selected.filter(|id| !options.iter().any(|option| option.id.as_str() == *id))
        {
            options.push(OptionItem::new(id, "Unavailable preset"));
        }
        let key = (path.to_owned(), kind);
        let selected = selected.unwrap_or_default().to_owned();
        let controls = &mut self.controls.watches.selects;
        if controls
            .get(&key)
            .is_none_or(|control| control.options != options)
        {
            let select = cx
                .new(|_| Select::controlled(kind.label(), options.clone(), Some(selected.clone())));
            let changed_path = path.to_path_buf();
            let sub = cx.subscribe(&select, move |panel, _, event: &ValueChanged, cx| {
                let preset = event.0.clone().filter(|id| !id.is_empty());
                panel.edit_watch_folder(&changed_path, cx, |folder| match kind {
                    Preset::Develop => folder.develop = preset,
                    Preset::Metadata => folder.metadata = preset,
                });
            });
            controls.insert(
                key.clone(),
                WatchSelect {
                    options,
                    select,
                    _subscription: sub,
                },
            );
        }
        let select = &controls[&key].select;
        if select.read(cx).value() != Some(selected.as_str()) {
            select.update(cx, |select, cx| select.set_value(Some(selected), cx));
        }
        select.clone()
    }

    fn edit_watch_folder(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut WatchFolder),
    ) {
        self.owner
            .update(cx, |app, cx| {
                app.edit_folder_watches(cx, |config| {
                    if let Some(folder) =
                        config.folders.iter_mut().find(|folder| folder.path == path)
                    {
                        edit(folder);
                    }
                });
            })
            .ok();
        cx.notify();
    }

    fn pick_watch_folder(&mut self, cx: &mut Context<Self>) {
        let pick = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose Folder to Watch".into()),
        });
        let owner = self.owner.clone();
        let generation = owner.upgrade().map(|app| app.read(cx).generation);
        cx.spawn(async move |panel, cx| {
            let Ok(Ok(Some(paths))) = pick.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            panel
                .update(cx, |_, cx| {
                    owner
                        .update(cx, |app: &mut Laika, cx| {
                            if Some(app.generation) == generation {
                                app.add_folder_watch(path, cx);
                            }
                        })
                        .ok();
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }
}
