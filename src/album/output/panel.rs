//! The Album workspace's Output section.

use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use gpui_pre::{
    AnyElement, App, ClickEvent, Context, Entity, Focusable, IntoElement, KeyDownEvent,
    PathPromptOptions, Render, Subscription, Task, WeakEntity, Window, div, prelude::*, px,
};
use mkit::{
    button::{Button, Size, Variant},
    context_menu::MenuItem,
    scrubbable_number_field::{ScrubbableNumberField, ValueCommitted},
    select::{OptionItem, Select, ValueChanged},
    switch::{ChangeRequested, Switch},
    text_field::{InputChanged, TextField},
};

use super::{
    Edge, Formats, FullSize, MAX_EDGE, Names, Settings, builtin_presets, normalized_widths,
};
use crate::album::export::{Estimate, Request, estimate};
use crate::{
    app::{Laika, Module},
    export::{
        self, Presets, Progress, Watermark, amount_from, amount_id, corner_from, corner_id,
        scope_from, scope_id,
    },
    history::MenuTarget,
    imaging::{
        encode::MetadataScope,
        output::{ColorSpace, SharpenFor},
    },
    ui::{self, palette, theme},
    undo::Group,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Format,
    Edge,
    Colour,
    Sharpen,
    Metadata,
    Names,
    Watermark,
    Corner,
    FullSize,
    Fonts,
}

