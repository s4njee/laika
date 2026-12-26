//! Controls for the default export, copy, watermark and Album settings.

use gpui_pre::{Context, Div, Window, div, prelude::*, px};
use mkit::select::OptionItem;

use super::{Panel, Picker};
use crate::export::{self, PresetPurpose, Presets};
use crate::settings::*;

impl Panel {
    pub(super) fn export_defaults_control(
        &mut self,
        def: &'static Definition,
        prefs: &Prefs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = def.id;
        let value = def.json(prefs);
        if let Some(picker) = match id {
            "export.folder" => Some(Picker::ExportFolder),
            "export.save_copy_folder" => Some(Picker::SaveCopyFolder),
            "export.application" => Some(Picker::ExportApp),
            "export.watermark_image" => Some(Picker::WatermarkImage),
            _ => None,
        } {
            let path = value.as_str().map(std::path::Path::new);
            return self.path_row(path, picker, path.is_some(), cx);
        }
        if id == EXPORT_WATERMARK_TEXT.definition.id {
            let text = self.text_field(id, def.label, value.as_str().unwrap_or_default(), cx);
            return div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(text.clone())
                .child(self.button(
                    "settings-save-export-watermark-text",
                    "Save Watermark Text",
                    false,
                    move |panel, _, cx| {
                        let value = text.read(cx).text().trim().to_owned();
                        panel.write_scoped(cx, |prefs| {
                            prefs.set(&EXPORT_WATERMARK_TEXT, (!value.is_empty()).then_some(value))
                        });
                    },
                    cx,
                ));
        }
        let choice = |id: &str, label: &str| OptionItem::new(format!("value:{id}"), label);
        if id == VIDEO_EXPORT_PRESET.definition.id {
            let options = crate::video::Preset::ALL.into_iter()
                .map(|preset| choice(preset.id(), preset.label())).collect();
            return self.setting_picker(def, options, format!("value:{}", prefs.get(&VIDEO_EXPORT_PRESET)),
                "settings-video-export-preset", window, cx);
        }
        if id == PRINT_PAPER.definition.id || id == PRINT_SHARPEN.definition.id {
            let (options, current) = if id == PRINT_PAPER.definition.id {
                (crate::printing::PAPER_OPTIONS, prefs.get(&PRINT_PAPER))
            } else {
                (crate::printing::SHARPEN_OPTIONS, prefs.get(&PRINT_SHARPEN))
            };
            return self.setting_picker(def, options.iter().map(|(id, label)| choice(id, label)).collect(),
                format!("value:{current}"), "settings-print-option", window, cx);
        }
        if id == DRAG_PHOTO.definition.id || id == DRAG_PHOTO_ALT.definition.id {
            let setting = if id == DRAG_PHOTO.definition.id { &DRAG_PHOTO } else { &DRAG_PHOTO_ALT };
            let options = export::DragPhotoAs::OPTIONS.iter().map(|(id, label)| choice(id, label)).collect();
            let selected = format!("value:{}", prefs.value(setting).id());
            return self.setting_picker(def, options, selected, "settings-export-option", window, cx);
        }
        let (fallback, choices) = if id == SAVE_COPY_FORMAT.definition.id {
            ("Use Preset", export::FileType::rendered_formats().map(|format| choice(format.id(), format.label())).collect())
        } else if id == EXPORT_AFTER.definition.id {
            (
                "Use Preset or Last Export",
                vec![
                    choice("nothing", "Do Nothing"),
                    choice("finder", crate::file_manager::LABEL),
                    choice("open", "Open in Application"),
                ],
            )
        } else if id == EXPORT_WATERMARK.definition.id {
            (
                "Use Preset or Last Export",
                vec![
                    choice("none", "No Watermark"),
                    choice("text", "Text Watermark"),
                    choice("image", "Image Watermark"),
                ],
            )
        } else if id == ALBUM_ENCODING_PRESET.definition.id {
            (
                "Balanced",
                crate::album::output::available_presets(&export::presets_path())
                    .map(|preset| choice(&preset.name, &preset.name))
                    .collect(),
            )
        } else {
            let purpose = if id == SAVE_COPY_PRESET.definition.id {
                PresetPurpose::SaveCopy
            } else if id == CLIPBOARD_PRESET.definition.id {
                PresetPurpose::Clipboard
            } else {
                PresetPurpose::Export
            };
            let choices = Presets::load(&export::presets_path())
                .all()
                .iter()
                .filter(|preset| purpose.accepts(preset))
                .map(|preset| choice(&preset.name, &preset.name))
                .collect();
            let fallback = if id == EXPORT_PRESET.definition.id {
                "Last Export"
            } else if matches!(purpose, PresetPurpose::Clipboard) {
                "Default Rendering (Full-size JPEG)"
            } else {
                "Default Rendering"
            };
            (fallback, choices)
        };
        let options = std::iter::once(OptionItem::new("last", fallback))
            .chain(choices)
            .collect();
        let selected = value
            .as_str()
            .map_or_else(|| "last".into(), |name| format!("value:{name}"));
        self.setting_picker(def, options, selected, "settings-export-option", window, cx)
    }
}
