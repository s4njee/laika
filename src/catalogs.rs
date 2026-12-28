//! Catalog files: the catalog dialog (current, recent, new, open), switching catalogs, the
//! empty-catalog screen, and adding the bundled sample shoot on request.

use crate::settings::RECENT;
use std::path::{Path, PathBuf};

use gpui_pre::{
    AnyElement, AppContext, Context, Entity, FontWeight, IntoElement, PathPromptOptions, Render,
    Subscription, WeakEntity, Window, div, prelude::*, px,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::checkbox::{self, Checkbox};
use mkit::text_field::{InputChanged, TextField};
use mkit::select::{self, OptionItem, Select};
use std::sync::{Arc, Mutex};
use mkit::dialog::{Dialog, OpenChanged};
use mkit::empty_state::EmptyState;

use crate::app::{Preview, Laika};
use crate::assets::Icon;
use crate::catalog::{Catalog, Origin, PhotoId, Source, sample_shoot};
use crate::db::Db;
use crate::photos_sync::Following;
use crate::host;
use crate::save::{Backup, BackupSchedule, Store};
use crate::ui::{self, MONO, icon, palette, theme};

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "catalogs_backup.rs"]
mod backup_view;

/// The dialog's content.
pub struct CatalogPanel {
    app: WeakEntity<Laika>,
    current: PathBuf,
    current_name: String,
    recent: Vec<PathBuf>,
    error: Option<String>,
    backups: Vec<Backup>,
    backup_location: PathBuf,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    restore_only: bool,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    backup_notice: Option<String>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    backup_busy: bool,
    unavailable: bool,
    schedule: Entity<Select>,
    /// "Automatically write changes into XMP".
    auto_write: Entity<Checkbox>,
    /// Photos whose catalog metadata hasn't been saved to their files.
    unsaved_metadata: usize,
    /// This catalog's names for the red, yellow, green, blue and purple labels.
    label_fields: Vec<Entity<TextField>>,
    /// A backup the person asked to restore, awaiting confirmation.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    confirm_restore: Option<Backup>,
    /// The Photos library this catalog follows, and how that stands.
    following: Option<Following>,
    _subscriptions: Vec<Subscription>,
}

fn catalog_name(path: &Path) -> String {
    path.file_stem().map_or_else(|| path.display().to_string(), |s| s.to_string_lossy().into_owned())
}

