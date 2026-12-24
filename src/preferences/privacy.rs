//! Network permissions, activity, and downloaded data in Settings.

use gpui_pre::{Context, Div, PathPromptOptions, PromptButton, PromptLevel, Window, div, prelude::*, px};

use super::{Panel, Snapshot};
use crate::{
    network::{self, Service},
    plugins::Package,
    settings::*,
    storage::{Location, Store},
    tiles_net::OSM,
};

impl Panel {
    pub(super) fn network_control(
        &mut self,
        def: &'static Definition,
        state: &Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let id = def.id;
        let prefs = &state.prefs;
        let offline = state.network.work_offline();
        let mut row = div().flex().flex_col().gap(px(8.0));
        if id == WORK_OFFLINE.definition.id {
            return Some(
                row.child(self.switch(def, id, def.label, offline, window, cx))
                    .children(
                        state
                            .network
                            .offline_label()
                            .filter(|label| *label == "Going offline…")
                            .map(|label| self.note(label, cx)),
                    ),
            );
        }
        if id == PUBLISH_NETWORK.definition.id {
            return Some(self.publish_destinations(def, state, window, cx));
        }
        if id == PLUGIN_NETWORK.definition.id {
            return Some(self.plugin_permissions(def, state, window, cx));
        }
        let (service, selected, host, disclosure) = match id {
            id if id == UPDATE_AUTOMATIC.definition.id => (
                Service::Updates,
                prefs.value(&UPDATE_AUTOMATIC),
                Some(network::UPDATE_HOST.to_owned()),
                "GitHub receives your IP address, Laika’s user-agent identifier, and the selected channel’s feed request. Package downloads use github.com, release-assets.githubusercontent.com, or objects.githubusercontent.com. Version comparison happens on this device.",
            ),
            id if id == MAP_ONLINE.definition.id => (
                Service::Tiles,
                state.map_online,
                network::tile_host(prefs.get(&MAP_TILE_URL).as_deref().unwrap_or(OSM)),
                "The tile provider receives your IP address and the visible map’s zoom and tile coordinates. Local archives and previously cached tiles can be used offline.",
            ),
            id if id == MODEL_DOWNLOADS.definition.id => (
                Service::Models,
                prefs.value(&MODEL_DOWNLOADS),
                Some(crate::imaging::models::HOST.into()),
                "GitHub receives your IP address and the requested model filename after you approve the download. Photo analysis and catalog indexes stay on this device.",
            ),
            _ => return None,
        };
        let last = state
            .network
            .last_use(service)
            .and_then(|used| {
                let moment = chrono::DateTime::from_timestamp(i64::try_from(used.at).ok()?, 0)?;
                Some(format!(
                    "Last request attempt · {} · {}",
                    moment
                        .with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M"),
                    used.host
                ))
            })
            .unwrap_or_else(|| "Last request attempt · Never".into());

        row = row
            .child(self.switch(def, id, def.label, selected, window, cx))
            .child(self.note(
                host.map_or_else(
                    || "Host · No source configured".into(),
                    |host| format!("Host · {host}"),
                ),
                cx,
            ))
            .child(self.note(disclosure, cx))
            .child(self.note(last, cx))
            .when(offline, |row| {
                row.child(self.note("Paused by Work offline.", cx))
            });

        let actions = div().flex().flex_wrap().gap(px(8.0));
        Some(match service {
            Service::Updates => row
                .child(
                    actions
                        .child(self.button(
                            "settings-check-updates",
                            "Check Now",
                            state.checking || offline || state.safe_mode,
                            |panel, _, cx| {
                                let _ = panel
                                    .owner
                                    .update(cx, |app, cx| app.check_for_updates(true, cx));
                            },
                            cx,
                        ))
                        .when(state.update_offer, |actions| {
                            actions.child(self.button(
                                "settings-release-notes",
                                "Release Notes…",
                                false,
                                |panel, _, cx| {
                                    let _ = panel.origin.update(cx, |app, window, cx| {
                                        window.activate_window();
                                        app.open_release_notes(cx);
                                    });
                                },
                                cx,
                            ))
                        })
                        .child(self.button(
                            "settings-clear-release-cache",
                            "Clear Release Cache",
                            !state.release_cached,
                            |panel, _, cx| {
                                let _ = panel
                                    .owner
                                    .update(cx, |app, cx| app.clear_release_cache(cx));
                            },
                            cx,
                        )),
                )
                .child(self.note(state.update_message.clone(), cx)),
            Service::Tiles => row.child(actions.child(self.button(
                "settings-clear-downloaded-map-data",
                "Clear Downloaded Tiles",
                self.privacy_clear_busy,
                |panel, window, cx| panel.confirm_privacy_clear(Store::MapTiles, window, cx),
                cx,
            ))),
            Service::Plugins => unreachable!("plug-in uploads have a dedicated settings control"),
            Service::Models => row.child(actions.child(self.button(
                "settings-clear-downloaded-models",
                "Clear Downloaded Models",
                self.privacy_clear_busy,
                |panel, window, cx| panel.confirm_privacy_clear(Store::Models, window, cx),
                cx,
            ))),
        })
    }