impl Choice {
    const ALL: [Self; 10] = [
        Self::Format,
        Self::Edge,
        Self::Colour,
        Self::Sharpen,
        Self::Metadata,
        Self::Names,
        Self::Watermark,
        Self::Corner,
        Self::FullSize,
        Self::Fonts,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Format => "Format",
            Self::Edge => "Long edge",
            Self::Colour => "Colour space",
            Self::Sharpen => "Output sharpening",
            Self::Metadata => "Metadata",
            Self::Names => "File names",
            Self::Watermark => "Watermark",
            Self::Corner => "Watermark position",
            Self::FullSize => "Full-size link",
            Self::Fonts => "Fonts",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Format => "album-output-format",
            Self::Edge => "album-output-edge",
            Self::Colour => "album-output-space",
            Self::Sharpen => "album-output-sharpen",
            Self::Metadata => "album-output-metadata",
            Self::Names => "album-output-names",
            Self::Watermark => "album-output-watermark",
            Self::Corner => "album-output-corner",
            Self::FullSize => "album-output-full-size",
            Self::Fonts => "album-output-fonts",
        }
    }

    fn options(self, copy_original: bool) -> Vec<OptionItem> {
        let pairs: &[(&str, &str)] = match self {
            Self::Format => &[
                ("jpeg", "JPEG"),
                ("webp", "WebP"),
                ("avif", "AVIF"),
                ("modern", "Modern + JPEG fallback"),
            ],
            Self::Edge => &[
                ("1024", "1024 px"),
                ("1600", "1600 px"),
                ("2048", "2048 px"),
                ("2560", "2560 px"),
                ("3840", "3840 px"),
                ("original", "Original size"),
                ("custom", "Custom"),
            ],
            Self::Colour => &[("srgb", "sRGB"), ("p3", "Display P3")],
            Self::Sharpen => &[
                ("off", "Off"),
                ("low", "Screen, low"),
                ("standard", "Screen, standard"),
                ("high", "Screen, high"),
            ],
            Self::Metadata => &[
                ("all", "All"),
                ("no-camera", "All except camera"),
                ("copyright", "Copyright only"),
                ("none", "None"),
            ],
            Self::Names => &[
                ("sequence", "Sequence"),
                ("title", "Title"),
                ("original", "Original name"),
                ("custom", "Custom"),
            ],
            Self::Watermark => &[("none", "None"), ("text", "Text"), ("image", "Image")],
            Self::Corner => &[
                ("top-left", "Top left"),
                ("top-right", "Top right"),
                ("bottom-left", "Bottom left"),
                ("bottom-right", "Bottom right"),
                ("centre", "Centre"),
            ],
            Self::FullSize => &[
                ("gallery", "Same as the gallery image"),
                ("large-jpeg", "Larger JPEG"),
                ("original", "Copy original file"),
            ],
            Self::Fonts => &[("embedded", "Embedded"), ("system", "System fonts")],
        };
        pairs
            .iter()
            .map(|(id, label)| {
                OptionItem::new(*id, *label)
                    .disabled(self == Self::FullSize && *id == "original" && !copy_original)
            })
            .collect()
    }

    fn value(self, settings: &Settings) -> String {
        let export = &settings.export;
        match self {
            Self::Format => settings.formats.id(),
            Self::Edge => return settings.edge.id(),
            Self::Colour => {
                if settings.formats.supports_p3() {
                    export.color_space.id()
                } else {
                    "srgb"
                }
            }
            Self::Sharpen => export
                .sharpen
                .map_or("off", |(_, amount)| amount_id(amount)),
            Self::Metadata => scope_id(export.metadata),
            Self::Names => settings.names.id(),
            Self::Watermark => match export.watermark {
                Watermark::None => "none",
                Watermark::Text(_) => "text",
                Watermark::Image(_) => "image",
            },
            Self::Corner => corner_id(export.watermark_corner),
            Self::FullSize => settings.full_size().id(),
            Self::Fonts => {
                if settings.embed_fonts {
                    "embedded"
                } else {
                    "system"
                }
            }
        }
        .into()
    }

    fn set(self, value: &str, settings: &mut Settings) {
        let copy_original = settings.can_copy_original();
        let export = &mut settings.export;
        match self {
            Self::Format => settings.formats = Formats::from_id(value),
            Self::Edge => {
                settings.edge = Edge::from_id(value, settings.edge.pixels().unwrap_or(2048))
            }
            Self::Colour => export.color_space = ColorSpace::from_id(value),
            Self::Sharpen => {
                export.sharpen = (value != "off").then(|| (SharpenFor::Screen, amount_from(value)))
            }
            Self::Metadata => export.metadata = scope_from(value),
            Self::Names => settings.names = Names::from_id(value),
            Self::Watermark => {
                export.watermark = match (value, &export.watermark) {
                    ("text", Watermark::Text(_)) | ("image", Watermark::Image(_)) => {
                        export.watermark.clone()
                    }
                    ("text", _) => Watermark::Text(String::new()),
                    ("image", _) => Watermark::Image(PathBuf::new()),
                    _ => Watermark::None,
                }
            }
            Self::Corner => export.watermark_corner = corner_from(value),
            Self::FullSize => {
                let choice = FullSize::from_id(value);
                if choice != FullSize::Original || copy_original {
                    settings.full_size = choice;
                }
            }
            Self::Fonts => settings.embed_fonts = value == "embedded",
        }
    }
}

#[derive(Clone, Copy)]
enum Number {
    Jpeg,
    WebP,
    Avif,
    CustomEdge,
    Cap,
    MarkSize,
    Opacity,
}

