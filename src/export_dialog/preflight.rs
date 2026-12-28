use super::*;
use crate::catalog::PhotoId;
use export::{Preflight, preflight};
use mkit::button::Variant;

pub(crate) struct Review {
    app: WeakEntity<Laika>,
    generation: u64,
    ids: Vec<(usize, PhotoId)>,
    settings: ExportSettings,
    findings: Option<Vec<Preflight>>,
}

impl Review {
    pub(crate) fn begin(
        app: &mut Laika,
        settings: ExportSettings,
        ids: Vec<PhotoId>,
        cx: &mut Context<Laika>,
    ) {
        let weak = cx.entity().downgrade();
        let generation = app.generation;
        let panel = cx.new(|_| Self {
            app: weak,
            generation,
            ids: ids.into_iter().enumerate().collect(),
            settings,
            findings: None,
        });
        let content = panel.clone();
        let focus = app.focus.clone();
        let dialog = cx.new(|_| {
            Dialog::with_content("Check export", move || content.clone()).return_focus_to(&focus)
        });
        let subscription = cx.subscribe(&dialog, |app, _, e: &OpenChanged, cx| {
            if !e.0 {
                app.close_export_dialog(cx);
            }
        });
        app.export_dialog = Some((dialog, subscription));
        panel.update(cx, |panel, cx| panel.check(false, true, cx));
        cx.notify();
    }

    fn check(&mut self, resolve: bool, start_if_ready: bool, cx: &mut Context<Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if resolve {
            let ids = self
                .findings
                .iter()
                .flatten()
                .filter(|f| f.masks)
                .filter_map(|f| f.photo)
                .collect();
            app.update(cx, |app, cx| app.update_masks(ids, cx));
        }
        self.findings = None;
        let generation = self.generation;
        let ids = self.ids.clone();
        let settings = self.settings.clone();
        let app = self.app.clone();
        cx.notify();
        cx.spawn(async move |panel, cx| {
            if resolve {
                loop {
                    if panel.upgrade().is_none() {
                        return;
                    }
                    let Ok(running) = app.update(cx, |app, _| {
                        app.generation == generation && app.mask_search_running()
                    }) else {
                        return;
                    };
                    if !running {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(150))
                        .await;
                }
            }
            let Ok(Some(items)) = app.update(cx, |app, _| {
                (app.generation == generation).then(|| {
                    ids.iter()
                        .filter(|&&(_, id)| app.catalog.contains(id))
                        .map(|&(_, id)| Item::from_app(app, id))
                        .collect::<Vec<_>>()
                })
            }) else {
                return;
            };
            let proxies = crate::smart_preview::Proxies::current();
            let findings = cx
                .background_executor()
                .spawn(async move {
                    items
                        .iter()
                        .filter_map(|item| preflight(item, &settings, proxies.as_ref()))
                        .collect::<Vec<_>>()
                })
                .await;
            panel
                .update(cx, |panel, cx| {
                    if findings.is_empty() && start_if_ready {
                        panel.write(false, cx);
                    } else {
                        panel.findings = Some(findings);
                        cx.notify();
                    }
                })
                .ok();
        })
        .detach();
    }

    fn write(&mut self, accept_smaller: bool, cx: &mut Context<Self>) {
        let omitted: HashSet<_> = self
            .findings
            .iter()
            .flatten()
            .filter(|f| f.blocked() || !accept_smaller)
            .filter_map(|f| f.photo)
            .collect();
        let mut settings = self.settings.clone();
        if accept_smaller {
            settings.dont_enlarge = true;
        }
        let started = self
            .app
            .update(cx, |app, cx| {
                if self.generation != app.generation || app.export_run.is_some() {
                    app.show_notice("Wait for the current export to finish", cx);
                    return false;
                }
                let items = self
                    .ids
                    .iter()
                    .filter(|&&(_, id)| !omitted.contains(&id) && app.catalog.contains(id))
                    .map(|&(index, id)| {
                        let mut item = Item::from_app(app, id);
                        item.sequence_offset = Some(index);
                        item
                    })
                    .collect();
                if omitted.is_empty() {
                    app.close_export_dialog(cx);
                }
                app.export_items(settings, items, cx);
                true
            })
            .unwrap_or(false);
        if started && !omitted.is_empty() {
            self.ids.retain(|(_, id)| omitted.contains(id));
            if let Some(findings) = &mut self.findings {
                findings.retain(|finding| finding.photo.is_some_and(|id| omitted.contains(&id)));
            }
            cx.notify();
        }
    }
}

