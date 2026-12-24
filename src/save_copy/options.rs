//! Output options for desktop save dialogs which do not expose accessory controls.

use gpui_pre::{
    AppContext, Context, Entity, Render, Subscription, WeakEntity, Window, div, prelude::*, px,
};
use mkit::button::Button;
use mkit::dialog::{Dialog, OpenChanged};
use mkit::form_layout::{FormLayout, FormRow};
use mkit::scrubbable_number_field::ScrubbableNumberField;
use mkit::select::{OptionItem, Select, ValueChanged};

use super::{FileType, Item, Laika};
use crate::export::ExportSettings;
use crate::ui::{id, theme};

struct SaveCopyOptions {
    app: WeakEntity<Laika>,
    item: Item,
    settings: ExportSettings,
    generation: u64,
    format: Entity<Select>,
    quality: Entity<ScrubbableNumberField>,
    _format_changed: Subscription,
}

impl Laika {
    pub(super) fn open_save_copy_options(
        &mut self,
        item: Item,
        settings: ExportSettings,
        cx: &mut Context<Self>,
    ) {
        let app = cx.entity().downgrade();
        let generation = self.generation;
        let panel = cx.new(|cx: &mut Context<SaveCopyOptions>| {
            let formats = FileType::rendered_formats()
                .map(|format| OptionItem::new(format.id(), format.label()))
                .collect();
            let format = cx
                .new(|_| Select::new("Format", formats, Some(settings.file_type.id().to_owned())));
            let quality = cx.new(|_| {
                ScrubbableNumberField::new(f64::from(settings.quality))
                    .label("Quality")
                    .bounds(Some(0.0), Some(100.0))
                    .step(1.0)
                    .unit("%")
            });
            let changed = cx.subscribe(&format, |_, _, _: &ValueChanged, cx| cx.notify());
            SaveCopyOptions {
                app,
                item,
                settings,
                generation,
                format,
                quality,
                _format_changed: changed,
            }
        });
        let dialog = cx.new(|_| {
            Dialog::with_content("Save a Copy", move || panel.clone()).return_focus_to(&self.focus)
        });
        let closed = cx.subscribe(&dialog, |app, _, event: &OpenChanged, cx| {
            if !event.0 {
                app.save_copy_options = None;
                app.finish_save_copy(None, cx);
            }
        });
        self.save_copy_options = Some((dialog, closed));
        cx.notify();
    }
}

impl Render for SaveCopyOptions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let format = FileType::from_id(self.format.read(cx).value().unwrap_or_default());
        let mut fields = FormLayout::new()
            .compact(true)
            .label_width(96.0)
            .row(FormRow::new("Format", self.format.clone()));
        if format.has_quality(self.settings.lossless) {
            fields = fields.row(FormRow::new("Quality", self.quality.clone()));
        }
        div()
            .w(px(320.0))
            .flex()
            .flex_col()
            .gap(px(theme(cx).spacing.medium))
            .child(fields)
            .child(
                div().flex().justify_end().child(
                    Button::new("Choose Save Location…")
                        .id(id("save-copy-location"))
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            let mut settings = panel.settings.clone();
                            let quality =
                                panel.quality.read(cx).value().round().clamp(0.0, 100.0) as u8;
                            if format != settings.file_type || quality != settings.quality {
                                settings.size_limit_kb = None;
                            }
                            settings.file_type = format;
                            settings.quality = quality;
                            panel
                                .app
                                .update(cx, |app, cx| {
                                    app.save_copy_options = None;
                                    if app.generation == panel.generation {
                                        app.choose_save_copy_path(
                                            panel.item.clone(),
                                            settings,
                                            panel.generation,
                                            cx,
                                        );
                                    } else {
                                        app.finish_save_copy(None, cx);
                                    }
                                    cx.notify();
                                })
                                .ok();
                        })),
                ),
            )
    }
}
