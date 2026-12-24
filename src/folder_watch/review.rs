//! Review ambiguous or missing originals found during watched imports.

use std::path::{Path, PathBuf};

use gpui_pre::{
    AppContext, Context, Div, Entity, PathPromptOptions, Render, Subscription, WeakEntity, Window,
    div, prelude::*, px,
};
use mkit::{
    button::{Button, Size, Variant},
    context_menu::MenuItem,
    dialog::{Dialog, OpenChanged},
};

use super::{Change, Stamp};
use crate::{
    app::Laika,
    catalog::PhotoId,
    folders::file_of,
    ui::{self, palette, theme},
};

pub(crate) struct DialogState {
    dialog: Entity<Dialog>,
    panel: Entity<Panel>,
    _closed: Subscription,
}

struct Panel {
    owner: WeakEntity<Laika>,
    changes: Vec<(PhotoId, Change)>,
}

#[derive(Clone, Copy)]
enum Action {
    Relink,
    Locate,
    Keep,
    Remove,
}

impl Laika {
    pub(crate) fn watch_folder_label(&self, path: &Path) -> Option<&'static str> {
        // The folder menu reflects saved watches. The Loupe manages its own temporary input.
        let saved = self.tether_capture().map(|_| self.folder_watch_settings());
        let config = saved.as_ref().unwrap_or(&self.folder_watch.config);
        config
            .folders
            .iter()
            .any(|folder| folder.path == path)
            .then_some(if config.paused {
                "Watch paused"
            } else {
                "Watched"
            })
    }

    pub(crate) fn with_watch_menu(
        &self,
        path: &Path,
        mut items: Vec<MenuItem>,
        available: bool,
    ) -> Vec<MenuItem> {
        if self.db.is_none() || self.sample_session.is_some() {
            return items;
        }
        if self.watch_folder_label(path).is_some() {
            items.push(MenuItem::new("watch-settings", "Watched Folder Settings…"));
            items.push(MenuItem::new("unwatch", "Stop Watching Folder"));
        } else if available {
            items.push(MenuItem::new("watch", "Watch Folder"));
        }
        if self
            .folder_watch
            .changes
            .values()
            .any(|change| change.original.starts_with(path))
        {
            items.push(MenuItem::new(
                "review-watch",
                "Review Watched Folder Changes…",
            ));
        }
        items
    }

    pub(crate) fn watch_review_dialog(&self) -> Option<Entity<Dialog>> {
        self.folder_watch
            .review
            .as_ref()
            .map(|review| review.dialog.clone())
    }

    pub(crate) fn open_watch_review(&mut self, cx: &mut Context<Self>) {
        if self.folder_watch.review.is_some() {
            return;
        }
        let changes = self
            .folder_watch
            .changes
            .iter()
            .map(|(id, change)| (*id, change.clone()))
            .collect();
        let owner = cx.weak_entity();
        let panel = cx.new(|_| Panel { owner, changes });
        let focus = self.focus.clone();
        let dialog = cx.new(|_| {
            let panel = panel.clone();
            Dialog::with_content("Watched Folder Changes", move || panel.clone())
                .return_focus_to(&focus)
        });
        let closed = cx.subscribe(&dialog, |app, source, event: &OpenChanged, cx| {
            if !event.0 && app.watch_review_dialog().as_ref() == Some(&source) {
                app.folder_watch.review = None;
                cx.notify();
            }
        });
        self.folder_watch.review = Some(DialogState {
            dialog,
            panel,
            _closed: closed,
        });
        cx.notify();
    }

    pub(super) fn refresh_watch_review(&mut self, cx: &mut Context<Self>) {
        if let Some(review) = &self.folder_watch.review {
            review.panel.update(cx, |panel, cx| {
                panel.changes = self
                    .folder_watch
                    .changes
                    .iter()
                    .map(|(id, change)| (*id, change.clone()))
                    .collect();
                cx.notify();
            });
        }
    }

    fn review_watch_row(&mut self, id: PhotoId, action: Action, cx: &mut Context<Self>) {
        let Some(change) = self.folder_watch.changes.get(&id).cloned() else {
            return;
        };
        if !self.watch_row_is_current(id, &change) || !missing(&change.original) {
            self.folder_watch.changes.remove(&id);
            self.refresh_watch_review(cx);
            return;
        }
        match action {
            Action::Keep => {
                self.folder_watch.dismissed.insert(id, change);
            }
            Action::Remove => {
                self.finish_remove(vec![id], 0, Vec::new(), cx);
            }
            Action::Relink => {
                let Some((path, expected)) = change.moved else {
                    return;
                };
                if Stamp::read(&path) != Some(expected) {
                    self.show_notice(
                        "The suggested original changed. Review the updated location.",
                        cx,
                    );
                    return;
                }
                if !self.relink_watched(id, &path, cx) {
                    return;
                }
            }
            Action::Locate => {
                let pick = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Locate Original".into()),
                });
                let generation = self.generation;
                cx.spawn(async move |app, cx| {
                    let Ok(Ok(Some(files))) = pick.await else {
                        return;
                    };
                    let Some(path) = files.into_iter().next() else {
                        return;
                    };
                    app.update(cx, |app, cx| {
                        if app.generation == generation
                            && app.watch_row_is_current(id, &change)
                            && missing(&change.original)
                            && app.relink_watched(id, &path, cx)
                        {
                            app.folder_watch.changes.remove(&id);
                            app.refresh_watch_review(cx);
                        }
                    })
                    .ok();
                })
                .detach();
                return;
            }
        }
        self.folder_watch.changes.remove(&id);
        self.refresh_watch_review(cx);
    }

    fn relink_watched(&mut self, id: PhotoId, path: &Path, cx: &mut Context<Self>) -> bool {
        if !path.is_file()
            || self
                .catalog
                .photos()
                .iter()
                .any(|photo| file_of(photo) == Some(path) && photo.master_id() != id)
        {
            self.show_notice(
                "Choose an available original that this catalog hasn’t linked to another photo.",
                cx,
            );
            return false;
        }
        self.locate_photo_with_neighbours(id, path, false, cx);
        true
    }
}

