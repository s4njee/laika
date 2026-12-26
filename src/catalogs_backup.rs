//! Backup review and recovery controls in the Catalogs dialog.

use super::*;

impl CatalogPanel {
    pub(super) fn render_backups(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let caption = px(t.typography.caption);
        let button = |label: &str, id: &str| {
            Button::new(label.to_owned())
                .id(ui::id(id))
                .variant(ButtonVariant::Outline)
                .size(ButtonSize::Small)
        };
        let rows: Vec<_> = self
            .backups
            .iter()
            .enumerate()
            .map(|(index, backup)| {
                let restore = backup.path.clone();
                let settings = backup.path.clone();
                let facts = format!(
                    "{} · {} · {}",
                    backup.details.date(),
                    crate::activity::file_size(backup.size),
                    backup.details.photos.map_or_else(
                        || "Photo count unavailable".into(),
                        |count| {
                            if count == 1 {
                                "1 photo".into()
                            } else {
                                format!("{count} photos")
                            }
                        }
                    )
                );
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .p(px(t.spacing.small))
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(t.radii.small))
                    .debug_selector(move || format!("backup-row-{index}"))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(facts))
                    .child(
                        div()
                            .text_color(p.text_muted)
                            .text_size(caption)
                            .child(backup.details.label()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .debug_selector(move || format!("restore-backup-copy-{index}"))
                                    .child(
                                        button("Restore a Copy…", &format!("restore-{index}"))
                                            .on_click(cx.listener(move |panel, _, _, cx| {
                                                panel.choose_recovery_path(restore.clone(), cx)
                                            })),
                                    ),
                            )
                            .when(
                                backup.details.kind == crate::backup::BackupKind::VerifiedArchive,
                                |row| {
                                    row.child(
                                        button(
                                            "Save Settings Archive…",
                                            &format!("save-backup-settings-{index}"),
                                        )
                                        .on_click(
                                            cx.listener(move |panel, _, _, cx| {
                                                panel.choose_settings_path(settings.clone(), cx)
                                            }),
                                        ),
                                    )
                                },
                            ),
                    )
            })
            .collect();

        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .debug_selector(|| "backup-list".into())
            .when(!self.restore_only, |body| {
                body.child(
                    div()
                        .text_color(p.text_muted)
                        .text_size(caption)
                        .child("Backups"),
                )
            })
            .when(self.restore_only, |body| {
                body.child("Choose a backup to open as a new catalog copy.")
            })
            .when(!self.unavailable && !self.restore_only, |body| {
                body.child(self.schedule.clone())
            })
            .children(self.backup_notice.clone().map(|notice| {
                div()
                    .debug_selector(|| "backup-notice".into())
                    .text_size(caption)
                    .child(notice)
            }))
            .when(self.restore_only, |body| {
                body.children(
                    self.error
                        .clone()
                        .map(|error| div().p(px(t.spacing.small)).bg(p.muted).child(error)),
                )
            })
            .when(rows.is_empty(), |body| {
                body.child("No backups in the catalog’s backup folders.")
            })
            .when(!rows.is_empty(), |body| {
                body.child(
                    div()
                        .id("catalog-backup-list-scroll")
                        .max_h(px(if self.restore_only { 345.0 } else { 156.0 }))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .children(rows),
                )
            })
            .child(
                div()
                    .text_size(caption)
                    .text_color(p.text_muted)
                    .truncate()
                    .child(self.backup_location.display().to_string()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        button("Browse for Backup…", "browse-backup")
                            .on_click(cx.listener(|panel, _, _, cx| panel.browse_backup(cx))),
                    )
                    .when(!self.unavailable && !self.restore_only, |row| {
                        row.child(
                            button(
                                if self.backup_busy {
                                    "Backing Up…"
                                } else {
                                    "Back Up Now"
                                },
                                "back-up-now",
                            )
                            .disabled(self.backup_busy)
                            .on_click(cx.listener(
                                |panel, _, _, cx| {
                                    let _ = panel.app.update(cx, |app, cx| app.back_up_now(cx));
                                },
                            )),
                        )
                    }),
            )
    }

    fn browse_backup(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose Backup".into()),
        });
        cx.spawn(async move |panel, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = panel.update(cx, |panel, cx| panel.choose_recovery_path(path, cx));
        })
        .detach();
    }

    fn choose_recovery_path(&mut self, source: PathBuf, cx: &mut Context<Self>) {
        let user = crate::app_paths::user_dir();
        let folder = self
            .current
            .parent()
            .filter(|path| path.is_dir())
            .unwrap_or(&user);
        let name = format!("{} Restored.laika", catalog_name(&self.current));
        let picker = cx.prompt_for_new_path(folder, Some(&name));
        let app = self.app.clone();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(path))) = picker.await else {
                return;
            };
            let _ = app.update(cx, |app, cx| app.recover_catalog_to(source, path, cx));
        })
        .detach();
    }

    fn choose_settings_path(&mut self, source: PathBuf, cx: &mut Context<Self>) {
        let user = crate::app_paths::user_dir();
        let picker = cx.prompt_for_new_path(&user, Some("Backup Settings.laika-settings"));
        let app = self.app.clone();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(path))) = picker.await else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    let _gate = crate::storage::Store::Backups.gate();
                    crate::backup::export_settings(&source, &path)
                })
                .await;
            let _ = app.update(cx, |app, cx| match result {
                Ok(()) => app.show_notice("Saved the backup’s settings archive.", cx),
                Err(error) => {
                    app.show_notice(format!("Couldn’t save the settings archive. {error}"), cx)
                }
            });
        })
        .detach();
    }
}
