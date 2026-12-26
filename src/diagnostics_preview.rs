//! Review a local diagnostics snapshot before choosing a destination.

use std::{path::PathBuf, sync::Arc};

use gpui_pre::{
    AppContext, Context, Entity, IntoElement, ScrollHandle, Subscription, WeakEntity, Window, div,
    point, prelude::*, px,
};
use mkit::{
    button::{Button, Size, Variant},
    dialog::{Dialog, OpenChanged},
    select::{OptionItem, Select, ValueChanged},
};

use super::{Bundle, collect_bundle};
use crate::{
    app::Laika,
    ui::{self, MONO, palette, theme},
};

const PAGE_BYTES: usize = 12 * 1024;

#[derive(Default)]
pub(crate) struct Diagnostics {
    preparing: bool,
    dialog: Option<(Entity<Dialog>, Subscription)>,
}

struct Preview {
    app: WeakEntity<Laika>,
    bundle: Arc<Bundle>,
    file: Entity<Select>,
    index: usize,
    page: usize,
    scroll: ScrollHandle,
    saving: bool,
    error: Option<String>,
    _file_change: Subscription,
}

impl Preview {
    fn new(bundle: Bundle, app: WeakEntity<Laika>, cx: &mut Context<Self>) -> Self {
        let file = cx.new(|_| {
            Select::new(
                "File in diagnostics ZIP",
                bundle
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| OptionItem::new(index.to_string(), entry.name.clone()))
                    .collect(),
                Some("1".into()),
            )
        });
        let file_change = cx.subscribe(&file, |preview, _, event: &ValueChanged, cx| {
            if let Some(index) = event.0.as_deref().and_then(|id| id.parse::<usize>().ok())
                && index < preview.bundle.entries.len()
            {
                preview.index = index;
                preview.change_page(0, cx);
            }
        });
        Self {
            app,
            bundle: Arc::new(bundle),
            file,
            index: 1,
            page: 0,
            scroll: ScrollHandle::new(),
            saving: false,
            error: None,
            _file_change: file_change,
        }
    }

    fn change_page(&mut self, page: usize, cx: &mut Context<Self>) {
        self.page = page;
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.saving = true;
        self.error = None;
        let bundle = self.bundle.clone();
        let app = self.app.clone();
        let window = window.window_handle();
        let home = crate::app_paths::user_dir();
        let downloads = home.join("Downloads");
        let start = if downloads.is_dir() {
            &downloads
        } else {
            &home
        };
        let suggestion = format!(
            "Laika-Diagnostics-{}.zip",
            chrono::Local::now().format("%Y-%m-%d-%H%M%S")
        );
        let chooser = cx.prompt_for_new_path(start, Some(&suggestion));
        cx.spawn(async move |preview, cx| {
            let target = match chooser.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => {
                    let _ = preview.update(cx, |preview, cx| {
                        preview.saving = false;
                        cx.notify();
                    });
                    return;
                }
                Ok(Err(error)) => {
                    let _ = preview.update(cx, |preview, cx| {
                        preview.saving = false;
                        preview.error = Some(format!(
                            "Couldn’t choose where to save diagnostics. {error}"
                        ));
                        cx.notify();
                    });
                    return;
                }
            };
            let target = with_zip_extension(target);
            let result = cx
                .background_executor()
                .spawn(async move { bundle.write(&target).map_err(|error| error.to_string()) })
                .await;
            match result {
                Ok(()) => {
                    let _ = window.update(cx, |_, window, cx| {
                        let _ = app.update(cx, |app, cx| {
                            app.close_diagnostics_preview(window, cx);
                            app.show_notice("Diagnostics saved locally.", cx);
                        });
                    });
                }
                Err(error) => {
                    let _ = preview.update(cx, |preview, cx| {
                        preview.saving = false;
                        preview.error = Some(format!("Couldn’t save diagnostics. {error}"));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
        cx.notify();
    }
}

fn with_zip_extension(path: PathBuf) -> PathBuf {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        return path;
    }
    let mut name = path.into_os_string();
    name.push(".zip");
    PathBuf::from(name)
}

fn text_page(text: &str, page: usize) -> (&str, usize) {
    let pages = text.len().div_ceil(PAGE_BYTES).max(1);
    let start = text.ceil_char_boundary((page * PAGE_BYTES).min(text.len()));
    let end = text.ceil_char_boundary(((page + 1) * PAGE_BYTES).min(text.len()));
    (&text[start..end], pages)
}

impl gpui_pre::Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let p = palette(cx);
        let text = std::str::from_utf8(&self.bundle.entries[self.index].bytes)
            .expect("diagnostic entries contain UTF-8");
        let (page, pages) = text_page(text, self.page);
        let page_number = self.page;
        let small = |label: &str, id: &'static str| {
            Button::new(label.to_owned())
                .id(ui::id(id))
                .size(Size::Small)
                .variant(Variant::Secondary)
        };
        div().flex().flex_col().gap(px(t.spacing.small)).w(px(520.0)).max_w_full()
            .child(div().child("Review the files that will go into the ZIP. Logs can contain filenames and paths. The ZIP is saved locally."))
            .child(div().debug_selector(|| "diagnostics-file-selector".into()).child(self.file.clone()))
            .child(div().id("diagnostics-content-scroll").debug_selector(|| "diagnostics-preview-content".into())
                .h(px(248.0)).overflow_y_scroll().track_scroll(&self.scroll)
                .p(px(t.spacing.small)).border_1().border_color(p.border)
                .font_family(MONO).text_size(px(t.typography.caption))
                .children(page.split('\n').map(|line| div().min_h(px(t.typography.caption * 1.35)).child(line.to_owned()))))
            .when(pages > 1, |body| body.child(div().flex().items_center().gap(px(8.0))
                .child(small("Previous", "diagnostics-page-previous").disabled(page_number == 0)
                    .on_click(cx.listener(move |preview, _, _, cx| preview.change_page(page_number.saturating_sub(1), cx))))
                .child(format!("Page {} of {pages}", page_number + 1))
                .child(small("Next", "diagnostics-page-next").disabled(page_number + 1 >= pages)
                    .on_click(cx.listener(move |preview, _, _, cx| preview.change_page(page_number + 1, cx))))))
            .children(self.error.clone().map(|error| div().text_color(p.text_muted).child(error)))
            .child(div().flex().justify_end().gap(px(8.0))
                .child(div().debug_selector(|| "diagnostics-cancel".into()).child(small("Cancel", "diagnostics-cancel").on_click(cx.listener(|preview, _, window, cx| {
                    let _ = preview.app.update(cx, |app, cx| {
                        app.close_diagnostics_preview(window, cx);
                    });
                }))))
                .child(div().debug_selector(|| "diagnostics-save-previewed".into()).child(
                    small("Choose Where to Save…", "diagnostics-save").disabled(self.saving)
                        .on_click(cx.listener(|preview, _, window, cx| preview.save(window, cx))))))
    }
}

