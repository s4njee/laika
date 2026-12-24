//! Develop's annotation tool. Layers use crop-relative coordinates and travel with Develop settings.

use gpui_pre::{
    AppContext, Context, Entity, PathPromptOptions, Render, Subscription, WeakEntity, Window, div,
    prelude::*, px,
};
use mkit::button::{Button, Size, Variant};
use mkit::checkbox::{self, Checkbox};
use mkit::form_layout::{FormLayout, FormRow};
use mkit::layer_panel::{self, LayerNode, LayerPanel};
use mkit::scrubbable_number_field::{ScrubbableNumberField, ValueCommitted};
use mkit::select::{self, OptionItem, Select};
use mkit::text_area::{self, TextArea};
use mkit::text_field::TextField;
use mkit::viewport::{PointerInput, PointerPhase};

use crate::app::{Laika, Module};
use crate::catalog::PhotoId;
use crate::imaging::{
    annotation::{AnnotationSet, Ink, Kind, Layer, PlacedImage},
    lettering::{self, Alignment, FontSource},
};
use crate::settings::{ANNOTATION_COLOUR, ANNOTATION_FONT, ANNOTATION_FONTS, ANNOTATION_SIZE};
use crate::ui::{self, palette, theme};

#[derive(Clone, Copy)]
enum Number {
    Left,
    Top,
    Width,
    Height,
    Size,
    Angle,
}

impl Number {
    const ALL: [Self; 6] = [
        Self::Left,
        Self::Top,
        Self::Width,
        Self::Height,
        Self::Size,
        Self::Angle,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Left => "X",
            Self::Top => "Y",
            Self::Width => "Width",
            Self::Height => "Height",
            Self::Size => "Size",
            Self::Angle => "Angle",
        }
    }

    fn limits(self) -> (f64, f64) {
        match self {
            Self::Left | Self::Top => (0.0, 100.0),
            Self::Width | Self::Height => (0.1, 100.0),
            Self::Size => (0.1, 40.0),
            Self::Angle => (-180.0, 180.0),
        }
    }

    fn read(self, layer: &Layer) -> f64 {
        match self {
            Self::Left => f64::from(layer.frame[0]) / 10.0,
            Self::Top => f64::from(layer.frame[1]) / 10.0,
            Self::Width => f64::from(layer.frame[2]) / 10.0,
            Self::Height => f64::from(layer.frame[3]) / 10.0,
            Self::Size => f64::from(layer.size) / 10.0,
            Self::Angle => f64::from(layer.angle),
        }
    }

    fn write(self, layer: &mut Layer, value: f64) {
        let scaled = (value * 10.0).round() as u16;
        match self {
            Self::Left => layer.frame[0] = scaled,
            Self::Top => layer.frame[1] = scaled,
            Self::Width => layer.frame[2] = scaled,
            Self::Height => layer.frame[3] = scaled,
            Self::Size => layer.size = scaled,
            Self::Angle => layer.angle = value.round() as i16,
        }
    }
}

pub(crate) struct Panel {
    app: WeakEntity<Laika>,
    photo: Option<PhotoId>,
    active: Option<usize>,
    rows: (AnnotationSet, Option<usize>),
    font_key: Option<(FontSource, String)>,
    list: Entity<LayerPanel>,
    text: Entity<TextArea>,
    colour: Entity<TextField>,
    font: Entity<Select>,
    font_subscription: Option<Subscription>,
    alignment: Entity<Select>,
    shadow: Entity<Checkbox>,
    numbers: Vec<Entity<ScrubbableNumberField>>,
    _subscriptions: Vec<Subscription>,
}

fn font_picker(source: FontSource, current: &str, cx: &mut Context<Panel>) -> Entity<Select> {
    let mut options: Vec<_> = lettering::fonts(source)
        .into_iter()
        .map(|name| OptionItem::new(name, name))
        .collect();
    if !options.iter().any(|choice| choice.id == current) {
        options.push(OptionItem::new(current, current).disabled(true));
    }
    cx.new(|_| Select::controlled("Font", options, Some(current.to_owned())))
}

