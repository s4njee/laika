use super::{IMPORT_LINKS, Links, Migration, Plan};
use crate::app::{Laika, Module};
use crate::save::lock;
use crate::ui::{self, palette, theme};
use gpui_pre::{
    AppContext, Context, Entity, IntoElement, PathPromptOptions, Render, Subscription, WeakEntity, Window, div, prelude::*, px,
};
use mkit::{
    button::{Button, Variant},
    dialog::{Dialog, OpenChanged},
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) struct ImportDialog {
    pub(crate) dialog: Entity<Dialog>,
    cancel: Arc<AtomicBool>,
    source: PathBuf,
    _closed: Subscription,
}

impl Drop for ImportDialog {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

enum Review {
    Reading,
    Ready {
        migration: Box<Migration>,
        counts: [usize; 3],
        destination: String,
    },
    Error(String),
}

struct Panel {
    app: WeakEntity<Laika>,
    generation: u64,
    source: PathBuf,
    review: Review,
    commit_error: Option<String>,
}

fn count(n: usize, singular: &str, plural: &str) -> String {
    format!("{n} {}", if n == 1 { singular } else { plural })
}

impl Laika {
    pub(crate) fn pick_lightroom_catalog(&mut self, cloud: bool, cx: &mut Context<Self>) {
        if self.welcome_pending || self.lightroom_dialog.is_some() {
            return;
        }
        if self.importing {
            self.show_notice("Wait for the current import to finish.", cx);
            return;
        }
        if self.db.is_none() {
            self.open_catalogs(cx);
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !cloud || cx.can_select_mixed_files_and_dirs(),
            directories: cloud,
            multiple: false,
            prompt: Some(if cloud { "Choose Lightroom Cloud Library" } else { "Choose Lightroom Catalog" }.into()),
        });
        let generation = self.generation;
        cx.spawn(async move |app, cx| {
            let picked = picked.await;
            app.update(cx, |app, cx| {
                if app.generation != generation || app.lightroom_dialog.is_some() {
                    return;
                }
                match picked {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            if app.sample_session.is_some() {
                                app.close_sample_catalog(cx);
                                if app.sample_session.is_some() {
                                    return;
                                }
                            }
                            app.review_lightroom_import(path, None, cx);
                        }
                    }
                    Ok(Err(e)) => app.show_notice(format!("Couldn't open the file chooser. {e}"), cx),
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
    }

    fn review_lightroom_import(&mut self, path: PathBuf, originals: Option<PathBuf>, cx: &mut Context<Self>) {
        let generation = self.generation;
        let app = cx.entity().downgrade();
        let panel = cx.new(|_| Panel {
            app,
            generation,
            source: path.clone(),
            review: Review::Reading,
            commit_error: None,
        });
        let focus = self.focus.clone();
        let dialog = cx.new(|_| {
            let panel = panel.clone();
            Dialog::with_content("Import from Lightroom Catalog", move || panel.clone()).return_focus_to(&focus)
        });
        let closed = cx.subscribe(&dialog, |app, source, event: &OpenChanged, cx| {
            if !event.0 && app.lightroom_dialog.as_ref().is_some_and(|state| state.dialog == source) {
                app.lightroom_dialog = None;
                cx.notify();
            }
        });
        let cancel = Arc::new(AtomicBool::new(false));
        self.lightroom_dialog = Some(ImportDialog {
            dialog,
            cancel: cancel.clone(),
            source: path.clone(),
            _closed: closed,
        });
        let scan = cancel.clone();
        let task = cx.background_spawn(async move {
            match originals {
                Some(folder) => super::cloud::read(&path, Some(&folder), &scan),
                None => Migration::read(&path, &scan),
            }
        });
        cx.spawn(async move |app, cx| {
            let result = task.await;
            app.update(cx, |app, cx| {
                if cancel.load(Ordering::Relaxed) || generation != app.generation {
                    return;
                }
                let review = result.and_then(|migration| {
                    let plan = app.plan_lightroom_import(&migration)?;
                    Ok(Review::Ready {
                        counts: [plan.originals, plan.copies, plan.existing],
                        migration: Box::new(migration),
                        destination: app.catalog.name.clone(),
                    })
                });
                panel.update(cx, |panel, cx| {
                    panel.review = review.unwrap_or_else(Review::Error);
                    cx.notify();
                });
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn plan_lightroom_import(&self, migration: &Migration) -> Result<Plan, String> {
        let store = self.db.as_ref().ok_or("Open a Laika catalog before importing.")?;
        let links = lock(store)
            .meta(IMPORT_LINKS)
            .map(|stored| serde_json::from_str::<Links>(&stored))
            .transpose()
            .map_err(|e| format!("Couldn't read Lightroom import records. {e}"))?
            .unwrap_or_default();
        Ok(migration.plan(&self.catalog, links))
    }

    fn apply_lightroom_import(&mut self, plan: Plan, cx: &mut Context<Self>) -> Result<(), String> {
        self.flush_blocking()?;
        let store = self.db.as_ref().ok_or("Open a Laika catalog before importing.")?;
        let links = serde_json::to_string(&plan.links).map_err(|e| e.to_string())?;
        lock(store).write_lightroom_import(&plan.batch, &links)?;
        let mut batch = plan.batch;
        let ids: Vec<_> = batch.photos.iter().map(|photo| photo.id).collect();
        if let Some(meta) = batch.meta.take() {
            self.catalog.invalidate_queries();
            self.catalog.collections = meta.collections;
            self.catalog.shown_folders = meta.shown_folders.into_iter().collect();
        }
        self.catalog.add_photos(batch.photos);
        if ids.is_empty() {
            self.check_folders(cx);
        } else {
            self.after_import(ids, Module::Library, cx);
        }
        self.show_notice(
            format!(
                "Lightroom import complete · {} originals · {} virtual copies",
                plan.originals, plan.copies
            ),
            cx,
        );
        Ok(())
    }
}

impl Panel {
    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.app
            .update(cx, |app, cx| {
                if self.generation == app.generation {
                    app.lightroom_dialog = None;
                    window.focus(&app.focus, cx);
                    cx.notify();
                }
            })
            .ok();
    }

    fn locate_originals(&mut self, cx: &mut Context<Self>) {
        let pick = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose Lightroom Originals Folder".into()),
        });
        let source = self.source.clone();
        let generation = self.generation;
        cx.spawn(async move |panel, cx| {
            let Ok(Ok(Some(paths))) = pick.await else { return };
            let Some(folder) = paths.into_iter().next() else { return };
            panel.update(cx, |panel, cx| {
                panel.app.update(cx, |app, cx| {
                    if app.generation == generation
                        && app.lightroom_dialog.as_ref().is_some_and(|dialog| dialog.source == source)
                    {
                        app.review_lightroom_import(source, Some(folder), cx);
                    }
                }).ok();
            }).ok();
        }).detach();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Review::Ready { migration, counts, .. } = &mut self.review else {
            return;
        };
        let generation = self.generation;
        let outcome = self.app.update(cx, |app, cx| {
            if generation != app.generation || app.importing {
                return Err("The destination is busy or has changed. Reopen the review to continue.".into());
            }
            let plan = app.plan_lightroom_import(migration)?;
            let current = [plan.originals, plan.copies, plan.existing];
            if *counts != current {
                *counts = current;
                return Err("The destination changed. Review the updated counts before importing.".into());
            }
            app.apply_lightroom_import(plan, cx)
        });
        match outcome {
            Ok(Ok(())) => self.close(window, cx),
            Ok(Err(error)) => {
                self.commit_error = Some(error);
                cx.notify();
            }
            Err(_) => {}
        }
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let viewport = window.viewport_size();
        let mut import = false;
        let mut summary = div().flex().flex_col().gap(px(t.spacing.small));
        match &self.review {
            Review::Reading => {
                summary = summary.child("Reading the Lightroom catalog…");
            }
            Review::Error(error) => {
                summary = summary.child(error.clone());
            }
            Review::Ready {
                migration,
                counts,
                destination,
            } => {
                let [originals, copies, existing] = *counts;
                let report = &migration.summary;
                let sets = migration.albums.values().filter(|album| album.set).count();
                let albums = migration.albums.len() - sets;
                let folders = migration.folders.len();
                import = originals + copies + albums + sets + folders > 0;
                summary = summary
                    .child(div().child(format!("{} → {destination}", migration.name)))
                    .child(div().child(format!("{} · {} · {existing} already in Laika",
                        count(originals, "new original", "new originals"), count(copies, "new virtual copy", "new virtual copies"))))
                    .child(div().child(format!("{} · {} · {}",
                        count(folders, "folder", "folders"), count(albums, "collection", "collections"), count(sets, "collection set", "collection sets"))))
                    .child(div().text_color(palette(cx).text_muted).child(
                        "Originals stay in place. New entries keep Lightroom ratings, flags, labels, keywords and supported Develop settings. Existing entries keep their Laika edits.",
                    ));
                if report.missing > 0 {
                    summary = summary.child(div().child(format!(
                        "{} will be referenced at the recorded location.",
                        count(report.missing, "missing original", "missing originals")
                    )));
                }
                if report.unavailable_cloud > 0 {
                    summary = summary.child(div().child(format!(
                        "{} could not be matched to a local original.",
                        count(report.unavailable_cloud, "entry", "entries"),
                    ))).child(
                        Button::new("Locate Originals…").id(ui::id("lightroom-locate-originals"))
                            .variant(Variant::Outline)
                            .on_click(cx.listener(|panel, _, _, cx| panel.locate_originals(cx))),
                    );
                }
                if report.skipped > 0 {
                    summary = summary.child(div().child(format!(
                        "{} will be skipped due to unavailable paths or masters, or unsupported file formats.",
                        count(report.skipped, "entry", "entries")
                    )));
                }
                if report.smart > 0 {
                    summary = summary.child(div().child(format!(
                        "{} will be skipped.",
                        count(report.smart, "smart collection", "smart collections"),
                    )));
                }
                if report.other_collections > 0 {
                    summary = summary.child(div().child(format!(
                        "{} will be skipped.",
                        count(
                            report.other_collections,
                            "system or other collection",
                            "system or other collections"
                        ),
                    )));
                }
                if report.unread_develop > 0 {
                    summary = summary.child(div().child(format!(
                        "Unreadable Develop settings on {}.",
                        count(report.unread_develop, "entry", "entries")
                    )));
                }
                summary = summary.child(
                    div()
                        .text_color(palette(cx).text_muted)
                        .child("Smart rules, edit history, masks, retouching, Adobe profiles and previews stay in Lightroom."),
                );
                if !report.omitted_develop.is_empty() {
                    let names = report
                        .omitted_develop
                        .iter()
                        .take(4)
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join(", ");
                    let more = report.omitted_develop.len().saturating_sub(4);
                    let more = if more > 0 { format!(" and {more} more") } else { String::new() };
                    summary = summary.child(div().text_color(palette(cx).text_muted).child(format!(
                        "Develop settings this catalog uses that Laika skips include {names}{more}.",
                    )));
                }
            }
        }
        if let Some(error) = &self.commit_error {
            summary = summary.child(div().child(error.clone()));
        }
        let close = if matches!(self.review, Review::Error(_)) {
            "Close"
        } else {
            "Cancel"
        };
        div()
            .w(px((f32::from(viewport.width) - 64.0).clamp(240.0, 520.0)))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            .child(
                summary
                    .id("lightroom-summary")
                    .max_h(px((f32::from(viewport.height) - 160.0).max(120.0)))
                    .overflow_y_scroll(),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(t.spacing.small))
                    .child(
                        Button::new(close)
                            .id(ui::id("lightroom-cancel"))
                            .variant(Variant::Ghost)
                            .on_click(cx.listener(|panel, _, window, cx| panel.close(window, cx))),
                    )
                    .when(import, |buttons| {
                        buttons.child(
                            Button::new("Import Catalog")
                                .id(ui::id("lightroom-confirm"))
                                .on_click(cx.listener(|panel, _, window, cx| panel.confirm(window, cx))),
                        )
                    }),
            )
    }
}
