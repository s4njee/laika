//! The Settings storage overview and its file operations.

use gpui_pre::{
    Context, Div, FontWeight, PathPromptOptions, Window, div, prelude::*, px, relative,
};

use super::Panel;
use crate::{
    activity::file_size,
    settings::*,
    storage::{Location, Store},
    ui::{palette, theme},
};

#[derive(Default)]
pub(super) struct View {
    pub(super) generation: Option<u64>,
    rows: Vec<(Location, Result<u64, String>)>,
    similarity: Option<Result<u64, String>>,
    scanning: bool,
    busy: Option<Store>,
    confirm_purge: Option<Store>,
    probing_gpu: bool,
}

impl Panel {
    pub(super) fn refresh_gpu_choices(&mut self, cx: &mut Context<Self>) {
        if self.storage.probing_gpu
            || !crate::imaging::gpu::adapter_choices().is_empty()
            || self
                .owner
                .upgrade()
                .is_none_or(|owner| owner.read(cx).safe_mode)
        {
            return;
        }
        self.storage.probing_gpu = true;
        let probe = cx
            .background_executor()
            .spawn(async { crate::imaging::gpu::probe_adapter_choices() });
        cx.spawn(async move |panel, cx| {
            probe.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.storage.probing_gpu = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_storage(&mut self, cx: &mut Context<Self>) {
        if self.storage.scanning || self.storage.busy.is_some() {
            return;
        }
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let app = owner.read(cx);
        let generation = app.generation;
        let locations = Store::ALL.map(|store| Location::for_app(store, app));
        let catalog = app.db.clone();
        self.storage.scanning = true;
        self.storage.generation = Some(generation);
        let work = cx.background_executor().spawn(async move {
            let rows = locations
                .into_iter()
                .map(|location| {
                    let bytes = location.usage().map_err(|error| error.to_string());
                    (location, bytes)
                })
                .collect();
            let similarity = catalog.map(|db| crate::save::lock(&db).similarity_bytes());
            (rows, similarity)
        });
        cx.spawn(async move |panel, cx| {
            let (rows, similarity) = work.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.storage.rows = rows;
                panel.storage.similarity = similarity;
                panel.storage.scanning = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::preferences) fn maintain_future_stores(&self, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let app = owner.read(cx);
        let stores = [Store::VideoProxies, Store::Models]
            .map(|store| (Location::for_app(store, app), store.limit(&app.prefs)));
        cx.background_executor()
            .spawn(async move {
                if !crate::storage::background_paused() {
                    for (location, limit) in stores {
                        if let Err(error) = location.trim_to(limit) {
                            log::warn!("Couldn't trim {}: {error}", location.store.label());
                        }
                    }
                }
            })
            .detach();
    }

    pub(super) fn storage_overview(&self, cx: &Context<Self>) -> Div {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let app = owner.read(cx);
        let prefs = app.catalog.settings.resolve(&app.prefs);
        let total: u64 = self
            .storage
            .rows
            .iter()
            .filter_map(|(_, size)| size.as_ref().ok())
            .sum();
        let t = theme(cx);
        let mut view = div().flex().flex_col().gap(px(t.spacing.medium)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(t.typography.heading))
                        .flex().items_center().gap(px(t.spacing.small))
                        .child("Storage").child(self.section_help(Section::Storage, cx)),
                )
                .child(self.button(
                    "settings-storage-refresh",
                    "Refresh",
                    self.storage.scanning || self.storage.busy.is_some(),
                    |panel, _, cx| panel.refresh_storage(cx),
                    cx,
                )),
        );
        if self.storage.rows.is_empty() {
            return view.child(self.note("Measuring disk usage…", cx));
        }
        view = view
            .child(self.note(format!("{} on disk", file_size(total)), cx))
            .when(crate::storage::background_paused(), |view| {
                view.child(self.note("Background work is paused on battery power.", cx))
            });
        for (entry, size) in &self.storage.rows {
            view = view.child(self.storage_row(
                entry,
                size,
                &prefs,
                total,
                app.db.is_some(),
                app.prefs_enabled,
                cx,
            ));
        }
        if let Some(size) = &self.storage.similarity {
            let size = size.as_ref().map_or_else(|error| error.clone(), |&bytes| file_size(bytes));
            view = view.child(div().debug_selector(|| "settings-storage-similarity-index".into())
                .child(self.note(format!("Similarity index · {size} in this catalog"), cx)));
        }
        view.child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.0))
                .child(self.button(
                    "settings-storage-performance",
                    "Performance Settings",
                    false,
                    |panel, window, cx| panel.select_section(Section::Performance, window, cx),
                    cx,
                ))
                .child(self.button(
                    "settings-storage-import-smart-previews",
                    "Build Smart Previews on Import…",
                    false,
                    |panel, window, cx| panel.go_to(IMPORT_SMART_PREVIEWS.definition, window, cx),
                    cx,
                )),
        )
    }