impl Panel {
    fn new(app: &Entity<Laika>, cx: &mut Context<Self>) -> Self {
        let list = cx
            .new(|_| LayerPanel::controlled("Annotation layers", Vec::new(), None).lockable(false));
        let text = cx.new(|cx| TextArea::new(cx).with_placeholder("Annotation text"));
        let colour = cx.new(|cx| TextField::new(cx).with_placeholder("#FFFFFF"));
        let font = font_picker(FontSource::Bundled, lettering::DEFAULT_FONT, cx);
        let alignment = cx.new(|_| {
            Select::controlled(
                "Alignment",
                Alignment::OPTIONS
                    .iter()
                    .map(|(id, name)| OptionItem::new(*id, *name))
                    .collect(),
                None,
            )
        });
        let shadow = cx.new(|_| Checkbox::controlled("Shadow", false));
        let numbers: Vec<_> = Number::ALL
            .into_iter()
            .map(|number| {
                let (min, max) = number.limits();
                cx.new(|_| {
                    ScrubbableNumberField::new(min)
                        .label(number.label())
                        .bounds(Some(min), Some(max))
                        .step(if matches!(number, Number::Angle) {
                            1.0
                        } else {
                            0.1
                        })
                        .unit(if matches!(number, Number::Angle) {
                            "°"
                        } else {
                            "%"
                        })
                })
            })
            .collect();
        let mut subscriptions = vec![
            cx.observe(app, |_, _, cx| cx.notify()),
            cx.subscribe(&list, |panel, _, event: &layer_panel::ActiveChanged, cx| {
                panel.active = event.0.as_deref().and_then(|id| id.parse().ok());
                cx.notify();
            }),
            cx.subscribe(
                &list,
                |panel, _, event: &layer_panel::VisibilityChanged, cx| {
                    if let Ok(index) = event.id.parse::<usize>() {
                        panel.edit("visibility", cx, |layers| {
                            if let Some(layer) = layers.get_mut(index) {
                                layer.visible = event.visible;
                            }
                        });
                    }
                },
            ),
            cx.subscribe(
                &list,
                |panel, _, event: &layer_panel::ReorderRequested, cx| {
                    if let Ok(index) = event.id.parse::<usize>() {
                        let to = event.index;
                        panel.edit("order", cx, |layers| {
                            if index < layers.len() {
                                let layer = layers.remove(index);
                                layers.insert(to.min(layers.len()), layer);
                            }
                        });
                        panel.active = Some(to.min(panel.layer_count(cx).saturating_sub(1)));
                    }
                },
            ),
            cx.subscribe(&text, |panel, _, event: &text_area::InputChanged, cx| {
                let text = event.0.chars().take(2048).collect();
                panel.change_active("text", cx, |layer| layer.text = text);
            }),
            cx.subscribe(&alignment, |panel, _, event: &select::ValueChanged, cx| {
                if let Some(alignment) = event.0.as_deref() {
                    panel.change_active("align", cx, |layer| {
                        layer.alignment = Alignment::from_id(alignment)
                    });
                }
            }),
            cx.subscribe(
                &shadow,
                |panel, _, event: &checkbox::ChangeRequested, cx| {
                    panel.change_active("shadow", cx, |layer| layer.shadow = event.0);
                },
            ),
        ];
        for (control, number) in numbers.iter().zip(Number::ALL) {
            subscriptions.push(cx.subscribe(
                control,
                move |panel, _, event: &ValueCommitted, cx| {
                    panel.change_active(number.label(), cx, |layer| {
                        number.write(layer, event.value)
                    });
                },
            ));
        }
        Self {
            app: app.downgrade(),
            photo: None,
            active: None,
            rows: Default::default(),
            font_key: None,
            list,
            text,
            colour,
            font,
            font_subscription: None,
            alignment,
            shadow,
            numbers,
            _subscriptions: subscriptions,
        }
    }