impl Number {
    const ALL: [Self; 7] = [
        Self::Jpeg,
        Self::WebP,
        Self::Avif,
        Self::CustomEdge,
        Self::Cap,
        Self::MarkSize,
        Self::Opacity,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG quality",
            Self::WebP => "WebP quality",
            Self::Avif => "AVIF quality",
            Self::CustomEdge => "Custom long edge",
            Self::Cap => "JPEG size limit",
            Self::MarkSize => "Watermark size",
            Self::Opacity => "Watermark opacity",
        }
    }

    fn bounds(self) -> (f64, f64, &'static str) {
        match self {
            Self::CustomEdge => (1.0, f64::from(MAX_EDGE), " px"),
            Self::Cap => (10.0, 1_000_000.0, " KB"),
            Self::MarkSize => (1.0, 100.0, "% of width"),
            Self::Opacity => (0.0, 100.0, "%"),
            _ => (1.0, 100.0, ""),
        }
    }

    fn value(self, settings: &Settings) -> f64 {
        let export = &settings.export;
        match self {
            Self::Jpeg => f64::from(export.quality),
            Self::WebP => f64::from(settings.webp_quality),
            Self::Avif => f64::from(settings.avif_quality),
            Self::CustomEdge => f64::from(settings.edge.pixels().unwrap_or(2048)),
            Self::Cap => f64::from(export.size_limit_kb.unwrap_or(500)),
            Self::MarkSize => f64::from(export.watermark_size),
            Self::Opacity => f64::from(export.watermark_opacity) * 100.0,
        }
    }

    fn set(self, value: f64, settings: &mut Settings) {
        let value = value.round();
        let export = &mut settings.export;
        match self {
            Self::Jpeg => export.quality = value as u8,
            Self::WebP => settings.webp_quality = value as u8,
            Self::Avif => settings.avif_quality = value as u8,
            Self::CustomEdge => settings.edge = Edge::Custom(value as u32),
            Self::Cap => export.size_limit_kb = Some(value as u32),
            Self::MarkSize => export.watermark_size = value as f32,
            Self::Opacity => export.watermark_opacity = value as f32 / 100.0,
        }
    }
}

#[derive(Clone, Copy)]
enum Toggle {
    SizeCap,
    Location,
    Personal,
}

impl Toggle {
    const ALL: [Self; 3] = [Self::SizeCap, Self::Location, Self::Personal];

    fn label(self) -> &'static str {
        match self {
            Self::SizeCap => "Limit JPEG file size",
            Self::Location => "Remove location",
            Self::Personal => "Remove personal info",
        }
    }

    fn value(self, settings: &Settings) -> bool {
        match self {
            Self::SizeCap => settings.export.size_limit_kb.is_some(),
            Self::Location => settings.export.strip_location,
            Self::Personal => settings.export.strip_personal,
        }
    }

    fn set(self, value: bool, settings: &mut Settings) {
        match self {
            Self::SizeCap => settings.export.size_limit_kb = value.then_some(500),
            Self::Location => settings.export.strip_location = value,
            Self::Personal => settings.export.strip_personal = value,
        }
    }
}

pub(crate) struct Panel {
    app: WeakEntity<Laika>,
    scope: (u64, String),
    settings: Settings,
    choices: [Entity<Select>; Choice::ALL.len()],
    original_choice: Entity<Select>,
    numbers: [Entity<ScrubbableNumberField>; Number::ALL.len()],
    toggles: [Entity<Switch>; Toggle::ALL.len()],
    widths: Entity<TextField>,
    name_template: Entity<TextField>,
    name_text: Entity<TextField>,
    mark_text: Entity<TextField>,
    preset_name: Entity<TextField>,
    _subscriptions: Vec<Subscription>,
    estimate_revision: Option<u64>,
    estimate: Option<Estimate>,
    estimate_job: Option<EstimateJob>,
}

struct EstimateJob {
    progress: Arc<Progress>,
    _task: Task<()>,
}