impl Laika {
    fn close_diagnostics_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.diagnostics.dialog = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(crate) fn save_diagnostics(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.diagnostics.preparing || self.diagnostics.dialog.is_some() {
            return;
        }
        self.diagnostics.preparing = true;
        let (store, prefs) = (self.db.clone(), self.prefs.clone());
        let work = cx
            .background_executor()
            .spawn(async move { collect_bundle(store, prefs) });
        cx.spawn(async move |this, cx| {
            let bundle = work.await;
            let _ = this.update(cx, |app, cx| {
                app.diagnostics.preparing = false;
                let owner = cx.weak_entity();
                let body = cx.new(|cx| Preview::new(bundle, owner, cx));
                let focus = app.focus.clone();
                let dialog = cx.new(|_| {
                    Dialog::with_content("Diagnostics Preview", move || body.clone())
                        .return_focus_to(&focus)
                });
                let closed = cx.subscribe(&dialog, |app, _, event: &OpenChanged, cx| {
                    if !event.0 {
                        app.diagnostics.dialog = None;
                        cx.notify();
                    }
                });
                app.diagnostics.dialog = Some((dialog, closed));
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn diagnostics_dialog(&self) -> Option<Entity<Dialog>> {
        self.diagnostics
            .dialog
            .as_ref()
            .map(|(dialog, _)| dialog.clone())
    }
}