impl Render for CatalogPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.restore_only {
            return div().w(px(520.0)).max_w_full().child(self.render_backups(cx)).into_any_element();
        }
        let p = palette(cx);
        let t = theme(cx);
        let recent: Vec<AnyElement> = self
            .recent
            .iter()
            .filter(|path| **path != self.current)
            .enumerate()
            .map(|(i, path)| {
                let exists = path.exists();
                let target = path.clone();
                ui::list_row(format!("recent-catalog-{i}"), false, cx)
                    .h(px(t.controls.large))
                    .when(!exists, |e| e.opacity(0.5))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w(px(0.0))
                            .child(catalog_name(path))
                            .child(
                                div()
                                    .font_family(MONO)
                                    .text_size(px(t.typography.caption))
                                    .text_color(p.text_muted)
                                    .truncate()
                                    .child(path.display().to_string()),
                            ),
                    )
                    .when(!exists, |e| e.child(div().text_color(p.text_muted).child("Not found")))
                    .on_click(cx.listener(move |panel, _, _, cx| {
                        let target = target.clone();
                        panel.app.update(cx, |app, cx| app.open_catalog_at(target, false, cx)).ok();
                    }))
                    .into_any_element()
            })
            .collect();
        let has_recent = !recent.is_empty();
        div()
            .w(px(460.0))
            .flex()
            .flex_col()
            .gap(px(t.spacing.large))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(t.spacing.xsmall))
                    .child(div().text_color(p.text_muted).text_size(px(t.typography.caption)).child("Open now"))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(self.current_name.clone()))
                    .child(
                        div()
                            .font_family(MONO)
                            .text_size(px(t.typography.caption))
                            .text_color(p.text_muted)
                            .truncate()
                            .child(self.current.display().to_string()),
                    ),
            )
            .when(has_recent, |e| {
                e.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().text_color(p.text_muted).text_size(px(t.typography.caption)).child("Recent"))
                        .children(recent),
                )
            })
            .when_some(self.error.clone(), |e, error| {
                e.child(div().p(px(t.spacing.medium)).rounded(px(t.radii.medium)).bg(p.muted).child(error))
            })
            .child(self.render_backups(cx))
            .when(host::PHOTOS_LIBRARY, |e| e.child(self.render_following(cx)))
            .child(self.render_metadata(cx))
            .child(self.render_labels(cx))
            .child(
                div()
                    .flex()
                    .gap(px(t.spacing.small))
                    .child(
                        Button::new("New catalog…")
                            .id(ui::id("new-catalog"))
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|panel, _, _, cx| {
                                let dir = panel.current.parent().map(Path::to_path_buf).unwrap_or_default();
                                let target = cx.prompt_for_new_path(&dir, Some("Untitled.laika"));
                                cx.spawn(async move |panel, cx| {
                                    let Ok(Ok(Some(path))) = target.await else { return };
                                    panel
                                        .update(cx, |panel, cx| {
                                            panel.app.update(cx, |app, cx| app.open_catalog_at(path, true, cx)).ok();
                                        })
                                        .ok();
                                })
                                .detach();
                            })),
                    )
                    .child(
                        Button::new("Open catalog…")
                            .id(ui::id("open-catalog"))
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|_, _, _, cx| {
                                let picked = cx.prompt_for_paths(PathPromptOptions {
                                    files: true,
                                    directories: false,
                                    multiple: false,
                                    prompt: Some("Open".into()),
                                });
                                cx.spawn(async move |panel, cx| {
                                    let Ok(Ok(Some(paths))) = picked.await else { return };
                                    let Some(path) = paths.into_iter().next() else { return };
                                    panel
                                        .update(cx, |panel, cx| {
                                            panel.app.update(cx, |app, cx| app.open_catalog_at(path, false, cx)).ok();
                                        })
                                        .ok();
                                })
                                .detach();
                            })),
                    ),
            ).into_any_element()
    }
}