fn missing(path: &Path) -> bool {
    path.try_exists().is_ok_and(|exists| !exists)
}

impl Panel {
    fn button(
        &self,
        id: PhotoId,
        action: Action,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let selector = format!("watched-change-{id}-{label}");
        div()
            .debug_selector({
                let selector = selector.clone();
                move || selector.clone()
            })
            .child(
                Button::new(label)
                    .id(ui::id(&selector))
                    .size(Size::Small)
                    .variant(match action {
                        Action::Relink => Variant::Outline,
                        _ => Variant::Ghost,
                    })
                    .on_click(cx.listener(move |panel, _, _, cx| {
                        let owner = panel.owner.clone();
                        // The action refreshes this panel, so run it once the click update ends.
                        cx.defer(move |cx| {
                            owner
                                .update(cx, |app, cx| app.review_watch_row(id, action, cx))
                                .ok();
                        });
                    })),
            )
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let p = palette(cx);
        let rows: Vec<_> = self
            .changes
            .clone()
            .into_iter()
            .map(|(id, change)| {
                let moved = change.moved.is_some();
                let path = change.original.display().to_string();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(t.spacing.xsmall))
                    .border_b_1()
                    .border_color(p.border)
                    .pb(px(t.spacing.small))
                    .child(div().child(path))
                    .child(div().text_color(p.text_muted).child(match change.moved {
                        Some((path, _)) => format!("Moved to {}", path.display()),
                        None => "Original is missing".into(),
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(t.spacing.xsmall))
                            .when(moved, |row| {
                                row.child(self.button(id, Action::Relink, "Relink", cx))
                            })
                            .child(self.button(id, Action::Locate, "Locate…", cx))
                            .child(self.button(id, Action::Keep, "Keep Missing", cx))
                            .child(self.button(id, Action::Remove, "Remove from Catalog", cx)),
                    )
            })
            .collect();
        div()
            .w(px(
                (f32::from(window.viewport_size().width) - 64.0).clamp(280.0, 640.0)
            ))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            .when(rows.is_empty(), |e| {
                e.child("No watched folder changes to review.")
            })
            .child(
                div()
                    .id("watched-review-rows")
                    .flex()
                    .flex_col()
                    .gap(px(t.spacing.small))
                    .max_h(px(
                        (f32::from(window.viewport_size().height) - 220.0).max(120.0)
                    ))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .child(
                div().flex().justify_end().child(
                    Button::new("Done")
                        .id(ui::id("close-watch-review"))
                        .on_click(cx.listener(|panel, _, window, cx| {
                            panel
                                .owner
                                .update(cx, |app, cx| {
                                    app.folder_watch.review = None;
                                    window.focus(&app.focus, cx);
                                    cx.notify();
                                })
                                .ok();
                        })),
                ),
            )
    }
}