    fn plugin_permissions(
        &mut self,
        def: &'static Definition,
        state: &Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let enabled = state.prefs.value(&PLUGIN_NETWORK);
        let offline = state.network.work_offline();
        let entries = state.prefs.get(&PLUGINS).entries();
        let last = state
            .network
            .last_use(Service::Plugins)
            .and_then(|used| {
                Some((
                    chrono::DateTime::from_timestamp(i64::try_from(used.at).ok()?, 0)?,
                    used.host,
                ))
            })
            .map_or_else(
                || "Last request attempt · Never".into(),
                |(date, host)| {
                    format!(
                        "Last request attempt · {} · {host}",
                        date.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")
                    )
                },
            );
        let path = state
            .network
            .preferences_path()
            .unwrap_or_else(crate::prefs::default_path);
        let mut row = div().flex().flex_col().gap(px(10.))
            .child(self.switch(def, def.id, def.label, enabled, window, cx))
            .child(self.note("Plug-ins can read the selected photos’ file names, ratings and keywords. Each upload destination requires its own approval.", cx))
            .child(self.note(last, cx))
            .when(offline, |row| row.child(self.note(
                state.network.offline_label().filter(|label| *label == "Going offline…").unwrap_or("Paused by Work offline."), cx
            )));
        for entry in entries {
            let id = entry.manifest.id.clone();
            let run_id = id.clone();
            let blocked = state.safe_mode
                || !entry.enabled
                || entry.endpoint().is_some() && (offline || !enabled);
            row = row.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(entry.manifest.name.clone())
                    .child(self.note(
                        format!(
                            "{id} · {}",
                            if entry.enabled { "Approved" } else { "Revoked" }
                        ),
                        cx,
                    ))
                    .child(self.note(entry.manifest.permission.disclosure(), cx))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .child(self.button(
                                format!("plugin-run-{id}"),
                                "Run on Selection",
                                blocked,
                                move |panel, _, cx| {
                                    let _ = panel.origin.update(cx, |app, window, cx| {
                                        window.activate_window();
                                        app.run_selection_plugin(&run_id, cx);
                                    });
                                },
                                cx,
                            ))
                            .when(entry.enabled, |actions| {
                                actions.child(self.button(
                                    format!("plugin-revoke-{id}"),
                                    "Revoke Permission",
                                    false,
                                    move |panel, _, cx| {
                                        panel.write(cx, |prefs| {
                                            prefs.edit(&PLUGINS).revoke(&id);
                                        });
                                    },
                                    cx,
                                ))
                            }),
                    ),
            );
        }
        row.child(self.button(
            "plugin-install",
            "Install Plug-in…",
            state.safe_mode,
            move |panel, window, cx| panel.pick_plugin(path.clone(), window, cx),
            cx,
        ))
    }

    fn pick_plugin(
        &mut self,
        path: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pick = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose Plug-in Folder".into()),
        });
        cx.spawn_in(window, async move |panel, cx| {
            let package = match pick.await {
                Ok(Ok(Some(paths))) => {
                    let Some(directory) = paths.into_iter().next() else {
                        return;
                    };
                    cx.background_spawn(async move { Package::read(&directory) })
                        .await
                }
                Ok(Ok(None)) => return,
                _ => Err("The plug-in folder could not be opened.".into()),
            };
            let package = match package {
                Ok(package) => package,
                Err(error) => {
                    let _ = panel.update_in(cx, |panel, _, cx| {
                        panel.status = Some(error);
                        cx.notify();
                    });
                    return;
                }
            };
            let Ok(prompt) = panel.update_in(cx, |_, window, cx| {
                let title = format!("Approve “{}”?", package.manifest.name);
                let detail = format!(
                    "{}
Read selected photos’ file names, ratings and keywords.
{}

An existing plug-in with this ID will be replaced.",
                    package.manifest.id,
                    package.manifest.permission.disclosure()
                );
                window.prompt(
                    PromptLevel::Warning,
                    &title,
                    Some(&detail),
                    &[
                        PromptButton::ok("Approve and Install"),
                        PromptButton::cancel("Cancel"),
                    ],
                    cx,
                )
            }) else {
                return;
            };
            if prompt.await.ok() != Some(0) {
                return;
            }
            let result = cx
                .background_spawn(async move { package.install(&path) })
                .await;
            let _ = panel.update_in(cx, |panel, _, cx| {
                match result {
                    Ok(entry) => {
                        let mut approved = false;
                        if panel.write(cx, |prefs| approved = prefs.edit(&PLUGINS).approve(entry)) {
                            panel.status = Some(if approved {
                                "Plug-in installed.".into()
                            } else {
                                "The plug-in limit has been reached.".into()
                            });
                        }
                    }
                    Err(error) => panel.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn publish_destinations(
        &mut self,
        def: &'static Definition,
        state: &Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let profiles = &state.prefs.get(&PUBLISH_DESTINATIONS).destinations;
        let online = state.prefs.value(&PUBLISH_NETWORK);
        let offline = state.network.work_offline() || state.safe_mode;
        let mut root = div().flex().flex_col().gap(px(10.))
            .child(self.switch(def, def.id, def.label, online, window, cx))
            .child(self.note("The approved host receives your IP address, published files and their names. Login details are stored in your system keychain.", cx))
            .when(offline, |root| root.child(self.note("Network uploads are paused.", cx)));
        for destination in profiles {
            let id = destination.id;
            let location = destination.target.location();
            let last = state.network.publish_last_use(destination)
                .and_then(|date| i64::try_from(date).ok())
                .and_then(|date| chrono::DateTime::from_timestamp(date, 0))
                .map_or_else(|| "Last request attempt · Never".into(), |date| {
                    format!("Last request attempt · {}", date.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M"))
                });
            let mut actions = div().flex().flex_wrap().gap(px(6.));
            if destination.target.remote() {
                let approved = destination.approved();
                let shown_target = destination.target.clone();
                let edit = destination.clone();
                actions = actions.child(self.button(format!("publish-allow-{id}"),
                    if approved { "Revoke Upload Approval" } else { "Allow Uploads" },
                    false, move |panel, _, cx| {
                        let _ = panel.owner.update(cx, |app, cx| {
                            app.change_preferences(cx, |prefs| {
                                if let Some(row) = prefs.edit(&PUBLISH_DESTINATIONS).destinations.iter_mut().find(|row| row.id == id) {
                                    row.approval = (!approved).then(|| shown_target.clone());
                                }
                            });
                        });
                    }, cx))
                    .child(self.button(format!("publish-credentials-{id}"), "Update Credentials…", false,
                        move |panel, _, cx| crate::publish::open_destination_editor(panel.owner.clone(), Some(edit.clone()), cx), cx));
            }
            let remove = destination.clone();
            actions = actions.child(self.button(format!("publish-remove-{id}"), "Remove…", false,
                move |panel, window, cx| panel.remove_publish_destination(remove.clone(), window, cx), cx));
            root = root.child(div().flex().flex_col().gap(px(4.)).child(destination.name.clone())
                .child(self.note(location, cx))
                .when(destination.target.remote(), |row| row.child(self.note(last, cx)))
                .child(actions));
        }
        root.child(self.button("publish-add-destination", "Add Destination…", profiles.len() >= 100,
            |panel, _, cx| crate::publish::open_destination_editor(panel.owner.clone(), None, cx), cx))
    }

    fn remove_publish_destination(
        &mut self,
        dest: crate::publish::Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let question = format!("Remove “{}”?", dest.name);
        let prompt = window.prompt(PromptLevel::Warning, &question,
            Some("The destination and its saved login are removed from Laika. Published files stay in place."),
            &[PromptButton::ok("Remove Destination"), PromptButton::cancel("Cancel")], cx);
        let owner = self.owner.clone();
        cx.spawn(async move |panel, cx| {
            if prompt.await.ok() != Some(0) { return }
            if dest.target.remote() {
                let paused = owner.update(cx, |app, cx| app.change_preferences(cx, |prefs| {
                    if let Some(row) = prefs.edit(&PUBLISH_DESTINATIONS).destinations.iter_mut().find(|row| row.id == dest.id) {
                        row.approval = None;
                    }
                })).unwrap_or(false);
                if !paused { return }
                let key = crate::publish::keychain_key(&dest);
                let read = cx.update(|cx| cx.read_credentials(&key));
                let deleted = match read.await {
                    Ok(None) => true,
                    Ok(Some(_)) => cx.update(|cx| cx.delete_credentials(&key)).await.is_ok(),
                    Err(_) => false,
                };
                if !deleted {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.status = Some(crate::publish::keychain_error());
                        cx.notify();
                    });
                    return;
                }
            }
            let _ = owner.update(cx, |app, cx| app.change_preferences(cx, |prefs| {
                prefs.edit(&PUBLISH_DESTINATIONS).destinations.retain(|row| row.id != dest.id);
            }));
        }).detach();
    }

    pub(in crate::preferences) fn privacy_diagnostics(&self, cx: &Context<Self>) -> Div {
        div().flex().flex_col().gap(px(8.0))
            .child(self.note("Diagnostics are saved locally as a ZIP. Preview the selected system, catalog, and settings information, plus any available logs and timing data, before saving.", cx))
            .child(self.button("settings-preview-diagnostics", "Preview Diagnostics…", false,
                |panel, _, cx| {
                    let _ = panel.origin.update(cx, |app, window, cx| {
                        window.activate_window();
                        app.save_diagnostics(window, cx);
                    });
                }, cx))
    }

    fn confirm_privacy_clear(&mut self, store: Store, window: &mut Window, cx: &mut Context<Self>) {
        if self.privacy_clear_busy {
            return;
        }
        let prompt = window.prompt(PromptLevel::Warning, "Clear downloaded data?",
            Some(match store {
                Store::MapTiles => "This removes downloaded map tiles. Imported MBTiles archives and the bundled base map stay available.",
                _ => "This removes the files in Laika’s managed model store.",
            }), &[PromptButton::ok("Clear Downloads"), PromptButton::cancel("Cancel")], cx);
        cx.spawn(async move |panel, cx| {
            if prompt.await.ok() == Some(0) {
                let _ = panel.update(cx, |panel, cx| panel.clear_privacy_downloads(store, cx));
            }
        })
        .detach();
    }

    fn clear_privacy_downloads(&mut self, store: Store, cx: &mut Context<Self>) {
        if self.privacy_clear_busy {
            return;
        }
        let Ok((location, network)) = self.owner.update(cx, |app, cx| {
            if store == Store::MapTiles {
                app.network.set_clearing_tiles(true);
                app.map.tiles.reset();
                cx.notify();
            }
            (Location::for_app(store, app), app.network.clone())
        }) else {
            return;
        };
        self.privacy_clear_busy = true;
        cx.notify();
        let owner = self.owner.clone();
        let work = cx
            .background_executor()
            .spawn(async move { location.purge() });
        cx.spawn(async move |panel, cx| {
            let result = work.await;
            if store == Store::MapTiles {
                network.set_clearing_tiles(false);
                let _ = owner.update(cx, |app, cx| {
                    app.map.tiles.reset();
                    cx.notify();
                });
            }
            let _ = panel.update(cx, |panel, cx| {
                panel.privacy_clear_busy = false;
                panel.status = Some(match result {
                    Ok(()) => "Downloaded data cleared.".into(),
                    Err(error) => format!("Couldn’t clear downloads. {error}"),
                });
                cx.notify();
            });
        })
        .detach();
    }
}