    fn storage_row(
        &self,
        entry: &Location,
        size: &Result<u64, String>,
        prefs: &Prefs,
        total: u64,
        catalog_open: bool,
        settings_saved: bool,
        cx: &Context<Self>,
    ) -> Div {
        let store = entry.store;
        let id = store.id();
        let limit = store.limit(prefs);
        let bytes = size.as_ref().copied().unwrap_or_default();
        let used = size.as_ref().map_or_else(
            |problem| format!("Size unavailable ({problem})"),
            |&size| format!("{} ({} bytes)", file_size(size), size),
        );
        let cap = if limit > 0 {
            file_size(limit)
        } else if matches!(store, Store::Thumbnails | Store::MapTiles) {
            "Cache disabled".into()
        } else {
            "Unlimited".into()
        };
        let extent = if limit > 0 { limit } else { total };
        let fraction = (bytes as f64 / extent.max(1) as f64).min(1.0) as f32;
        let disabled = self.storage.busy.is_some()
            || self.storage.scanning
            || store.for_catalog() && !catalog_open;
        let forced_logs = store == Store::Logs && crate::runtime_options::EnvSwitch::Logs.value().is_some();
        let path = entry.path.clone();
        let change = entry.clone();
        let purge = entry.clone();
        let p = palette(cx);
        let t = theme(cx);
        div()
            .debug_selector(move || format!("settings-storage-{id}"))
            .p(px(t.spacing.medium))
            .border_1()
            .border_color(p.border)
            .rounded(px(t.radii.medium))
            .bg(p.surface)
            .flex()
            .flex_col()
            .gap(px(7.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(store.label()))
                    .child(self.note(format!("{used} · Limit {cap}"), cx)),
            )
            .child(
                div().h(px(5.0)).bg(p.border).rounded(px(3.0)).child(
                    div()
                        .h_full()
                        .w(relative(fraction))
                        .bg(t.colors.focus)
                        .rounded(px(3.0)),
                ),
            )
            .child(self.note(entry.path.display().to_string(), cx))
            .when(forced_logs, |row| row.child(self.note("Overridden by LAIKA_LOG_DIR.", cx)))
            .children(
                entry
                    .alternate
                    .as_ref()
                    .map(|legacy| self.note(format!("Also includes {}", legacy.display()), cx)),
            )
            .when(
                matches!(store, Store::VideoProxies | Store::Models),
                |row| row.child(self.note("Files appear here when available.", cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(self.button(
                        format!("settings-storage-reveal-{id}"),
                        "Reveal",
                        false,
                        move |panel, _, cx| {
                            if let Err(error) =
                                crate::file_manager::show(std::slice::from_ref(&path), false)
                            {
                                panel.status = Some(format!("Couldn't reveal the folder. {error}"));
                                cx.notify();
                            }
                        },
                        cx,
                    ))
                    .child(self.button(
                        format!("settings-storage-limit-{id}"),
                        "Set Limit…",
                        false,
                        move |panel, window, cx| {
                            panel.go_to_storage_limit(store, catalog_open, window, cx)
                        },
                        cx,
                    ))
                    .child(self.button(
                        format!("settings-storage-move-{id}"),
                        "Move…",
                        disabled || forced_logs || !store.for_catalog() && !settings_saved,
                        move |panel, _, cx| panel.choose_storage_move(change.clone(), cx),
                        cx,
                    ))
                    .child(self.button(
                        format!("settings-storage-purge-{id}"),
                        "Purge…",
                        disabled || bytes == 0,
                        move |panel, _, cx| {
                            panel.storage.confirm_purge = Some(store);
                            cx.notify();
                        },
                        cx,
                    )),
            )
            .when(self.storage.confirm_purge == Some(store), move |row| {
                row.child(self.note(
                    format!("Delete the managed files in {}?", store.label()),
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .child(self.button(
                            format!("settings-storage-purge-confirm-{id}"),
                            "Purge Files",
                            disabled,
                            move |panel, _, cx| panel.purge_storage(purge.clone(), cx),
                            cx,
                        ))
                        .child(self.button(
                            format!("settings-storage-purge-cancel-{id}"),
                            "Cancel",
                            false,
                            |panel, _, cx| {
                                panel.storage.confirm_purge = None;
                                cx.notify();
                            },
                            cx,
                        )),
                )
            })
    }

    fn go_to_storage_limit(
        &mut self,
        store: Store,
        catalog_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let definition = match store {
            Store::Thumbnails => THUMBNAIL_CACHE_MB.definition,
            Store::SmartPreviews => SMART_PREVIEW_LIMIT_MB.definition,
            Store::MapTiles => MAP_CACHE_MB.definition,
            Store::VideoProxies => VIDEO_PROXY_LIMIT_MB.definition,
            Store::Models => MODEL_LIMIT_MB.definition,
            Store::Logs => LOG_LIMIT_MB.definition,
            Store::Backups => BACKUP_LIMIT_MB.definition,
        };
        if store.for_catalog() && catalog_open {
            self.changed_only = false;
            self.select_section(Section::ThisCatalog, window, cx);
            self.destination = Some(definition.id);
            self.focus_row(definition.id, window, cx);
        } else {
            self.go_to(definition, window, cx);
        }
    }

    fn purge_storage(&mut self, location: Location, cx: &mut Context<Self>) {
        self.storage.confirm_purge = None;
        self.storage.busy = Some(location.store);
        let store = location.store;
        let work = cx
            .background_executor()
            .spawn(async move { location.purge() });
        cx.spawn(async move |panel, cx| {
            let result = work.await;
            let _ = panel.update(cx, |panel, cx| {
                if result.is_ok() {
                    let _ = panel.owner.update(cx, |app, cx| match store {
                        Store::Thumbnails => app.clear_memory_thumbnails(cx),
                        Store::SmartPreviews => app.refresh_source_status(cx),
                        Store::MapTiles => app.map.tiles.reset(),
                        _ => {}
                    });
                }
                panel.finish_storage_change(result.map(|_| "Files purged.".into()), cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn choose_storage_move(&mut self, location: Location, cx: &mut Context<Self>) {
        self.storage.busy = Some(location.store);
        let generation = self.storage.generation;
        let owner = self.owner.clone();
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(format!("Move {}", location.store.label()).into()),
        });
        cx.spawn(async move |panel, cx| {
            let parent = answer
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|paths| paths.into_iter().next());
            let Some(parent) = parent else {
                let _ = panel.update(cx, |panel, cx| {
                    panel.storage.busy = None;
                    cx.notify();
                });
                return;
            };
            let (setting_path, destination) = location.destination(&parent);
            let store = location.store;
            let old = location.path.clone();
            let (ready, copied) = std::sync::mpsc::channel();
            let (save, saved) = std::sync::mpsc::channel();
            let (completed, result) = std::sync::mpsc::channel();
            let executor = cx.background_executor().clone();
            let worker = std::thread::Builder::new()
                .name("laika-storage-move".into())
                .spawn(move || {
                    let result = location.move_to(&destination, || {
                        ready.send(()).is_ok() && saved.recv().unwrap_or(false)
                    });
                    let _ = completed.send(result);
                });
            if let Err(error) = worker {
                let _ = panel.update(cx, |panel, cx| panel.finish_storage_change(Err(error), cx));
                return;
            }
            if storage_worker_update(&copied, &executor).await.is_some() {
                let committed = owner
                    .update(cx, |app, cx| {
                        if (store.for_catalog() && Some(app.generation) != generation)
                            || (!store.for_catalog() && !app.prefs_enabled)
                            || Location::for_app(store, app).path != old
                        {
                            return false;
                        }
                        let store_path = store.path_setting();
                        if store.for_catalog() {
                            app.change_catalog_preferences(cx, |prefs| {
                                prefs.set(store_path, Some(setting_path))
                            }) && app.flush_blocking().is_ok()
                        } else {
                            app.change_preferences(cx, |prefs| {
                                prefs.set(store_path, Some(setting_path))
                            })
                        }
                    })
                    .unwrap_or(false);
                let _ = save.send(committed);
            }
            let result = storage_worker_update(&result, &executor)
                .await
                .unwrap_or_else(|| {
                    Err(std::io::Error::other(
                        "The storage move stopped unexpectedly",
                    ))
                });
            let _ = panel.update(cx, |panel, cx| {
                panel
                    .finish_storage_change(result.map(|_| format!("Moved {}.", store.label())), cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_storage_change(&mut self, result: std::io::Result<String>, cx: &mut Context<Self>) {
        self.storage.busy = None;
        self.status = Some(result.unwrap_or_else(|error| error.to_string()));
        self.refresh_storage(cx);
        cx.notify();
    }
}

// The worker holds the writer gate while it waits for the preferences commit. Poll its
// messages on GPUI's executor so the disk thread never wakes a window task directly.
async fn storage_worker_update<T>(
    receiver: &std::sync::mpsc::Receiver<T>,
    executor: &gpui_pre::BackgroundExecutor,
) -> Option<T> {
    loop {
        match receiver.try_recv() {
            Ok(message) => return Some(message),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => return None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                executor.timer(std::time::Duration::from_millis(25)).await;
            }
        }
    }
}