impl CatalogPanel {
    fn render_labels(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .child(div().text_color(p.text_muted).text_size(px(t.typography.caption)).child("Colour labels"))
            .child(div().flex().gap(px(t.spacing.small)).children(self.label_fields.iter().enumerate().map(|(index, field)| {
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.xsmall))
                    .child(ui::label_dot(index, 8.0))
                    .child(div().flex_1().min_w(px(0.0)).child(field.clone()))
            })))
            .child(
                div()
                    .text_size(px(t.typography.caption))
                    .text_color(p.text_muted)
                    .child("Names are saved to files as the label, so use the names your other apps use (Lightroom's default set is Red, Yellow, Green, Blue, Purple)."),
            )
    }

    /// The Photos library the catalog follows: where it is, how up to date the catalog is
    /// with it, and the two things to do about it.
    fn render_following(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let caption = |text: String| div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(text);
        let section = div().flex().flex_col().gap(px(t.spacing.small)).child(caption("Apple Photos".into()));
        let Some(following) = self.following.clone() else {
            return section.child(caption(
                "This catalog doesn't follow a Photos library. To have it keep up with one, import the library with “Keep this catalog in sync with the library” ticked.".into(),
            ));
        };
        section
            .child(div().font_family(MONO).text_size(px(t.typography.caption)).text_color(p.text_muted).truncate().child(following.library.clone()))
            .when_some(following.error.clone(), |e, (message, needs_access)| {
                e.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(t.spacing.small))
                        .p(px(t.spacing.medium))
                        .rounded(px(t.radii.medium))
                        .bg(p.muted)
                        .child(message)
                        .when(needs_access && host::PROGRAMS, |e| {
                            e.child(div().child(
                                Button::new("Open Full Disk Access settings")
                                    .id(ui::id("following-open-fda"))
                                    .variant(ButtonVariant::Outline)
                                    .size(ButtonSize::Small)
                                    .on_click(|_, _, cx| crate::web_link::open_full_disk_access(cx)),
                            ))
                        }),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(t.spacing.small))
                    .child(div().min_w(px(0.0)).text_size(px(t.typography.caption)).debug_selector(|| "following-standing".into()).child(following.standing.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap(px(t.spacing.small))
                            .child(
                                Button::new("Stop following")
                                    .id(ui::id("stop-following-photos"))
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::Small)
                                    .on_click(cx.listener(|panel, _, _, cx| {
                                        panel.app.update(cx, |app, cx| app.stop_following_photos(cx)).ok();
                                    })),
                            )
                            .child(
                                Button::new("Sync now")
                                    .id(ui::id("sync-photos-now"))
                                    .variant(ButtonVariant::Outline)
                                    .size(ButtonSize::Small)
                                    .disabled(following.reading)
                                    .loading(following.reading)
                                    .on_click(cx.listener(|panel, _, _, cx| {
                                        panel.app.update(cx, |app, cx| app.sync_photos_library(cx)).ok();
                                    })),
                            ),
                    ),
            )
    }

    fn render_metadata(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let unsaved = self.unsaved_metadata;
        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .child(div().text_color(p.text_muted).text_size(px(t.typography.caption)).child("Metadata"))
            .child(self.auto_write.clone())
            .child(
                div()
                    .text_size(px(t.typography.caption))
                    .text_color(p.text_muted)
                    .child("Ratings, keywords, titles, captions and develop settings go into JPEG, PNG, TIFF and DNG files, and into .xmp sidecars for RAW and HEIC, where Lightroom and Bridge read them. Apple Photos originals are never written."),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(t.spacing.small))
                    .child(div().text_size(px(t.typography.caption)).child(match unsaved {
                        0 => "Every file is up to date.".to_string(),
                        1 => "1 photo has changes not saved to its file.".to_string(),
                        n => format!("{n} photos have changes not saved to their files."),
                    }))
                    .child(
                        Button::new("Save to files")
                            .id(ui::id("save-all-metadata"))
                            .variant(ButtonVariant::Secondary)
                            .size(ButtonSize::Small)
                            .disabled(unsaved == 0)
                            .on_click(cx.listener(|panel, _, _, cx| {
                                panel.app.update(cx, |app, cx| app.save_all_metadata(cx)).ok();
                                panel.unsaved_metadata = 0;
                                cx.notify();
                            })),
                    ),
            )
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn render_backups(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let rows: Vec<AnyElement> = self
            .backups
            .iter()
            .take(5)
            .enumerate()
            .map(|(i, backup)| {
                let pending = backup.clone();
                div()
                    .h(px(t.controls.medium))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(t.spacing.small))
                    .child(div().font_family(MONO).text_size(px(t.typography.caption)).truncate().child(backup.label.clone()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(t.spacing.small))
                            .child(
                                div()
                                    .text_size(px(t.typography.caption))
                                    .text_color(p.text_muted)
                                    .child(format!("{:.1} MB", backup.size as f64 / 1_048_576.0)),
                            )
                            .child(
                                Button::new(if self.unavailable { "Recover a copy…" } else { "Restore…" })
                                    .id(ui::id(&format!("restore-{i}")))
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::Small)
                                    .on_click(cx.listener(move |panel, _, _, cx| {
                                        panel.confirm_restore = Some(pending.clone());
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        let confirm = self.confirm_restore.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .child(div().text_color(p.text_muted).text_size(px(t.typography.caption)).child("Backups"))
            .when(!self.unavailable, |e| e.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.small))
                    .child(div().flex_none().child("Back up"))
                    .child(div().flex_1().min_w(px(0.0)).child(self.schedule.clone())),
            ))
            .children(rows)
            .when(self.backups.is_empty(), |e| {
                e.child(div().text_color(p.text_muted).child("No backups yet."))
            })
            .when_some(confirm, |e, backup| {
                let target = backup.path.clone();
                e.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(t.spacing.small))
                        .p(px(t.spacing.medium))
                        .rounded(px(t.radii.medium))
                        .bg(p.muted)
                        .child(if self.unavailable {
                            format!("Recover the backup from {} into a new catalog? The original file will be left as it is.", backup.label)
                        } else {
                            format!("Replace {} with the backup from {}? The catalog as it is now is backed up first, so this can be undone.", self.current_name, backup.label)
                        })
                        .child(
                            div()
                                .flex()
                                .gap(px(t.spacing.small))
                                .child(
                                    Button::new(if self.unavailable { "Choose recovery location…" } else { "Restore" })
                                        .id(ui::id("confirm-restore"))
                                        .variant(if self.unavailable { ButtonVariant::Secondary } else { ButtonVariant::Destructive })
                                        .size(ButtonSize::Small)
                                        .on_click(cx.listener(move |panel, _, _, cx| {
                                            panel.confirm_restore = None;
                                            let target = target.clone();
                                            if panel.unavailable {
                                                let dir = panel.current.parent().map(Path::to_path_buf).unwrap_or_default();
                                                let recovery = cx.prompt_for_new_path(&dir, Some("Recovered.laika"));
                                                cx.spawn(async move |panel, cx| {
                                                    let Ok(Ok(Some(path))) = recovery.await else { return };
                                                    panel.update(cx, |panel, cx| {
                                                        panel.app.update(cx, |app, cx| app.recover_catalog_to(target, path, cx)).ok();
                                                    }).ok();
                                                }).detach();
                                            } else {
                                                panel.app.update(cx, |app, cx| app.restore_backup(target, cx)).ok();
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("Cancel")
                                        .id(ui::id("cancel-restore"))
                                        .variant(ButtonVariant::Ghost)
                                        .size(ButtonSize::Small)
                                        .on_click(cx.listener(|panel, _, _, cx| {
                                            panel.confirm_restore = None;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(t.spacing.small))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .font_family(MONO)
                            .text_size(px(t.typography.caption))
                            .text_color(p.text_muted)
                            .truncate()
                            .child(self.backup_location.display().to_string()),
                    )
                    .when(!self.unavailable, |e| e.child(
                        Button::new("Back up now")
                            .id(ui::id("back-up-now"))
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|panel, _, _, cx| {
                                panel.app.update(cx, |app, cx| app.back_up_now(cx)).ok();
                            })),
                    )),
            )
    }
}

impl Laika {
    /// Bring an open Catalogs dialog up to date (after a backup, restore or switch).
    pub fn refresh_catalog_panel(&mut self, cx: &mut Context<Self>) {
        let Some((_, panel, _)) = &self.catalog_dialog else { return };
        let (current, current_name) = (self.catalog_path.clone(), self.catalog.name.clone());
        let backups = self.catalog_backups();
        let backup_location = self.catalog_backup_location();
        let unsaved = self.unsaved_metadata_count();
        let auto_write = self.auto_write_xmp;
        let following = self.following();
        let unavailable = self.db.is_none();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let (notice, busy) = (self.backup_watch.notice.clone(), self.backup_watch.manual_busy);
        panel.update(cx, |panel, cx| {
            panel.following = following;
            panel.current = current;
            panel.current_name = current_name;
            panel.backups = backups;
            panel.backup_location = backup_location;
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            {
                panel.backup_notice = notice;
                panel.backup_busy = busy;
            }
            panel.unavailable = unavailable;
            panel.unsaved_metadata = unsaved;
            panel.auto_write.update(cx, |c, cx| c.set_checked(auto_write, cx));
            cx.notify();
        });
    }

    pub fn open_catalogs(&mut self, cx: &mut Context<Self>) {
        self.open_catalogs_view(false, cx);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn open_restore_backups(&mut self, cx: &mut Context<Self>) {
        if let Some((_, panel, _)) = &self.catalog_dialog {
            panel.update(cx, |panel, cx| {
                panel.restore_only = true;
                cx.notify();
            });
        } else {
            self.open_catalogs_view(true, cx);
        }
    }

    fn open_catalogs_view(&mut self, restore_only: bool, cx: &mut Context<Self>) {
        // The dialog is about catalog files: others to open, backups, what is saved to photos' files.
        if !host::CATALOG_FILES || self.catalog_dialog.is_some() {
            return;
        }
        let app = cx.entity().downgrade();
        let (current, recent) = (self.catalog_path.clone(), self.prefs.get(&RECENT).clone());
        let current_name = self.catalog.name.clone();
        let backups = self.catalog_backups();
        let backup_location = self.catalog_backup_location();
        let schedule_id = self.backup_schedule.id();
        let (auto_write_on, unsaved_metadata) = (self.auto_write_xmp, self.unsaved_metadata_count());
        let label_names = self.catalog.label_names.clone();
        let following = self.following();
        let unavailable = self.db.is_none();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let (notice, busy) = (self.backup_watch.notice.clone(), self.backup_watch.manual_busy);
        let panel = cx.new(|cx| {
            let auto_write = cx.new(|_| Checkbox::controlled("Automatically write changes into XMP", auto_write_on));
            let auto_write_subscription = cx.subscribe(&auto_write, |panel: &mut CatalogPanel, checkbox, e: &checkbox::ChangeRequested, cx| {
                let on = e.0;
                let actual = panel.app.update(cx, |app, cx| {
                    app.set_auto_write(on, cx);
                    app.auto_write_xmp
                }).unwrap_or(false);
                checkbox.update(cx, |checkbox, cx| checkbox.set_checked(actual, cx));
                if actual {
                    panel.unsaved_metadata = 0;
                }
                cx.notify();
            });
            let mut subscriptions = vec![auto_write_subscription];
            let label_fields: Vec<Entity<TextField>> = label_names
                .iter()
                .enumerate()
                .map(|(index, name)| {
                    let field = cx.new(|cx| {
                        let mut field = TextField::new(cx);
                        field.set_value(name.clone(), cx);
                        field
                    });
                    subscriptions.push(cx.subscribe(&field, move |panel: &mut CatalogPanel, _, e: &InputChanged, cx| {
                        let name = e.0.clone();
                        panel.app.update(cx, |app, cx| app.rename_label(index, &name, cx)).ok();
                    }));
                    field
                })
                .collect();
            let schedule = cx.new(|_| {
                Select::controlled(
                    "Back up",
                    BackupSchedule::ALL.iter().map(|s| OptionItem::new(s.id(), s.label())).collect(),
                    Some(schedule_id.into()),
                )
            });
            let subscription = cx.subscribe(&schedule, |panel: &mut CatalogPanel, select, e: &select::ValueChanged, cx| {
                let chosen = BackupSchedule::from_id(e.0.as_deref().unwrap_or_default());
                let actual = panel.app.update(cx, |app, cx| {
                    app.set_backup_schedule(chosen, cx);
                    app.backup_schedule
                }).unwrap_or(chosen);
                select.update(cx, |s, cx| s.set_value(Some(actual.id().into()), cx));
            });
            subscriptions.push(subscription);
            CatalogPanel {
                app,
                current,
                current_name,
                recent,
                error: None,
                backups,
                backup_location,
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                restore_only,
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                backup_notice: notice,
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                backup_busy: busy,
                unavailable,
                schedule,
                auto_write,
                unsaved_metadata,
                label_fields,
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                confirm_restore: None,
                following,
                _subscriptions: subscriptions,
            }
        });
        let content = panel.clone();
        let focus = self.focus.clone();
        let title = if restore_only { "Restore from Backup" } else { "Catalogs" };
        let dialog = cx.new(|_| Dialog::with_content(title, move || content.clone()).return_focus_to(&focus));
        let subscription = cx.subscribe(&dialog, |this, _, e: &OpenChanged, cx| {
            if !e.0 {
                this.catalog_dialog = None;
                    this.undo_log.end_text_edit();
                cx.notify();
            }
        });
        self.catalog_dialog = Some((dialog, panel, subscription));
        cx.notify();
    }

    /// Open the catalog at `path`, or create a new empty one there when `create` is set. On
    /// failure the current catalog stays open and the dialog shows why.
    pub fn open_catalog_at(&mut self, path: PathBuf, create: bool, cx: &mut Context<Self>) {
        if !self.undo_log.trash_pending.is_empty() {
            self.show_notice("Wait for Move to Trash to finish before switching catalogs.", cx);
            return;
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if !create && self.sample_session.as_ref().is_some_and(|session| session.return_path == path) {
            self.close_sample_catalog(cx);
            return;
        }
        if !create && path == self.catalog_path && self.db.is_some() {
            self.catalog_dialog = None;
            cx.notify();
            return;
        }
        // Never leave edits behind: if they can't be written, stay on this catalog.
        if let Err(error) = self.flush_blocking() {
            let message = format!("Couldn't save changes to {} before switching: {error}", self.catalog.name);
            match &self.catalog_dialog {
                Some((_, panel, _)) => panel.update(cx, |panel, cx| {
                    panel.error = Some(message);
                    cx.notify();
                }),
                None => self.show_notice(message, cx),
            }
            return;
        }
        let opened = if create {
            Db::create(&path, &catalog_name(&path))
        } else {
            Db::open(&path).and_then(|db| match db.load()? {
                Some(catalog) => Ok((db, catalog)),
                None => Err(format!("{} isn't a Laika catalog.", catalog_name(&path))),
            })
        };
        match opened {
            Ok((db, catalog)) => {
                self.replace_catalog(Arc::new(Mutex::new(db)), catalog, path, cx);
                self.catalog_dialog = None;
                let name = self.catalog.name.clone();
                self.show_notice(format!("Opened {name}"), cx);
            }
            Err(error) => match &self.catalog_dialog {
                Some((_, panel, _)) => panel.update(cx, |panel, cx| {
                    panel.error = Some(error);
                    cx.notify();
                }),
                None => self.show_notice(error, cx),
            },
        }
        cx.notify();
    }

    fn recover_catalog_to(&mut self, backup: PathBuf, path: PathBuf, cx: &mut Context<Self>) {
        let generation = self.generation;
        let copy = path.clone();
        let job = cx.background_executor().spawn(async move {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            {
                let _gate = crate::storage::Store::Backups.gate();
                crate::backup::recover(&backup, &copy)
            }
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            Db::recover_to(&backup, &copy)
        });
        cx.spawn(async move |app, cx| {
            let result = job.await;
            app.update(cx, |app, cx| match result {
                Ok((db, catalog)) if app.generation == generation
                    && app.undo_log.trash_pending.is_empty() && !app.activity.running("Import")
                    && !app.activity.running("Import from Apple Photos") && app.flush_blocking().is_ok() => {
                    app.replace_catalog(Arc::new(Mutex::new(db)), catalog, path, cx);
                    app.catalog_dialog = None;
                    app.show_notice("Opened the restored catalog copy.", cx);
                }
                Ok(_) => app.show_notice(format!("Saved a recovered catalog at {}.", path.display()), cx),
                Err(error) => match &app.catalog_dialog {
                    Some((_, panel, _)) => panel.update(cx, |panel, cx| {
                        panel.error = Some(format!("Couldn’t restore the backup. {error}"));
                        cx.notify();
                    }),
                    None => app.show_notice(format!("Couldn’t restore the backup. {error}"), cx),
                },
            }).ok();
        }).detach();
    }

    /// Swap in another catalog. Background work from the previous one is discarded: every job
    /// checks the generation it started in before touching the app.
    pub fn replace_catalog(&mut self, store: Store, catalog: Catalog, path: PathBuf, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.clear_video_scrub(cx);
        self.close_annotate(cx);
        self.cutout_colour = None;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            self.publish_dialog = None;
            if let Some(progress) = self.publish_progress.take() {
                progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        #[cfg(not(target_family = "wasm"))]
        {
            self.print_dialog = None;
            self.slideshow_dialog = None;
            if let Some(player) = self.slideshow_window.take() {
                let _ = player.update(cx, |_, window, _| window.remove_window());
            }
        }
        self.activity.detach_catalog(self.generation);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let second_parent = self.close_second_window(cx);
        if let Some((id, _)) = self.activity.thumbnails.take() {
            self.finish_activity(Some(id), "Thumbnail building stopped when the catalog changed", Vec::new(), None, cx);
        }
        self.stop_keyword_painter(cx);
        #[cfg(not(target_family = "wasm"))]
        if let Some(copy) = self.clipboard_photo_cancel.take() {
            copy.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.generation += 1;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            self.lightroom_dialog = None;
            self.catalog_transfer_dialog = None;
            self.close_tether(cx);
            self.stop_folder_watches(cx);
            self.welcome_startup = false;
            self.welcome_dismissed = false;
        }
        for (_, thumb) in self.thumbs.drain() {
            cx.drop_image(thumb.image, None);
        }
        for image in [self.loupe.image.borrow_mut().take(), self.loupe.before.borrow_mut().take()].into_iter().flatten() {
            cx.drop_image(image, None);
        }
        self.review.clear(cx);
        self.aids.clear_catalog();
        self.clear_hover_preview(cx);
        self.forget_detail_pane(cx);
        self.forget_profile_thumbs(cx);
        self.quick.forget_photo(cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.close_video_loupe(cx);
        self.thumb_queue.clear();
        self.thumb_pending.clear();
        self.thumb_failed.clear();
        self.thumb_seen.clear();
        self.thumb_workers = 0;
        self.finder.clear_catalog();
        self.sync_choices = None;
        self.preview = Preview::default();
        self.preview_error = None;
        self.gallery = None;
        self.timeline = None;
        self.map = Default::default();
        self.timeline_list.reset(0);
        self.dirty.clear();
        self.deleted.clear();
        self.undo_log = Default::default();
        self.catalog_dirty = false;
        self.save_error = None;
        self.pending_write = None;
        self.pending_ui = None;
        self.retry_task = None;
        self.last_saved = None;
        self.importing = false;
        self.import_dialog = None;
        self.context_menu = None;
        self.history_dialog = None;
        self.previous_selection = None;
        self.retouch.reset();

        self.selected = catalog.photos().first().map_or(0, |p| p.id);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.reset_people_view(cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.reset_similarity(cx);
        self.catalog = catalog;
        let ui = crate::save::lock(&store).load_ui();
        self.db = Some(store);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            self.welcome_pending = false;
            if self.sample_session.as_ref().is_some_and(|session| !session.contains_catalog(&path)) {
                self.sample_session = None;
            }
        }
        self.catalog_path = path.clone();
        self.initialize_catalog_settings();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.watch_backups(cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.refresh_folder_watches(cx);
        self.reset_metadata_sync();
        self.open_smart_previews();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let remember_catalog = self.prefs_enabled && self.sample_session.is_none();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let remember_catalog = self.prefs_enabled;
        if remember_catalog {
            self.change_preferences(cx, |prefs| prefs.opened(&path));
        }
        // The filter comes from the catalog being opened (`apply_ui_state`).
        self.apply_ui_state(ui.as_ref(), cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if let Some(parent) = second_parent {
            let generation = self.generation;
            cx.defer(move |cx| {
                let _ = parent.update(cx, |app, window, cx| {
                    if app.generation == generation {
                        app.open_second_window(window, false, cx);
                    }
                });
            });
        }
        self.folders_panel.missing_folders.clear();
        self.check_folders(cx);
        self.watch_photos_library(cx);
        self.sync_controls(cx);
        self.sync_metadata(cx);
        self.sync_failure_alert(cx);
        self.request_develop(cx);
        self.refresh_catalog_panel(cx);
        self.save_now(cx);
        self.check_files(None, cx);
        cx.notify();
    }

    /// Add the bundled sample shoot to this catalog (once).
    pub fn add_sample_shoot(&mut self, cx: &mut Context<Self>) {
        if host::CATALOG_FILES && self.db.is_none() {
            self.open_catalogs(cx);
            return;
        }
        if self.catalog.photos().iter().any(|p| matches!(p.origin, Origin::Sample(_))) {
            self.set_source(Source::Folder("2026-09 Iceland".into()), cx);
            return;
        }
        let (photos, collections) = sample_shoot(self.catalog.next_id(), self.catalog.next_batch);
        let ids: Vec<PhotoId> = photos.iter().map(|p| p.id).collect();
        for collection in collections {
            if !self.catalog.collections.iter().any(|c| c.id == collection.id) {
                self.catalog.collections.push(collection);
            }
        }
        self.catalog.add_photos(photos);
        self.dirty.extend(ids.iter().copied());
        self.catalog.next_batch += 1;
        self.catalog_dirty = true;
        self.save_now(cx);
        if let Some(&first) = ids.first() {
            self.select(first, cx);
        }
        self.set_source(Source::Folder("2026-09 Iceland".into()), cx);
        cx.notify();
    }

    /// What the Library and Develop show when the catalog has no photos yet.
    pub fn render_empty_catalog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        // Where there is nothing to import from, the sample photos are the way in.
        let unavailable = host::CATALOG_FILES && self.db.is_none();
        let title = if self.safe_mode && unavailable { "No catalog open".into() } else if unavailable { "Catalog unavailable".into() } else { format!("{} is empty", self.catalog.name) };
        let description = if self.safe_mode && unavailable {
            "Open Catalogs to choose a catalog for this session."
        } else if unavailable {
            "Open another catalog, or recover a backup into a new file. The original catalog won't be changed."
        } else if host::PHOTOS_LIBRARY {
            "Import photos from files or your Apple Photos library. Originals stay where they are."
        } else if host::FILES {
            "Import photos from files. Originals stay where they are."
        } else {
            "Start with the sample photos to try the Library and Develop."
        };
        div().flex_1().flex().items_center().justify_center().bg(p.background).child(
            EmptyState::new(title)
                .id(ui::id("empty-catalog"))
                .icon(icon(Icon::Gallery, 24.0, p.text_muted))
                .description(description)
                .action(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .children((host::FILES && !unavailable).then(|| {
                            Button::new("Import photos…")
                                .id(ui::id("empty-import"))
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|this, _, window, cx| this.open_import(window, cx)))
                        }))
                        .children((!unavailable && !host::CATALOG_FILES).then(||
                            Button::new("Try with sample photos")
                                .id(ui::id("empty-samples"))
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| this.add_sample_shoot(cx)))
                        ))
                        .children(unavailable.then(|| Button::new("Open Catalogs…")
                            .id(ui::id("empty-recovery"))
                            .on_click(cx.listener(|this, _, _, cx| this.open_catalogs(cx))))),
                ),
        ).into_any_element()
    }
}