impl Drop for EstimateJob {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

impl Panel {
    fn new(
        app: WeakEntity<Laika>,
        scope: (u64, String),
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions = Vec::new();
        let mut choice_control = |choice: Choice, can_copy: bool, cx: &mut Context<Self>| {
            let entity = cx.new(|_| {
                Select::controlled(
                    choice.label(),
                    choice.options(can_copy),
                    Some(choice.value(&settings)),
                )
            });
            subscriptions.push(
                cx.subscribe(&entity, move |this, _, event: &ValueChanged, cx| {
                    if let Some(value) = event.0.as_deref() {
                        this.edit(cx, None, |settings| choice.set(value, settings));
                    }
                }),
            );
            entity
        };
        let choices = Choice::ALL.map(|choice| choice_control(choice, false, cx));
        let original_choice = choice_control(Choice::FullSize, true, cx);
        let numbers = Number::ALL.map(|number| {
            let (min, max, unit) = number.bounds();
            let entity = cx.new(|_| {
                ScrubbableNumberField::new(number.value(&settings))
                    .label(number.label())
                    .bounds(Some(min), Some(max))
                    .unit(unit)
            });
            subscriptions.push(cx.subscribe(
                &entity,
                move |this, _, event: &ValueCommitted, cx| {
                    this.edit(cx, None, |settings| number.set(event.value, settings));
                },
            ));
            entity
        });
        let toggles = Toggle::ALL.map(|toggle| {
            let entity = cx.new(|_| Switch::controlled(toggle.label(), toggle.value(&settings)));
            subscriptions.push(cx.subscribe(
                &entity,
                move |this, _, event: &ChangeRequested, cx| {
                    this.edit(cx, None, |settings| toggle.set(event.0, settings));
                },
            ));
            entity
        });
        let widths = field("Responsive widths", widths_text(&settings), cx);
        let widths_focus = widths.read(cx).focus_handle(cx);
        subscriptions.push(cx.on_blur(&widths_focus, window, |panel, _, cx| {
            panel.commit_widths(cx)
        }));
        let name_template = field("Name template", settings.export.template.clone(), cx);
        let name_text = field("Custom name text", settings.export.custom_text.clone(), cx);
        let mark_text = field("Watermark text", watermark_text(&settings).into(), cx);
        let preset_name = field("Preset name", String::new(), cx);
        for (field, key) in [
            (&name_template, "template"),
            (&name_text, "name-text"),
            (&mark_text, "watermark-text"),
        ] {
            subscriptions.push(
                cx.subscribe(field, move |this, _, event: &InputChanged, cx| {
                    this.edit(cx, Some(key), |settings| match key {
                        "template" => settings.export.template = event.0.clone(),
                        "name-text" => settings.export.custom_text = event.0.clone(),
                        _ => settings.export.watermark = Watermark::Text(event.0.clone()),
                    });
                }),
            );
            let focus = field.read(cx).focus_handle(cx);
            subscriptions.push(cx.on_blur(&focus, window, |this, _, cx| {
                this.app
                    .update(cx, |app, _| app.undo_log.end_text_edit())
                    .ok();
            }));
        }
        Self {
            app,
            scope,
            settings,
            choices,
            original_choice,
            numbers,
            toggles,
            widths,
            name_template,
            name_text,
            mark_text,
            preset_name,
            _subscriptions: subscriptions,
            estimate_revision: None,
            estimate: None,
            estimate_job: None,
        }
    }

    fn refresh_estimate(&mut self, revision: u64, count: usize, cx: &mut Context<Self>) {
        if self.estimate_revision == Some(revision) {
            return;
        }
        self.estimate_revision = Some(revision);
        self.estimate = None;
        self.estimate_job = None;
        cx.notify();
        if count == 0 {
            return;
        }
        let progress = Arc::new(Progress::default());
        let worker = progress.clone();
        let app = self.app.clone();
        let scope = self.scope.clone();
        let task = cx.spawn(async move |panel, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let request = app
                .read_with(cx, |app, _| {
                    if app.module != Module::Album
                        || app.generation != scope.0
                        || app.catalog.revision() != revision
                        || app
                            .active_album()
                            .is_none_or(|album| album.collection != scope.1)
                    {
                        return None;
                    }
                    Request::from_app(app)
                })
                .ok()
                .flatten();
            let result = if let Some(request) = request {
                cx.background_executor()
                    .spawn(async move { estimate(&request, &worker) })
                    .await
            } else {
                None
            };
            panel
                .update(cx, |panel, cx| {
                    if panel.estimate_revision == Some(revision) {
                        panel.estimate = result;
                        panel.estimate_job = None;
                        cx.notify();
                    }
                })
                .ok();
        });
        self.estimate_job = Some(EstimateJob {
            progress,
            _task: task,
        });
    }