    fn layer_count(&self, cx: &Context<Self>) -> usize {
        self.app.upgrade().map_or(0, |app| {
            app.read(cx).photo().settings.annotations.get().len()
        })
    }

    fn edit(&self, key: &str, cx: &mut Context<Self>, change: impl FnOnce(&mut Vec<Layer>)) {
        self.app
            .update(cx, |app, cx| app.edit_annotations(key, cx, change))
            .ok();
    }

    fn change_active(&self, field: &str, cx: &mut Context<Self>, change: impl FnOnce(&mut Layer)) {
        if let Some(index) = self.active {
            self.edit(&format!("{index}-{field}"), cx, |layers| {
                if let Some(layer) = layers.get_mut(index) {
                    change(layer);
                }
            });
        }
    }

    fn add(
        &mut self,
        kind: Kind,
        image: Option<std::sync::Arc<PlacedImage>>,
        cx: &mut Context<Self>,
    ) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let app = app.read(cx);
        let source = app.catalog_setting(&ANNOTATION_FONTS);
        let preferred = app.catalog_setting(&ANNOTATION_FONT);
        let fonts = lettering::fonts(source);
        let font = if fonts.contains(&preferred.as_str()) {
            &preferred
        } else {
            fonts.first().copied().unwrap_or(lettering::DEFAULT_FONT)
        };
        let mut layer = Layer::new(
            kind,
            font,
            u16::from(app.catalog_setting(&ANNOTATION_SIZE)) * 10,
            app.catalog_setting(&ANNOTATION_COLOUR).0,
        );
        layer.image = image;
        let index = app.photo().settings.annotations.get().len();
        if index >= 128 {
            return;
        }
        layer.frame[1] = (layer.frame[1] + (index as u16 % 6) * 45).min(740);
        self.edit(&format!("add-{index}"), cx, |layers| layers.push(layer));
        self.active = Some(index);
        cx.notify();
    }

    fn place_image(&mut self, cx: &mut Context<Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let generation = app.read(cx).generation;
        let photo = app.read(cx).selected;
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Place Image".into()),
        });
        cx.spawn(async move |panel, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let image = cx
                .background_executor()
                .spawn(async move { PlacedImage::load(&path) })
                .await;
            panel
                .update(cx, |panel, cx| {
                    let valid = panel.app.upgrade().is_some_and(|app| {
                        let app = app.read(cx);
                        app.generation == generation
                            && app.selected == photo
                            && app.annotate_panel.is_some()
                    });
                    if !valid {
                        return;
                    }
                    match image {
                        Ok(image) => panel.add(Kind::Image, Some(image), cx),
                        Err(error) => {
                            panel
                                .app
                                .update(cx, |app, cx| {
                                    app.show_notice(
                                        format!("Couldn’t place the image. {error}"),
                                        cx,
                                    );
                                })
                                .ok();
                        }
                    }
                })
                .ok();
        })
        .detach();
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(app) = self.app.upgrade() else {
            return div();
        };
        let app = app.read(cx);
        if !app.has_photos() {
            return div();
        }
        let photo = app.selected;
        let settings = app.photo().settings.annotations;
        let font_source = app.catalog_setting(&ANNOTATION_FONTS);
        let layers = settings.get();
        if self.photo != Some(photo) {
            self.photo = Some(photo);
            self.active = None;
        }
        self.active = self
            .active
            .filter(|&i| i < layers.len())
            .or_else(|| layers.len().checked_sub(1));
        let selected = self.active.and_then(|i| layers.get(i));
        if self.rows != (settings, self.active) {
            self.rows = (settings, self.active);
            self.list.update(cx, |list, cx| {
                list.set_layers(
                    layers
                        .iter()
                        .enumerate()
                        .map(|(i, layer)| {
                            LayerNode::layer(i.to_string(), layer.label())
                                .with_visibility(layer.visible)
                                .with_detail(layer.kind.label())
                        })
                        .collect(),
                    cx,
                );
                list.set_active(self.active.map(|i| i.to_string()), cx);
            });
            if let Some(layer) = selected {
                if self.text.read(cx).text() != layer.text {
                    self.text
                        .update(cx, |field, cx| field.set_value(layer.text.clone(), cx));
                }
                self.colour
                    .update(cx, |field, cx| field.set_value(Ink(layer.colour).hex(), cx));
                self.alignment.update(cx, |select, cx| {
                    select.set_value(Some(layer.alignment.id().into()), cx)
                });
                self.shadow
                    .update(cx, |control, cx| control.set_checked(layer.shadow, cx));
                for (field, number) in self.numbers.iter().zip(Number::ALL) {
                    field.update(cx, |field, cx| field.set_value(number.read(layer), cx));
                }
            }
        }
        if let Some(layer) = selected.filter(|layer| layer.kind == Kind::Text) {
            let key = (font_source, layer.font.clone());
            if self.font_key.as_ref() != Some(&key) {
                self.font_key = Some(key);
                self.font = font_picker(font_source, &layer.font, cx);
                self.font_subscription = Some(cx.subscribe(
                    &self.font,
                    |panel, _, event: &select::ValueChanged, cx| {
                        if let Some(font) = &event.0 {
                            panel.change_active("font", cx, |layer| layer.font = font.clone());
                        }
                    },
                ));
            }
        }
        let t = theme(cx);
        let p = palette(cx);
        let button = |label: &str, key: String| {
            Button::new(label.to_owned())
                .id(ui::id(&key))
                .size(Size::Small)
                .variant(Variant::Outline)
        };
        let mut body = div()
            .debug_selector(|| "annotate-panel".into())
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .p(px(t.spacing.medium))
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ui::section_title("Annotate", cx))
                    .child(button("Done", "annotate-done".into()).on_click(cx.listener(
                        |panel, _, _, cx| {
                            panel.app.update(cx, |app, cx| app.close_annotate(cx)).ok();
                        },
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(t.spacing.xsmall))
                    .children(Kind::DRAWABLE.into_iter().map(|kind| {
                        div()
                            .debug_selector(move || format!("annotate-add-{}", kind.id()))
                            .child(
                                button(kind.label(), format!("annotate-add-{}", kind.id()))
                                    .on_click(cx.listener(move |panel, _, _, cx| {
                                        panel.add(kind, None, cx)
                                    })),
                            )
                    }))
                    .child(
                        div().debug_selector(|| "annotate-add-image".into()).child(
                            button("Place Image…", "annotate-add-image".into())
                                .on_click(cx.listener(|panel, _, _, cx| panel.place_image(cx))),
                        ),
                    ),
            )
            .child(self.list.clone());
        if let Some(layer) = selected {
            body = body.child(
                div()
                    .text_size(px(t.typography.caption))
                    .text_color(p.text_muted)
                    .child("Click the photo to position the selected layer."),
            );
            let mut form = FormLayout::new().compact(true).label_width(70.0);
            if layer.kind == Kind::Text {
                form = form
                    .row(FormRow::new(
                        "Text",
                        div()
                            .debug_selector(|| "annotate-text".into())
                            .child(self.text.clone()),
                    ))
                    .row(FormRow::new("Font", self.font.clone()))
                    .row(FormRow::new("Alignment", self.alignment.clone()))
                    .row(FormRow::new("", self.shadow.clone()));
            }
            for (number, field) in Number::ALL.into_iter().zip(&self.numbers) {
                if matches!(number, Number::Angle) && !layer.kind.is_line()
                    || matches!(number, Number::Height) && layer.kind.is_line()
                    || matches!(number, Number::Size)
                        && !layer.kind.is_line()
                        && layer.kind != Kind::Text
                {
                    continue;
                }
                let label = match number {
                    Number::Size if layer.kind.is_line() => "Stroke",
                    Number::Width if layer.kind.is_line() => "Length",
                    _ => number.label(),
                };
                form = form.row(FormRow::new(label, field.clone()));
            }
            if layer.kind != Kind::Image {
                form = form.row(FormRow::new(
                    "Colour",
                    div().flex().gap(px(4.0)).child(self.colour.clone()).child(
                        button("Apply", "annotate-colour".into()).on_click(cx.listener(
                            |panel, _, _, cx| {
                                let colour = Ink::parse(panel.colour.read(cx).text());
                                if let Some(colour) = colour {
                                    panel.change_active("colour", cx, |layer| {
                                        layer.colour = colour.0
                                    });
                                } else {
                                    panel
                                        .app
                                        .update(cx, |app, cx| {
                                            app.show_notice(
                                                "Enter a hex colour such as #FFFFFF.",
                                                cx,
                                            )
                                        })
                                        .ok();
                                }
                            },
                        )),
                    ),
                ));
            }
            body =
                body.child(form)
                    .child(
                        button("Delete Layer", "annotate-delete".into()).on_click(cx.listener(
                            |panel, _, _, cx| {
                                if let Some(index) = panel.active {
                                    panel.edit(&format!("delete-{index}"), cx, |layers| {
                                        if index < layers.len() {
                                            layers.remove(index);
                                        }
                                    });
                                }
                            },
                        )),
                    );
        }
        body
    }
}

