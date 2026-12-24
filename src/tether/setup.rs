use std::path::PathBuf;

use gpui_pre::{
    AppContext, Context, Entity, PathPromptOptions, Render, WeakEntity, Window, div, prelude::*, px,
};
use mkit::{
    button::{Button, Variant},
    checkbox::Checkbox,
    dialog::{Dialog, OpenChanged},
    form_layout::{FormLayout, FormRow},
    select::{OptionItem, Select},
    text_field::TextField,
};

use crate::{
    app::Laika,
    settings::TETHER_SESSION,
    ui::{self, palette, theme},
};

use super::{Capture, Options};

impl Laika {
    pub(crate) fn open_tether(&mut self, cx: &mut Context<Self>) {
        if !self.can_tether() || self.tether.setup.is_some() {
            return;
        }
        if let Some(window) = self.tether_window() {
            let _ = window.update(cx, |_, window, _| window.activate_window());
            return;
        }
        let defaults = self
            .catalog
            .settings
            .override_value(&TETHER_SESSION)
            .flatten();
        let owner = cx.weak_entity();
        let panel =
            cx.new(|cx| Setup::new(owner, self.generation, defaults, self.preset_options(), cx));
        let focus = self.focus.clone();
        let dialog = cx.new(|_| {
            Dialog::with_content("Tethered Capture", move || panel.clone()).return_focus_to(&focus)
        });
        let close = cx.subscribe(&dialog, |app, _, event: &OpenChanged, cx| {
            if !event.0 {
                app.tether.setup = None;
                cx.notify();
            }
        });
        self.tether.setup = Some((dialog, close));
        cx.notify();
    }
}

struct Setup {
    app: WeakEntity<Laika>,
    generation: u64,
    folder: Option<PathBuf>,
    prefix: Entity<TextField>,
    develop: Entity<Select>,
    follow: Entity<Checkbox>,
    error: Option<String>,
}

impl Setup {
    fn new(
        app: WeakEntity<Laika>,
        generation: u64,
        defaults: Option<Options>,
        presets: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut options = vec![OptionItem::new("", "None")];
        options.extend(
            presets
                .into_iter()
                .map(|(id, label)| OptionItem::new(id, label)),
        );
        let saved_preset = defaults
            .as_ref()
            .and_then(|settings| settings.capture.develop.clone());
        let selected = saved_preset
            .filter(|id| options.iter().any(|option| option.id.as_str() == id))
            .unwrap_or_default();
        let prefix = defaults
            .as_ref()
            .and_then(|settings| settings.capture.prefix.clone())
            .unwrap_or_default();
        let follow = defaults.as_ref().is_none_or(|settings| settings.follow);
        Self {
            app,
            generation,
            folder: defaults.map(|settings| settings.capture.folder),
            prefix: cx.new(|cx| {
                let mut input = TextField::new(cx).with_placeholder("Keep camera filenames");
                input.set_value(prefix, cx);
                input
            }),
            develop: cx.new(|_| Select::new("Develop preset", options, Some(selected))),
            follow: cx.new(|_| Checkbox::new("Follow the newest frame", follow)),
            error: None,
        }
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        let choose = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose Session Folder".into()),
        });
        cx.spawn(async move |panel, cx| {
            if let Ok(Ok(Some(paths))) = choose.await
                && let Some(folder) = paths.into_iter().next()
            {
                let _ = panel.update(cx, |panel, cx| {
                    panel.folder = Some(folder);
                    panel.error = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self
            .folder
            .as_ref()
            .and_then(|path| path.canonicalize().ok());
        let Some(folder) = folder.filter(|path| std::fs::read_dir(path).is_ok()) else {
            self.error = Some("Choose an accessible session folder.".into());
            cx.notify();
            return;
        };
        let prefix = self.prefix.read(cx).text().trim();
        let capture = Capture {
            folder,
            prefix: (!prefix.is_empty()).then(|| prefix.to_owned()),
            develop: self
                .develop
                .read(cx)
                .value()
                .filter(|id| !id.is_empty())
                .map(str::to_owned),
        };
        if let Err(error) = capture.validate() {
            self.error = Some(error);
            cx.notify();
            return;
        }
        let options = Options {
            capture,
            follow: self.follow.read(cx).is_checked(),
        };
        let result = self.app.update(cx, |app, cx| {
            if app.generation != self.generation
                || !app.can_tether()
                || app.tether_window().is_some()
            {
                return Ok(());
            }
            app.start_tether(options, window, cx)
        });
        if let Err(error) = result.and_then(|result| result) {
            self.error = Some(format!("Couldn’t open the capture Loupe. {error}"));
            cx.notify();
        }
    }
}

impl Render for Setup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = palette(cx).text_muted;
        let folder = self.folder.as_ref().map_or_else(
            || "Choose the camera utility’s output folder".into(),
            |folder| folder.display().to_string(),
        );
        let choose = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .debug_selector(|| "tether-folder".into())
                    .child(
                        Button::new("Choose Session Folder…")
                            .id(ui::id("tether-folder"))
                            .variant(Variant::Outline)
                            .on_click(cx.listener(|setup, _, _, cx| setup.choose(cx))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_color(muted)
                    .child(folder),
            );
        div().w(px(490.).min(window.viewport_size().width - px(80.)))
            .flex().flex_col().gap(px(theme(cx).spacing.medium))
            .child(div().text_color(muted).child("Save captures from your camera utility into the session folder. Laika opens eligible photos in a separate Loupe."))
            .child(choose)
            .child(FormLayout::new().id(0).compact(true).label_width(117.)
                .row(FormRow::new("Filename prefix", self.prefix.clone()))
                .row(FormRow::new("Develop preset", self.develop.clone()))
                .row(FormRow::new("", self.follow.clone())))
            .child(div().text_color(muted).child("A prefix saves numbered copies in the Captures subfolder."))
            .children(self.error.clone())
            .child(div().flex().justify_end().child(
                div().debug_selector(|| "tether-start".into()).child(
                    Button::new("Start Session").id(ui::id("tether-start")).disabled(self.folder.is_none())
                        .on_click(cx.listener(|setup, _, window, cx| setup.start(window, cx))),
                ),
            ))
    }
}