impl Render for Review {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let t = theme(cx);
        let findings = self.findings.as_deref().unwrap_or_default();
        let ready = self.ids.len().saturating_sub(findings.len());
        let available = self
            .ids
            .len()
            .saturating_sub(findings.iter().filter(|f| f.blocked()).count());
        let button = |label: &str, id: &str| {
            Button::new(label.to_string())
                .id(ui::id(id))
                .size(ButtonSize::Small)
        };
        div()
            .w(px(560.0))
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            .text_color(p.text)
            .when(self.findings.is_none(), |panel| {
                panel.child("Checking originals, image sizes and masks…")
            })
            .when(self.findings.is_some(), |panel| {
                panel
                    .child(format!("{ready} ready · {} need review", findings.len()))
                    .child(
                        div()
                            .id("export-preflight-findings")
                            .max_h(px(320.0))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(t.spacing.small))
                            .children(findings.iter().map(|finding| {
                                let locate =
                                    finding.photo.filter(|_| finding.missing || finding.preview);
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_shrink_0()
                                    .child(finding.name.clone())
                                    .child(
                                        div()
                                            .text_color(p.text_muted)
                                            .child(finding.details.join(" · ")),
                                    )
                                    .when_some(locate, |row, id| {
                                        row.child(
                                            button(
                                                "Locate original…",
                                                &format!("preflight-locate-{id}"),
                                            )
                                            .variant(Variant::Ghost)
                                            .on_click(
                                                cx.listener(move |panel, _, _, cx| {
                                                    panel
                                                        .app
                                                        .update(cx, |app, cx| {
                                                            if app.generation == panel.generation {
                                                                app.locate_photo(id, cx);
                                                            }
                                                        })
                                                        .ok();
                                                }),
                                            ),
                                        )
                                    })
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(t.spacing.small))
                            .child(
                                button("Check again", "preflight-refresh")
                                    .variant(Variant::Ghost)
                                    .on_click(
                                        cx.listener(|panel, _, _, cx| {
                                            panel.check(false, false, cx)
                                        }),
                                    ),
                            )
                            .when(findings.iter().any(|f| f.masks), |row| {
                                row.child(
                                    button("Update masks and wait", "preflight-masks")
                                        .variant(Variant::Ghost)
                                        .on_click(cx.listener(|panel, _, _, cx| {
                                            panel.check(true, false, cx)
                                        })),
                                )
                            }),
                    )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(t.spacing.small))
                    .child(
                        button("Cancel", "preflight-cancel")
                            .variant(Variant::Ghost)
                            .on_click(cx.listener(|panel, _, _, cx| {
                                panel
                                    .app
                                    .update(cx, |app, cx| app.close_export_dialog(cx))
                                    .ok();
                            })),
                    )
                    .when(self.findings.is_some(), |row| {
                        row.when(available > ready, |row| {
                            row.child(
                                button("Export with available pixels", "preflight-accept-smaller")
                                    .variant(Variant::Secondary)
                                    .on_click(cx.listener(|panel, _, _, cx| panel.write(true, cx))),
                            )
                        })
                        .child(
                            button("Export ready photos", "preflight-export-ready")
                                .disabled(ready == 0)
                                .on_click(cx.listener(|panel, _, _, cx| panel.write(false, cx))),
                        )
                    }),
            )
    }
}