    fn estimate_label(&self) -> String {
        if let Some(estimate) = &self.estimate {
            let size = crate::activity::file_size;
            format!(
                "Estimated size {} · {} per photo",
                size(estimate.total),
                size(estimate.total / estimate.photos as u64)
            )
        } else if self.estimate_job.is_some() {
            "Estimating size…".into()
        } else {
            "Size estimate unavailable".into()
        }
    }

    fn edit(
        &mut self,
        cx: &mut Context<Self>,
        group: Option<&'static str>,
        change: impl FnOnce(&mut Settings),
    ) {
        let mut settings = self.settings.clone();
        change(&mut settings);
        if settings == self.settings {
            return;
        }
        let applied = self
            .app
            .update(cx, |app, cx| {
                if app.generation != self.scope.0
                    || app
                        .active_album()
                        .is_none_or(|album| album.collection != self.scope.1)
                {
                    return false;
                }
                app.set_album_output(settings.clone(), group, cx)
            })
            .unwrap_or(false);
        if applied {
            self.sync(settings, cx);
        }
    }

    fn sync(&mut self, settings: Settings, cx: &mut Context<Self>) {
        if self.settings == settings {
            return;
        }
        for (choice, entity) in Choice::ALL.into_iter().zip(&self.choices) {
            sync_choice(entity, choice.value(&settings), cx);
        }
        sync_choice(&self.original_choice, Choice::FullSize.value(&settings), cx);
        for (number, entity) in Number::ALL.into_iter().zip(&self.numbers) {
            let value = number.value(&settings);
            entity.update(cx, |number, cx| {
                if number.value() != value {
                    number.set_value(value, cx);
                }
            });
        }
        for (toggle, entity) in Toggle::ALL.into_iter().zip(&self.toggles) {
            let checked = toggle.value(&settings);
            entity.update(cx, |switch, cx| {
                if switch.is_checked() != checked {
                    switch.set_checked(checked);
                    cx.notify();
                }
            });
        }
        if self.settings.widths != settings.widths {
            self.widths.update(cx, |field, cx| {
                field.set_value(widths_text(&settings), cx);
                field.set_validation_message(None);
            });
        }
        self.name_template.update(cx, |field, cx| {
            field.set_value(settings.export.template.clone(), cx)
        });
        self.name_text.update(cx, |field, cx| {
            field.set_value(settings.export.custom_text.clone(), cx)
        });
        self.mark_text.update(cx, |field, cx| {
            field.set_value(watermark_text(&settings), cx)
        });
        self.settings = settings;
        cx.notify();
    }

    fn commit_widths(&mut self, cx: &mut Context<Self>) {
        let text = self.widths.read(cx).text();
        let widths: Result<Vec<_>, _> = text
            .split(|ch: char| ch == ',' || ch.is_whitespace())
            .filter(|word| !word.is_empty())
            .map(str::parse::<u32>)
            .collect();
        let Ok(widths) = widths else {
            self.widths.update(cx, |field, cx| {
                field.set_validation_message(Some(
                    "Use whole pixel widths separated by commas".into(),
                ));
                cx.notify();
            });
            return;
        };
        if widths.iter().any(|width| !(1..=MAX_EDGE).contains(width)) {
            self.widths.update(cx, |field, cx| {
                field.set_validation_message(Some(format!("Use widths from 1 to {MAX_EDGE} px")));
                cx.notify();
            });
            return;
        }
        self.widths.update(cx, |field, cx| {
            field.set_validation_message(None);
            cx.notify();
        });
        self.edit(cx, None, |settings| {
            settings.widths = normalized_widths(widths)
        });
    }

