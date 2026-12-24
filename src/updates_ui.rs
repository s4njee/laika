//! Review release notes and choose an install action in the desktop app.

use gpui_pre::{
    Context, Entity, IntoElement, Subscription, WeakEntity, Window, div, prelude::*, px,
};
use mkit::{
    button::{Button, Size, Variant},
    dialog::{Dialog, OpenChanged},
};

use super::{Downloaded, Laika, Release, UPDATE_DELIVERY, download_supported};
use crate::ui::{id, palette, theme};

struct Notes {
    app: WeakEntity<Laika>,
    release: Release,
    _watch: Subscription,
}

impl Notes {
    fn new(app: &Entity<Laika>, release: Release, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe(app, |_, _, cx| cx.notify());
        Self {
            app: app.downgrade(),
            release,
            _watch: watch,
        }
    }
}

impl gpui_pre::Render for Notes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let p = palette(cx);
        let app = self.app.upgrade().expect("release notes belong to Laika");
        let app = app.read(cx);
        let offline = app.network.work_offline() || app.safe_mode;
        let still_offered = app.updates.offer().as_ref() == Some(&self.release);
        let supported = download_supported(&self.release);
        let want_download = app.updates.prefs.get(&UPDATE_DELIVERY) == "download";
        let downloaded = app
            .updates
            .download
            .as_ref()
            .is_some_and(|download| download.release == self.release);
        let label = if downloaded {
            if cfg!(target_os = "macos") {
                "Open Installer…"
            } else {
                "Install AppImage…"
            }
        } else if app.updates.downloading {
            "Downloading…"
        } else {
            "Download Update"
        };
        let page = self.release.page();
        let button = |label, key: &'static str| {
            Button::new(label)
                .id(id(key))
                .variant(Variant::Secondary)
                .size(Size::Small)
        };
        div()
            .w(px(570.0))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            .child(
                div()
                    .id("release-notes-scroll")
                    .debug_selector(|| "release-notes-content".into())
                    .h(px(290.0))
                    .overflow_y_scroll()
                    .p(px(t.spacing.medium))
                    .border_1()
                    .border_color(p.border)
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .when(self.release.notes.trim().is_empty(), |body| {
                        body.child("No release notes are cached.")
                    })
                    .children(
                        self.release
                            .notes
                            .lines()
                            .filter(|line| !line.trim().is_empty())
                            .map(|line| {
                                div().child(line.trim_start_matches('#').trim().to_owned())
                            }),
                    ),
            )
            .when(!supported, |body| {
                body.child(
                    div()
                        .text_color(p.text_muted)
                        .child("Open the release page for package options for this installation."),
                )
            })
            .when(offline, |body| {
                body.child(div().text_color(p.text_muted).child(if app.safe_mode {
                    "Update downloads are paused in Safe Mode."
                } else {
                    "Network actions are paused by Work offline."
                }))
            })
            .children(
                app.updates
                    .download_error
                    .as_ref()
                    .filter(|_| still_offered)
                    .map(|error| div().text_color(p.text_muted).child(error.clone())),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        div()
                            .debug_selector(|| "updates-skip-version".into())
                            .child(
                                button("Skip This Version", "updates-skip-version")
                                    .disabled(!still_offered)
                                    .on_click(cx.listener(|notes, _, window, cx| {
                                        let _ = notes.app.update(cx, |app, cx| {
                                            app.skip_update(&notes.release, window, cx)
                                        });
                                    })),
                            ),
                    )
                    .child(
                        button("Release Page", "updates-release-page")
                            .disabled(offline)
                            .on_click(cx.listener(move |notes, _, _, cx| {
                                let _ = notes
                                    .app
                                    .update(cx, |app, cx| app.open_external_link(&page, cx));
                            })),
                    )
                    .when(supported && (want_download || downloaded), |actions| {
                        actions.child(
                            button(label, "updates-package")
                                .disabled(
                                    !still_offered
                                        || app.updates.downloading
                                        || (!downloaded && offline),
                                )
                                .on_click(cx.listener(move |notes, _, _, cx| {
                                    let _ = notes.app.update(cx, |app, cx| {
                                        if downloaded {
                                            app.install_downloaded_update(&notes.release, cx);
                                        } else if app.updates.offer().as_ref()
                                            == Some(&notes.release)
                                        {
                                            app.download_update(true, cx);
                                        }
                                    });
                                })),
                        )
                    })
                    .child(button("Close", "updates-close-notes").on_click(cx.listener(
                        |notes, _, window, cx| {
                            let _ = notes
                                .app
                                .update(cx, |app, cx| app.close_release_notes(window, cx));
                        },
                    ))),
            )
    }
}

impl Laika {
    pub(crate) fn open_release_notes(&mut self, cx: &mut Context<Self>) {
        if self.updates.notes.is_some() {
            return;
        }
        let Some(release) = self.updates.offer() else {
            return;
        };
        let title = release.title();
        let owner = cx.entity();
        let body = cx.new(|cx| Notes::new(&owner, release, cx));
        let focus = self.focus.clone();
        let dialog =
            cx.new(|_| Dialog::with_content(title, move || body.clone()).return_focus_to(&focus));
        let closed = cx.subscribe(&dialog, |app, _, event: &OpenChanged, cx| {
            if !event.0 {
                app.updates.notes = None;
                cx.notify();
            }
        });
        self.updates.notes = Some((dialog, closed));
        cx.notify();
    }

    pub(crate) fn update_dialog(&self) -> Option<Entity<Dialog>> {
        self.updates
            .notes
            .as_ref()
            .map(|(dialog, _)| dialog.clone())
    }

    pub(super) fn close_release_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.updates.notes = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn install_downloaded_update(&mut self, release: &Release, cx: &mut Context<Self>) {
        let Some(package) = self
            .updates
            .download
            .clone()
            .filter(|download| &download.release == release)
        else {
            return;
        };
        self.handoff_update(package, cx);
    }

    #[cfg(target_os = "macos")]
    fn handoff_update(&mut self, package: std::sync::Arc<Downloaded>, cx: &mut Context<Self>) {
        cx.open_with_system(package.path());
    }

    #[cfg(target_os = "linux")]
    fn handoff_update(&mut self, package: std::sync::Arc<Downloaded>, cx: &mut Context<Self>) {
        let Some(asset) = &package.release.asset else {
            return;
        };
        let home = crate::app_paths::user_dir();
        let folder = std::env::var_os("APPIMAGE")
            .as_deref()
            .and_then(|path| std::path::Path::new(path).parent())
            .map(std::path::Path::to_owned)
            .unwrap_or(home);
        let picker = cx.prompt_for_new_path(&folder, Some(&asset.name));
        cx.spawn(async move |app, cx| match picker.await {
            Ok(Ok(Some(path))) => {
                let result = cx
                    .background_executor()
                    .spawn(async move { package.install(path) })
                    .await;
                let _ = app.update(cx, |app, cx| match result {
                    Ok(path) => {
                        cx.reveal_path(&path);
                        app.show_notice(
                            "Updated AppImage saved. Quit Laika before opening it.",
                            cx,
                        );
                    }
                    Err(error) => app.show_notice(error, cx),
                });
            }
            Ok(Err(error)) => {
                let _ = app.update(cx, |app, cx| {
                    app.show_notice(format!("Couldn’t choose an AppImage location. {error}"), cx);
                });
            }
            _ => {}
        })
        .detach();
    }
}