impl Laika {
    pub(crate) fn toggle_annotate(&mut self, cx: &mut Context<Self>) {
        if self.annotate_panel.is_some() {
            self.close_annotate(cx);
        } else if self.has_photos() && self.photo().exif.video.is_none() {
            self.set_module(Module::Develop, cx);
            self.close_crop_tool(true, cx);
            self.close_masking(cx);
            self.close_retouch(cx);
            self.close_white_picker(cx);
            let app = cx.entity().clone();
            self.annotate_panel = Some(cx.new(|cx| Panel::new(&app, cx)));
            self.sync_picker(cx);
            cx.notify();
        }
    }

    pub(crate) fn close_annotate(&mut self, cx: &mut Context<Self>) {
        if self.annotate_panel.take().is_some() {
            self.sync_picker(cx);
            cx.notify();
        }
    }

    pub(crate) fn edit_annotations(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Vec<Layer>),
    ) {
        if !self.has_photos() {
            return;
        }
        let previous = self.photo().settings.annotations;
        let mut layers = (*previous.get()).clone();
        change(&mut layers);
        let annotations = AnnotationSet::of(layers);
        if annotations != previous {
            self.edit(cx, |photo| {
                photo.settings.annotations = annotations;
                photo.record(format!("annotation-{key}"), "Annotate", "");
            });
        }
    }

    pub(crate) fn annotation_pointer(&mut self, event: &PointerInput, cx: &mut Context<Self>) {
        if event.phase != PointerPhase::Released
            || !event.in_content
            || self.crop_tool.is_some()
            || self.loupe.show_before.get()
            || self.loupe.comparison.get().is_some()
        {
            return;
        }
        let Some(index) = self
            .annotate_panel
            .as_ref()
            .and_then(|panel| panel.read(cx).active)
        else {
            return;
        };
        let (w, h) = self.loupe.content.get();
        let x = (event.world.x / w.max(1.0) * 1000.0)
            .round()
            .clamp(0.0, 1000.0) as u16;
        let y = (event.world.y / h.max(1.0) * 1000.0)
            .round()
            .clamp(0.0, 1000.0) as u16;
        self.edit_annotations(&format!("{index}-position"), cx, |layers| {
            if let Some(layer) = layers.get_mut(index) {
                layer.frame[0] = x.min(999);
                layer.frame[1] = y.min(999);
            }
        });
    }
}