    fn choose_watermark(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose Watermark Image".into()),
        });
        cx.spawn(async move |panel, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                panel
                    .update(cx, |panel, cx| {
                        panel.edit(cx, None, |settings| {
                            settings.export.watermark = Watermark::Image(path);
                        })
                    })
                    .ok();
            }
        })
        .detach();
    }

    fn save_preset(&mut self, cx: &mut Context<Self>) {
        let name = self.preset_name.read(cx).text().to_owned();
        let result = Presets::put_album(&export::presets_path(), &name, &self.settings);
        match result {
            Ok(saved) => {
                self.preset_name
                    .update(cx, |field, cx| field.set_value(saved.clone(), cx));
                self.app
                    .update(cx, |app, cx| {
                        app.show_notice(format!("Saved album preset {saved}"), cx)
                    })
                    .ok();
            }
            Err(error) => {
                self.app
                    .update(cx, |app, cx| app.show_notice(error, cx))
                    .ok();
            }
        }
    }

    fn choice(&self, choice: Choice, cx: &App) -> AnyElement {
        let entity = if choice == Choice::FullSize && self.settings.can_copy_original() {
            self.original_choice.clone()
        } else {
            self.choices[choice as usize].clone()
        };
        row(choice.label(), entity, cx)
            .debug_selector(move || choice.key().into())
            .into_any_element()
    }

    fn number(&self, number: Number, cx: &App) -> AnyElement {
        row(number.label(), self.numbers[number as usize].clone(), cx).into_any_element()
    }

    fn toggle(&self, toggle: Toggle) -> Entity<Switch> {
        self.toggles[toggle as usize].clone()
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let t = theme(cx);
        let note = |text: &'static str| {
            div()
                .text_size(px(t.typography.caption))
                .text_color(p.text_muted)
                .child(text)
        };
        let settings = &self.settings;
        let app = self.app.clone();
        let presets = Button::new("Encoding Presets…")
            .id(ui::id("album-encoding-presets"))
            .variant(Variant::Outline)
            .size(Size::Small)
            .on_click(move |event: &ClickEvent, window, cx| {
                app.update(cx, |app, cx| {
                    app.open_menu(MenuTarget::AlbumEncoding, event.position(), window, cx)
                })
                .ok();
            });
        let mut panel = div()
            .id("album-output-settings")
            .debug_selector(|| "album-output-settings".into())
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .child(
                div()
                    .debug_selector(|| "album-encoding-presets".into())
                    .child(presets),
            )
            .child(
                div()
                    .debug_selector(|| "album-output-estimate".into())
                    .text_size(px(t.typography.caption))
                    .text_color(p.text_muted)
                    .child(self.estimate_label()),
            )
            .child(self.preset_name.clone())
            .child(
                Button::new("Save Preset")
                    .id(ui::id("album-save-output-preset"))
                    .size(Size::Small)
                    .variant(Variant::Ghost)
                    .on_click(cx.listener(|panel, _, _, cx| panel.save_preset(cx))),
            )
            .child(self.choice(Choice::Format, cx));
        for (format, number) in [
            (crate::imaging::encode::Format::Jpeg, Number::Jpeg),
            (crate::imaging::encode::Format::WebP, Number::WebP),
            (crate::imaging::encode::Format::Avif, Number::Avif),
        ] {
            if settings.formats.files().contains(&format) {
                panel = panel.child(self.number(number, cx));
            }
        }
        panel = panel.child(self.choice(Choice::Edge, cx));
        if matches!(settings.edge, Edge::Custom(_)) {
            panel = panel.child(self.number(Number::CustomEdge, cx));
        }
        panel = panel
            .child(
                div()
                    .id("album-responsive-widths")
                    .child(self.widths.clone())
                    .on_key_down(cx.listener(|panel, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "enter" {
                            panel.commit_widths(cx);
                            cx.stop_propagation();
                        }
                    })),
            )
            .child(note("Additional widths in pixels, separated by commas."));
        if settings
            .formats
            .files()
            .contains(&crate::imaging::encode::Format::Jpeg)
            || settings.full_size() == FullSize::LargerJpeg
        {
            panel = panel.child(self.toggle(Toggle::SizeCap));
            if settings.export.size_limit_kb.is_some() {
                panel = panel.child(self.number(Number::Cap, cx));
                if settings.formats != Formats::Jpeg {
                    panel = panel.child(note("The cap applies to JPEG files."));
                }
            }
        } else {
            panel = panel.child(row(
                "File size limit",
                note("Available for JPEG files."),
                cx,
            ));
        }
        panel = if settings.formats.supports_p3() {
            panel.child(self.choice(Choice::Colour, cx))
        } else {
            panel.child(row("Colour space", note("sRGB. AVIF is always sRGB."), cx))
        };
        panel = panel
            .child(self.choice(Choice::Sharpen, cx))
            .child(self.choice(Choice::Metadata, cx));
        if matches!(
            settings.export.metadata,
            MetadataScope::All | MetadataScope::AllExceptCamera
        ) {
            panel = panel
                .child(self.toggle(Toggle::Location))
                .child(self.toggle(Toggle::Personal));
            if settings
                .formats
                .files()
                .contains(&crate::imaging::encode::Format::Avif)
            {
                panel = panel.child(note(
                    "AVIF keeps filtered EXIF. JPEG and WebP also carry descriptive metadata.",
                ));
            }
        } else {
            panel = panel.child(note("Location and personal fields are excluded."));
        }
        panel = panel.child(self.choice(Choice::Names, cx));
        if settings.names == Names::Custom {
            panel = panel
                .child(self.name_template.clone())
                .child(self.name_text.clone())
                .child(note("Tokens {name}, {seq}, {date}, {title}, {text}."));
        }
        panel = panel.child(self.choice(Choice::Watermark, cx));
        match &settings.export.watermark {
            Watermark::Text(_) => {
                panel = panel.child(self.mark_text.clone());
            }
            Watermark::Image(path) => {
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("No image chosen");
                panel = panel
                    .child(
                        div()
                            .text_size(px(t.typography.caption))
                            .truncate()
                            .child(name.to_owned()),
                    )
                    .child(
                        Button::new("Choose Watermark Image…")
                            .id(ui::id("album-watermark-image"))
                            .size(Size::Small)
                            .variant(Variant::Ghost)
                            .on_click(cx.listener(|panel, _, _, cx| panel.choose_watermark(cx))),
                    );
            }
            Watermark::None => {}
        }
        if settings.export.watermark != Watermark::None {
            panel = panel
                .child(self.number(Number::MarkSize, cx))
                .child(self.number(Number::Opacity, cx))
                .child(self.choice(Choice::Corner, cx));
        }
        panel = panel.child(self.choice(Choice::FullSize, cx));
        if !settings.can_copy_original() {
            panel = panel.child(note(
                "Copying originals requires All metadata and both removal switches off.",
            ));
        }
        if settings.full_size() == FullSize::LargerJpeg {
            panel = panel.child(note("Up to 3840 px, or the gallery size if larger."));
        } else if settings.full_size() == FullSize::Original {
            panel = panel.child(note("Original copies keep their metadata and watermark."));
        }
        panel.child(self.choice(Choice::Fonts, cx))
    }
}

