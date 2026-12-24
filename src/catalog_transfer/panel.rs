//! File menu actions and the catalog transfer review.

use super::{Choice, ExportOptions, Merge, Review, Status, export, install_previews};
use crate::app::{Laika, Module};
use crate::catalog::{PhotoId, Source};
use crate::db::Db;
use crate::smart_preview::Proxies;
use crate::ui::{self, palette, theme};
use gpui_pre::{
    AppContext, Context, Entity, IntoElement, PathPromptOptions, Render, Subscription, WeakEntity,
    Window, div, prelude::*, px,
};
use mkit::{
    button::{Button, Variant},
    checkbox::Checkbox,
    dialog::{Dialog, OpenChanged},
    select::{OptionItem, Select},
};
use std::collections::HashMap;
use std::path::PathBuf;

const PAGE: usize = 32;

pub(crate) struct TransferDialog {
    pub(crate) dialog: Entity<Dialog>,
    panel: Entity<Panel>,
    _closed: Subscription,
}

struct Scope {
    label: String,
    collection: Option<String>,
    ids: Vec<PhotoId>,
}

struct ExportPanel {
    scopes: Vec<Scope>,
    scope: Entity<Select>,
    originals: Entity<Checkbox>,
    previews: Entity<Checkbox>,
    portable: Entity<Checkbox>,
    rendered_jpegs: Entity<Checkbox>,
}

struct ImportPanel {
    review: Box<Review>,
    target_revision: u64,
    choices: HashMap<PhotoId, Entity<Select>>,
    filter: Entity<Select>,
    page: usize,
    _filter_changed: Subscription,
}

enum State {
    Export(ExportPanel),
    Reading,
    Import(ImportPanel),
    Preparing,
    Error(String),
}

struct Panel {
    app: WeakEntity<Laika>,
    generation: u64,
    state: State,
    error: Option<String>,
    exporting: bool,
}

impl Laika {
    fn show_transfer_dialog(
        &mut self,
        title: &str,
        state: State,
        cx: &mut Context<Self>,
    ) -> Entity<Panel> {
        let app = cx.entity().downgrade();
        let generation = self.generation;
        let panel = cx.new(|_| Panel {
            app,
            generation,
            state,
            error: None,
            exporting: false,
        });
        let content = panel.clone();
        let dialog = cx.new(|_| {
            Dialog::with_content(title.to_owned(), move || content.clone())
                .return_focus_to(&self.focus)
        });
        let closed = cx.subscribe(&dialog, |app, source, event: &OpenChanged, cx| {
            if !event.0
                && app
                    .catalog_transfer_dialog
                    .as_ref()
                    .is_some_and(|state| state.dialog == source)
            {
                app.catalog_transfer_dialog = None;
                cx.notify();
            }
        });
        self.catalog_transfer_dialog = Some(TransferDialog {
            dialog,
            panel: panel.clone(),
            _closed: closed,
        });
        cx.notify();
        panel
    }

    pub(crate) fn open_catalog_export(&mut self, cx: &mut Context<Self>) {
        if self.catalog_transfer_dialog.is_some()
            || self.db.is_none()
            || self.sample_session.is_some()
            || self.importing
        {
            return;
        }
        let mut scopes = Vec::new();
        let selection = self.selected_photos();
        if !selection.is_empty() {
            scopes.push(Scope {
                label: format!("Selection ({} photos)", selection.len()),
                collection: None,
                ids: selection,
            });
        }
        let current = match &self.source {
            Source::Folder(_) => Some(("Current folder", None)),
            Source::Collection(id) => Some(("Current collection", Some(id.clone()))),
            _ => None,
        };
        if let Some((label, collection)) = current {
            let matches = self.catalog.matcher(&self.source);
            let ids: Vec<_> = self
                .catalog
                .photos()
                .iter()
                .filter(|photo| matches(photo))
                .map(|p| p.id)
                .collect();
            if !ids.is_empty() {
                scopes.push(Scope {
                    label: format!("{label} ({} photos)", ids.len()),
                    collection,
                    ids,
                });
            }
        }
        if self.catalog.photos().is_empty() {
            self.show_notice("Add photos before exporting a catalog.", cx);
            return;
        }
        scopes.push(Scope {
            label: format!("Entire catalog ({} photos)", self.catalog.photos().len()),
            collection: None,
            ids: self.catalog.photos().iter().map(|photo| photo.id).collect(),
        });
        let items = scopes
            .iter()
            .enumerate()
            .map(|(index, scope)| OptionItem::new(index.to_string(), scope.label.clone()))
            .collect();
        let scope = cx.new(|_| Select::new("Photos to export", items, Some("0".into())));
        let originals = cx.new(|_| Checkbox::new("Include originals", false));
        let previews = cx.new(|_| Checkbox::new("Include smart previews", true));
        let portable = cx.new(|_| Checkbox::new("Include portable XMP, CSV and checksums", false));
        let rendered_jpegs = cx.new(|_| Checkbox::new("Include rendered JPEGs in the portable bundle", false));
        self.show_transfer_dialog(
            "Export as Catalog",
            State::Export(ExportPanel {
                scopes,
                scope,
                originals,
                previews,
                portable,
                rendered_jpegs,
            }),
            cx,
        );
    }

