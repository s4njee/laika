use std::{path::PathBuf, sync::Arc};

use gpui_pre::{
    App, AppContext, Bounds, Context, Entity, PathPromptOptions, Render, SharedString,
    Subscription, TitlebarOptions, WeakEntity, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use mkit::{
    button::{Button, Variant},
    dialog::{Dialog, OpenChanged},
    form_layout::{FormLayout, FormRow},
    select::{self, OptionItem, Select},
    text_field::TextField,
};
use uuid::Uuid;

use crate::{
    activity::{Failure, Meter},
    app::{Laika, Module},
    catalog::Source,
    export::Progress,
    settings::{PUBLISH_DESTINATIONS, PUBLISH_NETWORK},
    ui::{self, palette, theme},
};

use super::{
    Changes, Content, Destination, Login, SourceJob, Target, compare, keychain_error, keychain_key,
    run,
};

impl Laika {
    pub(crate) fn can_publish_source(&self) -> bool {
        self.db.is_some()
            && self.publish_progress.is_none()
            && self.sample_session.is_none()
            && if self.module == Module::Album {
                self.active_album().is_some()
            } else {
                matches!(&self.source, Source::Collection(id) if self.catalog.collection(id).is_some_and(|c| !c.set))
            }
    }

    pub(crate) fn open_publish(&mut self, cx: &mut Context<Self>) {
        if !self.can_publish_source() || self.publish_dialog.is_some() {
            return;
        }
        let Some(job) = SourceJob::from_app(self) else {
            self.show_notice("Place a photo on the album page before publishing.", cx);
            return;
        };
        if matches!(&job.content, Content::Collection(items) if items.is_empty()) {
            self.show_notice("Add a still photo to the collection before publishing.", cx);
            return;
        }
        let title = if self.module == Module::Album {
            "Publish Album"
        } else {
            "Publish Collection"
        };
        let profiles = self.prefs.get(&PUBLISH_DESTINATIONS).destinations.clone();
        let owner = cx.weak_entity();
        let panel = cx.new(|cx| Publish::new(owner, cx, job, profiles, self.generation));
        let focus = self.focus.clone();
        let dialog =
            cx.new(|_| Dialog::with_content(title, move || panel.clone()).return_focus_to(&focus));
        let close = cx.subscribe(&dialog, |app, _, event: &OpenChanged, cx| {
            if !event.0 {
                app.publish_dialog = None;
                cx.notify();
            }
        });
        self.publish_dialog = Some((dialog, close));
        cx.notify();
    }

    fn start_publish(&mut self, job: SourceJob, dest: Destination, cx: &mut Context<Self>) {
        let progress = Arc::new(Progress::default());
        let activity = self.start_activity("Publish", Meter::Files(progress.clone()), cx);
        self.publish_progress = Some(progress.clone());
        self.publish_dialog = None;
        let generation = self.generation;
        let network = self.network.clone();
        #[cfg(not(test))]
        let cache = crate::app_paths::cache_dir().join("publish");
        #[cfg(test)]
        let cache = self.catalog_path.with_extension("publish-cache");
        let credentials = dest
            .target
            .remote()
            .then(|| cx.read_credentials(&keychain_key(&dest)));
        let work = cx.background_executor().spawn(async move {
            let login = match credentials {
                Some(task) => task
                    .await
                    .ok()
                    .flatten()
                    .and_then(|(_, bytes)| serde_json::from_slice::<Login>(&bytes).ok())
                    .filter(Login::valid),
                None => None,
            };
            let result = if dest.target.remote() && login.is_none() && !progress.cancelled() {
                Err(vec![Failure::new(
                    None,
                    dest.name.clone(),
                    keychain_error(),
                )])
            } else {
                run(&job, &dest, &network, &cache, login, &progress)
            };
            (result, progress.cancelled())
        });
        cx.spawn(async move |owner, cx| {
            let (result, cancelled) = work.await;
            let _ = owner.update(cx, |app, cx| {
                let (summary, failures, folder) = match result {
                    Ok(report) => {
                        let verb = if cancelled {
                            "Publish stopped"
                        } else {
                            "Publish finished"
                        };
                        (
                            format!(
                                "{verb} · {} sent · {} unchanged · {} failed",
                                report.sent,
                                report.unchanged,
                                report.failures.len()
                            ),
                            report.failures,
                            report.folder,
                        )
                    }
                    Err(failures) => ("Couldn’t publish".into(), failures, None),
                };
                if app.generation == generation {
                    app.publish_progress = None;
                    if failures.is_empty() {
                        app.show_notice(summary.clone(), cx);
                    } else {
                        app.show_notice_with_action(
                            summary.clone(),
                            "View report",
                            Laika::open_activity,
                            cx,
                        );
                    }
                }
                app.finish_activity(activity, summary, failures, folder, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

struct Publish {
    app: WeakEntity<Laika>,
    job: SourceJob,
    generation: u64,
    profiles: Vec<Destination>,
    selected: Entity<Select>,
    changes: Option<Result<Changes, String>>,
    revision: u64,
    _subscription: Subscription,
}

impl Publish {
    fn new(
        app: WeakEntity<Laika>,
        cx: &mut Context<Self>,
        job: SourceJob,
        profiles: Vec<Destination>,
        generation: u64,
    ) -> Self {
        let selected = cx.new(|_| {
            Select::new(
                "Destination",
                profiles
                    .iter()
                    .map(|dest| OptionItem::new(dest.id.to_string(), dest.name.clone()))
                    .collect(),
                profiles.first().map(|dest| dest.id.to_string()),
            )
        });
        let subscription = cx.subscribe(&selected, |panel, _, _: &select::ValueChanged, cx| {
            panel.inspect(cx)
        });
        let mut panel = Self {
            app,
            job,
            generation,
            profiles,
            selected,
            changes: None,
            revision: 0,
            _subscription: subscription,
        };
        panel.inspect(cx);
        panel
    }

    fn destination(&self, cx: &App) -> Option<&Destination> {
        let id = Uuid::parse_str(self.selected.read(cx).value()?).ok()?;
        self.profiles.iter().find(|dest| dest.id == id)
    }

    fn inspect(&mut self, cx: &mut Context<Self>) {
        self.revision += 1;
        self.changes = None;
        cx.notify();
        let Some(dest) = self.destination(cx).cloned() else {
            return;
        };
        let revision = self.revision;
        let job = self.job.clone();
        let read = cx
            .background_executor()
            .spawn(async move { compare(&job, &dest) });
        cx.spawn(async move |panel, cx| {
            let result = read.await;
            let _ = panel.update(cx, |panel, cx| {
                if panel.revision == revision {
                    panel.changes = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn publish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(expected) = self.destination(cx).cloned() else {
            return;
        };
        let _ = self.app.update(cx, |app, cx| {
            if app.generation != self.generation || app.publish_progress.is_some() {
                return;
            }
            if let Some(dest) = app
                .prefs
                .get(&PUBLISH_DESTINATIONS)
                .destinations
                .iter()
                .find(|dest| {
                    dest.id == expected.id
                        && dest.target == expected.target
                        && app.network.can_publish(dest)
                })
                .cloned()
            {
                window.focus(&app.focus, cx);
                app.start_publish(self.job.clone(), dest, cx);
            }
        });
    }
}

impl Render for Publish {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let dest = self.destination(cx);
        let allowed = dest.is_some_and(|dest| {
            self.app
                .upgrade()
                .is_some_and(|app| app.read(cx).network.can_publish(dest))
        });
        let changes = match &self.changes {
            None if dest.is_some() => "Checking publish history…".into(),
            Some(Ok(changes)) if matches!(&self.job.content, Content::Collection(_)) => {
                format!(
                    "{} new · {} modified · {} unchanged",
                    changes.new, changes.modified, changes.unchanged
                )
            }
            Some(Err(error)) => error.clone(),
            _ => String::new(),
        };
        let detail = self
            .changes
            .as_ref()
            .and_then(|result| result.as_ref().ok());
        let location = dest.map(|dest| {
            let root = dest.target.location();
            detail
                .and_then(|changes| changes.namespace.as_ref())
                .map_or_else(
                    || format!("{root} · A collection folder will be created"),
                    |name| format!("{}/{name}", root.trim_end_matches('/')),
                )
        });
        let close_for_settings = cx.listener(|panel, _, window: &mut Window, cx| {
            let _ = panel.app.update(cx, |app, cx| {
                app.publish_dialog = None;
                window.focus(&app.focus, cx);
                app.open_settings_at(PUBLISH_NETWORK.definition.id, cx);
                cx.notify();
            });
        });
        div()
            .w(px(470.).min(window.viewport_size().width - px(80.)))
            .flex()
            .flex_col()
            .gap(px(theme(cx).spacing.medium))
            .child(div().child(self.job.name.clone()))
            .when(dest.is_some(), |root| root.child(self.selected.clone()))
            .children(location.map(|text| div().text_color(p.text_muted).child(text)))
            .when(!changes.is_empty(), |root| root.child(changes))
            .children(
                detail
                    .filter(|change| !change.names.is_empty())
                    .map(|change| {
                        div()
                            .text_color(p.text_muted)
                            .truncate()
                            .child(format!("Modified · {}", change.names.join(", ")))
                    }),
            )
            .when(!allowed, |root| {
                root.child(div().text_color(p.text_muted).child(if dest.is_some() {
                    "Publishing is paused or this destination needs approval."
                } else {
                    "Add a publish destination in Privacy and network."
                }))
            })
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        Button::new("Manage Destinations…")
                            .id(ui::id("publish-manage"))
                            .variant(Variant::Outline)
                            .on_click(close_for_settings),
                    )
                    .child(
                        div().debug_selector(|| "publish-now".into()).child(
                            Button::new("Publish")
                                .id(ui::id("publish-now"))
                                .disabled(!allowed || !matches!(self.changes, Some(Ok(_))))
                                .on_click(
                                    cx.listener(|panel, _, window, cx| panel.publish(window, cx)),
                                ),
                        ),
                    ),
            )
    }
}

pub(crate) fn open_destination_editor(
    owner: WeakEntity<Laika>,
    existing: Option<Destination>,
    cx: &mut App,
) {
    let title = if existing.is_some() {
        "Update Publish Credentials"
    } else {
        "Add Publish Destination"
    };
    let size = size(px(548.), px(490.));
    let bounds = Bounds::centered(None, size, cx);
    if let Err(error) = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        |_, cx| cx.new(|cx| Editor::new(owner.clone(), existing, cx)),
    ) {
        let _ = owner.update(cx, |app, cx| {
            app.show_notice(format!("Couldn’t open the destination editor. {error}"), cx)
        });
    }
}

struct Editor {
    app: WeakEntity<Laika>,
    existing: Option<Destination>,
    method: Entity<Select>,
    name: Entity<TextField>,
    location: Entity<TextField>,
    region: Entity<TextField>,
    pin: Entity<TextField>,
    user: Entity<TextField>,
    secret: Entity<TextField>,
    busy: bool,
    error: Option<SharedString>,
    _subscription: Subscription,
}

impl Editor {
    fn new(app: WeakEntity<Laika>, existing: Option<Destination>, cx: &mut Context<Self>) -> Self {
        let method = cx.new(|_| {
            Select::new(
                "Destination type",
                [
                    ("folder", "Folder"),
                    ("s3", "S3-compatible storage"),
                    ("sftp", "SFTP"),
                ]
                .into_iter()
                .map(|(id, name)| OptionItem::new(id, name))
                .collect(),
                Some("folder".into()),
            )
        });
        let subscription = cx.subscribe(&method, |editor, _, _: &select::ValueChanged, cx| {
            editor.error = None;
            cx.notify();
        });
        Self {
            app,
            existing,
            method,
            name: field(cx, "Client delivery", false),
            location: field(cx, "", false),
            region: field(cx, "us-east-1", false),
            pin: field(cx, "SHA256:…", false),
            user: field(cx, "", true),
            secret: field(cx, "", true),
            busy: false,
            error: None,
            _subscription: subscription,
        }
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let selected = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose Publish Folder".into()),
        });
        cx.spawn(async move |editor, cx| {
            if let Ok(Ok(Some(paths))) = selected.await
                && let Some(folder) = paths.last()
            {
                let _ = editor.update(cx, |editor, cx| {
                    editor.location.update(cx, |field, cx| {
                        field.set_value(folder.display().to_string(), cx)
                    })
                });
            }
        })
        .detach();
    }

    fn settings(&self, cx: &App) -> Result<(Destination, Option<Login>), &'static str> {
        let dest = if let Some(dest) = &self.existing {
            dest.clone()
        } else {
            let location = self.location.read(cx).text().trim().to_owned();
            let target = match self.method.read(cx).value() {
                Some("s3") => Target::S3 {
                    url: location,
                    region: {
                        let region = self.region.read(cx).text().trim();
                        if region.is_empty() {
                            "us-east-1".into()
                        } else {
                            region.into()
                        }
                    },
                },
                Some("sftp") => Target::Sftp {
                    url: location,
                    fingerprint: self.pin.read(cx).text().trim().into(),
                },
                _ => {
                    let requested = PathBuf::from(location);
                    if !requested.is_absolute() {
                        return Err("Choose an existing folder for delivery.");
                    }
                    let folder = requested
                        .canonicalize()
                        .ok()
                        .filter(|path| path.is_dir())
                        .ok_or("Choose an existing folder for delivery.")?;
                    Target::Folder { folder }
                }
            };
            Destination {
                id: Uuid::new_v4(),
                name: self.name.read(cx).text().trim().to_owned(),
                target,
                approval: None,
                last_used: None,
            }
        };
        if !(super::Destinations {
            destinations: vec![dest.clone()],
        })
        .valid()
        {
            return Err("Check the name, destination URL and delivery settings.");
        }
        let login = if dest.target.remote() {
            let login = Login {
                user: self.user.read(cx).text().trim().into(),
                secret: self.secret.read(cx).text().into(),
            };
            if !login.valid() {
                return Err("Enter the destination’s login and secret.");
            }
            Some(login)
        } else {
            None
        };
        Ok((dest, login))
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (dest, login) = match self.settings(cx) {
            Ok(settings) => settings,
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let adding = self.existing.is_none();
        let id = dest.id;
        let key = keychain_key(&dest);
        let store = login.map(|login| {
            let bytes = serde_json::to_vec(&login).expect("a destination login");
            cx.write_credentials(&key, "Laika publish", &bytes)
        });
        let remote = store.is_some();
        let owner = self.app.clone();
        let window = window.window_handle();
        cx.spawn(async move |editor, cx| {
            let stored = match store {
                Some(task) => task.await.map_err(|_| keychain_error()),
                None => Ok(()),
            };
            let result = stored.and_then(|()| {
                owner
                    .update(cx, |app, cx| {
                        if adding {
                            app.change_preferences(cx, |prefs| {
                                prefs.edit(&PUBLISH_DESTINATIONS).destinations.push(dest)
                            })
                        } else {
                            app.prefs
                                .get(&PUBLISH_DESTINATIONS)
                                .destinations
                                .iter()
                                .any(|dest| dest.id == id)
                        }
                    })
                    .ok()
                    .filter(|saved| *saved)
                    .map(|_| ())
                    .ok_or_else(|| "Couldn’t save the publishing destination.".into())
            });
            match result {
                Ok(()) => {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                }
                Err(error) => {
                    if remote && error == "Couldn’t save the publishing destination." {
                        cx.update(|cx| cx.delete_credentials(&key)).detach();
                    }
                    let _ = editor.update(cx, |editor, cx| {
                        editor.busy = false;
                        editor.error = Some(error.into());
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }
}

fn field(cx: &mut Context<Editor>, placeholder: &str, secure: bool) -> Entity<TextField> {
    cx.new(|cx| {
        TextField::new(cx)
            .with_placeholder(placeholder)
            .secure(secure)
    })
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let kind = match self.existing.as_ref().map(|dest| &dest.target) {
            Some(Target::S3 { .. }) => "s3",
            Some(Target::Sftp { .. }) => "sftp",
            _ => self.method.read(cx).value().unwrap_or("folder"),
        };
        let mut form = FormLayout::new().compact(true).label_width(122.);
        if self.existing.is_none() {
            form = form
                .row(FormRow::new("Name", self.name.clone()))
                .row(FormRow::new("Type", self.method.clone()));
            let location = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().flex_1().min_w(px(0.)).child(self.location.clone()))
                .when(kind == "folder", |row| {
                    row.child(
                        Button::new("Choose…")
                            .id(ui::id("publish-folder-choose"))
                            .variant(Variant::Outline)
                            .on_click(cx.listener(|editor, _, _, cx| editor.choose_folder(cx))),
                    )
                });
            form = form.row(FormRow::new(
                if kind == "folder" {
                    "Folder"
                } else {
                    "Destination URL"
                },
                location,
            ));
            if kind == "s3" {
                form = form.row(FormRow::new("Signing region", self.region.clone()));
            }
            if kind == "sftp" {
                form = form.row(FormRow::new("Host fingerprint", self.pin.clone()));
            }
        }
        if kind != "folder" {
            let (user, secret) = if kind == "s3" {
                ("Access key ID", "Secret access key")
            } else {
                ("Username", "Password")
            };
            form = form
                .row(FormRow::new(user, self.user.clone()))
                .row(FormRow::new(secret, self.secret.clone()));
        }
        let hint = match kind {
            "s3" => {
                Some("Use an HTTPS bucket URL such as https://s3.example.com/bucket/deliveries.")
            }
            "sftp" => Some(
                "Use an SFTP URL such as sftp://files.example.com/deliveries and the server’s SHA256 fingerprint.",
            ),
            _ => None,
        };
        div()
            .id("publish-destination-editor")
            .size_full()
            .overflow_y_scroll()
            .bg(p.surface)
            .text_color(p.text)
            .p(px(22.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .children(self.existing.as_ref().map(|dest| {
                div()
                    .child(dest.name.clone())
                    .child(div().text_color(p.text_muted).child(dest.target.location()))
            }))
            .child(form)
            .children(
                hint.filter(|_| self.existing.is_none())
                    .map(|text| div().text_color(p.text_muted).child(text)),
            )
            .when(kind != "folder", |root| {
                root.child(
                    div()
                        .text_color(p.text_muted)
                        .child("Laika saves login details in the system keychain."),
                )
            })
            .children(self.error.clone())
            .child(
                div().flex().justify_end().child(
                    Button::new(if self.busy {
                        "Saving…"
                    } else {
                        "Save Destination"
                    })
                    .id(ui::id("publish-destination-save"))
                    .disabled(self.busy)
                    .on_click(cx.listener(|editor, _, window, cx| editor.save(window, cx))),
                ),
            )
    }
}