fn row(label: &'static str, child: impl IntoElement, cx: &App) -> gpui_pre::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(theme(cx).spacing.xsmall))
        .child(
            div()
                .text_size(px(theme(cx).typography.caption))
                .child(label),
        )
        .child(child)
}

fn field(label: &str, value: String, cx: &mut Context<Panel>) -> Entity<TextField> {
    cx.new(|cx| {
        let mut field = TextField::new(cx).with_label(label);
        field.set_value(value, cx);
        field
    })
}

fn watermark_text(settings: &Settings) -> &str {
    match &settings.export.watermark {
        Watermark::Text(text) => text,
        _ => "",
    }
}

fn widths_text(settings: &Settings) -> String {
    settings
        .widths
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn sync_choice(entity: &Entity<Select>, value: String, cx: &mut Context<Panel>) {
    entity.update(cx, |select, cx| {
        if select.value() != Some(value.as_str()) {
            select.set_value(Some(value), cx);
        }
    });
}

impl Laika {
    #[cfg(test)]
    pub(crate) fn album_estimated_bytes(&self, cx: &App) -> Option<u64> {
        self.album_workspace
            .output_panel
            .as_ref()?
            .read(cx)
            .estimate
            .as_ref()
            .map(|estimate| estimate.total)
    }

    pub(in crate::album) fn render_album_output(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let album = self.active_album()?;
        let scope = (self.generation, album.collection.clone());
        let settings = album.output.clone();
        let revision = self.catalog.revision();
        let count = album.placed_count();
        if let Some(panel) = &self.album_workspace.output_panel
            && panel.read(cx).scope == scope
        {
            panel.update(cx, |panel, cx| {
                panel.sync(settings, cx);
                panel.refresh_estimate(revision, count, cx);
            });
            return Some(panel.clone().into_any_element());
        }
        let app = cx.weak_entity();
        let panel = cx.new(|cx| {
            let mut panel = Panel::new(app, scope, settings, window, cx);
            panel.refresh_estimate(revision, count, cx);
            panel
        });
        self.album_workspace.output_panel = Some(panel.clone());
        Some(panel.into_any_element())
    }

    fn set_album_output(
        &mut self,
        settings: Settings,
        field: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> bool {
        let grouping = field.and_then(|field| {
            self.active_album()
                .map(|album| Group::AlbumOutput(album.collection.clone(), field))
        });
        self.edit_album_grouped("change album output", grouping, cx, |catalog, id| {
            let Some(album) = catalog.albums.get_mut(id) else {
                return false;
            };
            if album.output == settings {
                return false;
            }
            album.output = settings;
            album.changed = true;
            true
        })
    }

    pub(crate) fn album_encoding_menu(&self) -> Vec<MenuItem> {
        let mut menu: Vec<_> = builtin_presets()
            .into_iter()
            .enumerate()
            .map(|(index, preset)| MenuItem::new(format!("builtin:{index}"), preset.name))
            .collect();
        let presets = Presets::album_presets(&export::presets_path());
        if !presets.is_empty() {
            menu.push(
                MenuItem::new("saved", "Saved presets").submenu(
                    presets
                        .iter()
                        .map(|preset| {
                            MenuItem::new(format!("apply:{}", preset.name), preset.name.clone())
                        })
                        .collect(),
                ),
            );
            menu.push(
                MenuItem::new("remove", "Remove saved preset").submenu(
                    presets
                        .iter()
                        .map(|preset| {
                            MenuItem::new(format!("remove:{}", preset.name), preset.name.clone())
                        })
                        .collect(),
                ),
            );
        }
        menu
    }

    pub(crate) fn album_encoding_menu_chosen(&mut self, choice: &str, cx: &mut Context<Self>) {
        if self.module != Module::Album || self.active_album().is_none() {
            return;
        }
        if let Some(index) = choice
            .strip_prefix("builtin:")
            .and_then(|id| id.parse::<usize>().ok())
        {
            if let Some(preset) = builtin_presets().into_iter().nth(index) {
                self.set_album_output(preset.settings, None, cx);
            }
        } else if let Some(name) = choice.strip_prefix("apply:") {
            if let Some(preset) = Presets::album_presets(&export::presets_path())
                .into_iter()
                .find(|preset| preset.name == name)
            {
                self.set_album_output(preset.settings, None, cx);
            }
        } else if let Some(name) = choice.strip_prefix("remove:") {
            if let Err(error) = Presets::remove_album(&export::presets_path(), name) {
                self.show_notice(error, cx);
            } else {
                self.show_notice(format!("Removed album preset {name}"), cx);
            }
        }
    }
}