    pub(crate) fn pick_catalog_transfer(&mut self, cx: &mut Context<Self>) {
        if self.catalog_transfer_dialog.is_some()
            || self.db.is_none()
            || self.sample_session.is_some()
            || self.importing
        {
            return;
        }
        let pick = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: cx.can_select_mixed_files_and_dirs(),
            multiple: false,
            prompt: Some("Choose Laika Catalog".into()),
        });
        let generation = self.generation;
        cx.spawn(async move |app, cx| {
            let result = pick.await;
            app.update(cx, |app, cx| {
                if app.generation != generation
                    || app.catalog_transfer_dialog.is_some()
                    || app.importing
                {
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            app.read_catalog_transfer(path, cx);
                        }
                    }
                    Ok(Err(error)) => {
                        app.show_notice(format!("Couldn’t choose a catalog. {error}"), cx)
                    }
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
    }

    fn read_catalog_transfer(&mut self, source: PathBuf, cx: &mut Context<Self>) {
        if let Err(error) = self.flush_blocking() {
            self.show_notice(error, cx);
            return;
        }
        let target = self.catalog_path.clone();
        let target_revision = self.catalog.revision();
        let panel = self
            .show_transfer_dialog("Import from Catalog", State::Reading, cx)
            .downgrade();
        let read = cx.background_spawn(async move { Review::read(source, &target) });
        cx.spawn(async move |_, cx| {
            let result = read.await;
            panel
                .update(cx, |panel, cx| {
                    panel.state = match result {
                        Ok(review) => State::Import(ImportPanel::new(review, target_revision, cx)),
                        Err(error) => State::Error(error),
                    };
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }

    fn commit_catalog_transfer(
        &mut self,
        review: &Review,
        mut merge: Merge,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.flush_blocking()?;
        let store = self.db.as_ref().ok_or("Open a catalog before importing.")?;
        crate::save::lock(store).write_transfer(
            &merge.batch,
            &merge.transfer,
            &review.source_db,
        )?;
        if let Some(assets) = merge.assets.take() {
            let _ = assets.keep();
        }
        let mut added = Vec::new();
        let mut new = Vec::new();
        for photo in merge.batch.photos {
            let id = photo.id;
            if self.catalog.contains(id) {
                *self.catalog.photo_mut(id) = photo;
            } else {
                added.push(id);
                new.push(photo);
            }
        }
        self.catalog.add_photos(new);
        if let Some(meta) = merge.batch.meta {
            self.catalog.collections = meta.collections;
            self.catalog.stacks = meta.stacks;
            self.catalog.saved_places = meta.saved_places;
            self.catalog.keyword_book = meta.keyword_book;
            self.catalog.next_batch = meta.next_batch;
            self.catalog.next_collection_id = meta.next_collection_id;
        }
        self.gallery = None;
        self.timeline = None;
        if added.is_empty() {
            self.set_source(self.source.clone(), cx);
            if self.catalog.contains(self.selected) {
                self.sync_controls(cx);
                self.sync_metadata(cx);
                self.request_develop(cx);
            }
            self.check_folders(cx);
        } else {
            // The SQL batch already saved the resulting batch number. The normal import
            // refresh advances it once when selecting Previous Import.
            self.catalog.next_batch = self.catalog.next_batch.saturating_sub(1);
            self.after_import(added, Module::Library, cx);
        }
        let stats = merge.statistics;
        let mut note = format!(
            "Catalog merged · {} new · {} replaced · {} virtual copies · {} skipped",
            stats.added, stats.replaced, stats.copies, stats.skipped
        );
        let previews = merge.previews;
        let generation = self.generation;
        let task = cx.background_spawn(async move { install_previews(&previews) });
        cx.spawn(async move |app, cx| {
            let failed = task.await;
            app.update(cx, |app, cx| {
                if app.generation == generation {
                    if failed > 0 {
                        note.push_str(&format!(" · {failed} smart previews couldn’t be copied"));
                    }
                    app.show_notice(note, cx);
                    app.check_folders(cx);
                    if app.catalog.contains(app.selected) {
                        app.preview.reload = true;
                        app.request_develop(cx);
                    }
                }
            })
            .ok();
        })
        .detach();
        Ok(())
    }
}

impl ImportPanel {
    fn new(review: Review, target_revision: u64, cx: &mut Context<Panel>) -> Self {
        let options = || {
            vec![
                OptionItem::new("replace", "Replace Settings"),
                OptionItem::new("both", "Keep Both as a Virtual Copy"),
                OptionItem::new("skip", "Skip"),
            ]
        };
        let choices: HashMap<_, _> = review
            .rows
            .iter()
            .filter_map(|row| {
                let Status::Changed { default, .. } = row.status else {
                    return None;
                };
                let value = match default {
                    Choice::Replace => "replace",
                    Choice::KeepBoth => "both",
                    Choice::Skip => "skip",
                };
                let label = format!("Resolve changes to {}", review.catalog.photo(row.id).name);
                Some((
                    row.id,
                    cx.new(|_| Select::new(label, options(), Some(value.into()))),
                ))
            })
            .collect();
        let initial = if !choices.is_empty() {
            "changed"
        } else if review.rows.iter().any(|row| row.status == Status::New) {
            "new"
        } else {
            "unchanged"
        };
        let filter = cx.new(|_| {
            Select::new(
                "Photos to review",
                vec![
                    OptionItem::new("changed", "Changed photos"),
                    OptionItem::new("new", "New photos"),
                    OptionItem::new("unchanged", "Unchanged photos"),
                ],
                Some(initial.into()),
            )
        });
        let filter_changed =
            cx.subscribe(&filter, |panel, _, _: &mkit::select::ValueChanged, cx| {
                if let State::Import(import) = &mut panel.state {
                    import.page = 0;
                    cx.notify();
                }
            });
        Self {
            review: Box::new(review),
            target_revision,
            choices,
            filter,
            page: 0,
            _filter_changed: filter_changed,
        }
    }

    fn render(&self, window: &Window, cx: &mut Context<Panel>) -> impl IntoElement {
        let t = theme(cx);
        let p = palette(cx);
        let mut counts = [0; 3];
        let filter = self.filter.read(cx).value().unwrap_or("changed");
        let mut shown = Vec::new();
        for row in &self.review.rows {
            let (index, kind) = match row.status {
                Status::New => (0, "new"),
                Status::Changed { .. } => (1, "changed"),
                Status::Unchanged(_) => (2, "unchanged"),
            };
            counts[index] += 1;
            if filter == kind {
                shown.push(row.id);
            }
        }
        let [new, changed, unchanged] = counts;
        let pages = shown.len().div_ceil(PAGE).max(1);
        let rows = shown
            .into_iter()
            .skip(self.page * PAGE)
            .take(PAGE)
            .map(|id| {
                let photo = self.review.catalog.photo(id);
                let name = if photo.copy_name.is_empty() {
                    photo.name.clone()
                } else {
                    format!("{} · {}", photo.name, photo.copy_name)
                };
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(t.spacing.medium))
                    .child(div().flex_1().truncate().child(name))
                    .children(
                        self.choices
                            .get(&id)
                            .cloned()
                            .map(|select| div().w(px(220.0)).flex_shrink_0().child(select)),
                    )
            });
        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .child(self.review.catalog.name.clone())
            .child(div().text_color(p.text_muted).child(format!(
                "{new} new · {changed} changed · {unchanged} unchanged"
            )))
            .child(self.filter.clone())
            .child(
                div()
                    .id("catalog-transfer-rows")
                    .flex()
                    .flex_col()
                    .gap(px(t.spacing.small))
                    .max_h(px(
                        (f32::from(window.viewport_size().height) - 340.0).max(95.0)
                    ))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .when(pages > 1, |e| {
                e.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            Button::new("Previous")
                                .id(ui::id("catalog-transfer-prev"))
                                .variant(Variant::Ghost)
                                .disabled(self.page == 0)
                                .on_click(
                                    cx.listener(|panel, _, _, cx| panel.turn_page(false, cx)),
                                ),
                        )
                        .child(format!("{} of {pages}", self.page + 1))
                        .child(
                            Button::new("Next")
                                .id(ui::id("catalog-transfer-next"))
                                .variant(Variant::Ghost)
                                .disabled(self.page + 1 == pages)
                                .on_click(cx.listener(|panel, _, _, cx| panel.turn_page(true, cx))),
                        ),
                )
            })
    }
}

impl Panel {
    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.app
            .update(cx, |app, cx| {
                if self.generation == app.generation {
                    app.catalog_transfer_dialog = None;
                    window.focus(&app.focus, cx);
                    cx.notify();
                }
            })
            .ok();
    }

    fn turn_page(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let State::Import(import) = &mut self.state {
            import.page = if forward {
                import.page + 1
            } else {
                import.page.saturating_sub(1)
            };
            cx.notify();
        }
    }

    fn start_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let State::Export(export_panel) = &self.state else {
            return;
        };
        let index = export_panel
            .scope
            .read(cx)
            .value()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        let Some(scope) = export_panel.scopes.get(index) else {
            return;
        };
        let ids = scope.ids.iter().copied().collect();
        let collection = scope.collection.clone();
        let options = ExportOptions {
            originals: export_panel.originals.read(cx).is_checked(),
            previews: export_panel.previews.read(cx).is_checked(),
            portable: export_panel.portable.read(cx).is_checked(),
            rendered_jpegs: export_panel.rendered_jpegs.read(cx).is_checked(),
        };
        let result = self.app.update(cx, |app, _| {
            app.flush_blocking()?;
            Ok::<_, String>((
                app.catalog_path.clone(),
                Proxies::at(app.smart_preview_folder()),
            ))
        });
        let (source, previews) = match result {
            Ok(Ok(paths)) => paths,
            Ok(Err(error)) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
            Err(_) => return,
        };
        let dir = source.parent().unwrap_or(&source);
        let pick = cx.prompt_for_new_path(dir, Some("Exported Catalog"));
        self.exporting = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |panel, cx| {
            let result = match pick.await {
                Ok(Ok(Some(path))) => {
                    let task = cx.background_spawn(async move {
                        let result = export(&source, &path, ids, collection, options, &previews)?;
                        Ok::<_, String>((result, path))
                    });
                    task.await.map(Some)
                }
                Ok(Err(error)) => Err(format!("Couldn’t choose an export location. {error}")),
                _ => Ok(None),
            };
            panel
                .update_in(cx, |panel, window, cx| {
                    panel.exporting = false;
                    match result {
                        Ok(Some((count, path))) => {
                            panel
                                .app
                                .update(cx, |app, cx| {
                                    app.catalog_transfer_dialog = None;
                                    window.focus(&app.focus, cx);
                                    app.show_notice(
                                        format!("Exported {count} photos to {}", path.display()),
                                        cx,
                                    );
                                    cx.notify();
                                })
                                .ok();
                        }
                        Ok(None) => {}
                        Err(error) => panel.error = Some(error),
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }

    fn start_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let State::Import(import) = &self.state else {
            return;
        };
        let target_revision = import.target_revision;
        let target = self.app.update(cx, |app, _| {
            if app.generation != self.generation
                || app.catalog.revision() != target_revision
                || app.importing
            {
                return Err("The destination changed. Close and reopen the catalog review.".into());
            }
            app.flush_blocking()?;
            Ok::<_, String>((
                app.catalog_path.clone(),
                Proxies::at(app.smart_preview_folder()),
                app.catalog.next_id(),
            ))
        });
        let (target, previews, next_id) = match target {
            Ok(Ok(values)) => values,
            Ok(Err(error)) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
            Err(_) => return,
        };
        let State::Import(import) = std::mem::replace(&mut self.state, State::Preparing) else {
            return;
        };
        let choices = import
            .choices
            .iter()
            .map(|(id, select)| {
                (
                    *id,
                    match select.read(cx).value() {
                        Some("replace") => Choice::Replace,
                        Some("both") => Choice::KeepBoth,
                        _ => Choice::Skip,
                    },
                )
            })
            .collect();
        self.error = None;
        cx.notify();
        // Keep the selections in the panel for retries, while the background task owns the
        // incoming SQLite snapshot and stages original files.
        let ImportPanel {
            review,
            choices: controls,
            filter,
            page,
            _filter_changed,
            ..
        } = import;
        let task = cx.background_spawn(async move {
            let result = Db::open_transfer(&target).and_then(|(_, catalog)| {
                review.prepare(&catalog, &target, &previews, &choices, next_id)
            });
            (review, result)
        });
        cx.spawn_in(window, async move |entity, cx| {
            let (review, prepared) = task.await;
            let panel_id = entity.entity_id();
            entity.update_in(cx, |panel, window, cx| {
                let result = prepared.and_then(|merge| {
                    panel.app.update(cx, |app, cx| {
                        if app.catalog_transfer_dialog.as_ref().is_none_or(|transfer| transfer.panel.entity_id() != panel_id) {
                            return Ok(());
                        }
                        if app.generation != panel.generation || app.catalog.revision() != target_revision || app.importing {
                            return Err("The destination changed. Close and reopen the catalog review.".into());
                        }
                        app.commit_catalog_transfer(&review, merge, cx)?;
                        app.catalog_transfer_dialog = None;
                        window.focus(&app.focus, cx);
                        cx.notify();
                        Ok(())
                    }).unwrap_or_else(|error| Err(error.to_string()))
                });
                if let Err(error) = result {
                    panel.error = Some(error);
                }
                panel.state = State::Import(ImportPanel { review, target_revision, choices: controls, filter, page, _filter_changed });
                cx.notify();
            }).ok();
        }).detach();
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let spacing = theme(cx).spacing.medium;
        let muted = palette(cx).text_muted;
        let content = match &self.state {
            State::Export(export) => div().flex().flex_col().gap(px(spacing))
                .child(export.scope.clone()).child(export.originals.clone()).child(export.previews.clone())
                .child(export.portable.clone()).child(export.rendered_jpegs.clone())
                .child(div().text_color(muted).child("Move the whole exported folder to another computer and open Catalog.laika inside it.")),
            State::Reading => div().child("Reading catalog…"),
            State::Import(import) => div().child(import.render(window, cx)),
            State::Preparing => div().child("Preparing catalog merge…"),
            State::Error(error) => div().child(error.clone()),
        };
        div()
            .w(px(
                (f32::from(window.viewport_size().width) - 64.0).clamp(280.0, 600.0)
            ))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(px(spacing))
            .child(content)
            .children(self.error.clone().map(|message| div().child(message)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(spacing))
                    .child(
                        Button::new(if matches!(self.state, State::Error(_)) {
                            "Close"
                        } else {
                            "Cancel"
                        })
                        .id(ui::id("catalog-transfer-cancel"))
                        .variant(Variant::Ghost)
                        .on_click(cx.listener(|panel, _, window, cx| panel.close(window, cx))),
                    )
                    .when(matches!(self.state, State::Export(_)), |e| {
                        e.child(
                            div()
                                .debug_selector(|| "catalog-transfer-export".into())
                                .child(
                                    Button::new(if self.exporting {
                                        "Exporting…"
                                    } else {
                                        "Choose Location…"
                                    })
                                    .id(ui::id("catalog-transfer-export"))
                                    .disabled(self.exporting)
                                    .on_click(cx.listener(
                                        |panel, _, window, cx| panel.start_export(window, cx),
                                    )),
                                ),
                        )
                    })
                    .when(matches!(self.state, State::Import(_)), |e| {
                        e.child(
                            div()
                                .debug_selector(|| "catalog-transfer-merge".into())
                                .child(
                                    Button::new("Merge Catalog")
                                        .id(ui::id("catalog-transfer-merge"))
                                        .on_click(cx.listener(|panel, _, window, cx| {
                                            panel.start_merge(window, cx)
                                        })),
                                ),
                        )
                    }),
            )
    }
}
