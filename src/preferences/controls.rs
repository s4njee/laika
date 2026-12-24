//! Registry-backed controls and the live effects of applying Settings values.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use gpui_pre::{
    AnyElement, AppContext, Context, Div, Entity, IntoElement, PathPromptOptions,
    Window, div, prelude::*, px,
};
use mkit::{
    scrubbable_number_field::{ScrubbableNumberField, ValueCommitted},
    select::{OptionItem, Select, ValueChanged},
    slider::{InteractionEnded, Slider},
    switch::{ChangeRequested, Switch},
    text_field::TextField,
};

use super::{
    panel::{Panel, SettingTarget, Snapshot},
    reveal,
};
#[path = "import_defaults.rs"]
mod import_ui;
#[path = "export_defaults.rs"]
mod export_ui;
#[path = "colour.rs"]
mod colour_ui;
#[path = "privacy.rs"]
mod privacy_ui;
#[path = "watched_folders.rs"]
mod watch_ui;

use crate::{
    app::{LibraryView, Sort},
    appearance::{AccessMode, Accent, Density, GridCells, InfoField, Surround},
    library_behavior::{Advance, DayBoundary, DeleteConfirmation, OpenPhoto},
    external::{Editor, What},
    imaging::output::ColorSpace,
    save::BackupSchedule,
    settings::*,
    tiles_net::{OSM, OSM_CREDIT, valid_template},
    ui::{self, palette, theme},
};

#[derive(Default)]
pub(super) struct Controls {
    switches: HashMap<&'static str, Entity<Switch>>,
    choices: HashMap<Choice, Entity<Select>>,
    import_choices: HashMap<&'static str, import_ui::PickerControl>,
    numbers: HashMap<&'static str, Number>,
    text: HashMap<&'static str, Text>,
    watches: watch_ui::Watches,
}

impl Controls {
    pub(super) fn reset_text(&mut self) {
        self.text.clear();
    }
}

const LABEL_FIELDS: [(&str, &str); 5] = [
    ("label-red", "Red"),
    ("label-yellow", "Yellow"),
    ("label-green", "Green"),
    ("label-blue", "Blue"),
    ("label-purple", "Purple"),
];

struct Number {
    field: Entity<ScrubbableNumberField>,
    slider: Entity<Slider>,
    saved: f64,
}

struct Text {
    field: Entity<TextField>,
    saved: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Choice {
    Launch,
    UpdateChannel,
    UpdateDelivery,
    LogLevel,
    Welcome,
    Language,
    DateOrder,
    TimeFormat,
    WeekStart,
    Distance,
    Altitude,
    Schedule,
    BackupRetention,
    Theme,
    Advance,
    ReturnOpens,
    DoubleClickOpens,
    DefaultSort,
    DefaultLibraryView,
    SecondWindowMode,
    DayBoundary,
    DeleteConfirmation,
    Density,
    Accent,
    Motion,
    Contrast,
    LoupeSurround,
    DevelopSurround,
    ProofSurround,
    GridCells,
    InfoLine { second: bool, index: usize },
    Display,
    EditorHandoff,
    EditorSpace,
    RemoveFill,
    MergeProjection,
    FineDrag,
    ClickZoom,
    SpaceZoom,
    ShadowColor,
    HighlightColor,
    PeakingColor,
    Scope,
    MaskColor,
    CropGuide,
    ComparisonMode,
}

impl Choice {
    fn options(self) -> Vec<OptionItem> {
        let fixed: &[(&str, &str)] = match self {
            Self::LogLevel => &[("off", "Off"), ("error", "Errors"), ("warn", "Warnings"), ("info", "Info"), ("debug", "Debug"), ("trace", "Trace")],
            Self::BackupRetention => &[("count", "Keep by count"), ("age", "Keep by age")],
            Self::UpdateChannel => &[("stable", "Stable"), ("nightly", "Nightly")],
            Self::UpdateDelivery => &[("notify", "Notify only"), ("download", "Download and offer to install")],
            Self::Launch => &[
                ("last_used", "Last opened"),
                ("default", "Default catalog"),
                ("specific", "Choose catalog…"),
            ],
            Self::Welcome => crate::region::Welcome::OPTIONS,
            Self::Language => crate::region::UiLanguage::OPTIONS,
            Self::DateOrder => crate::region::DateOrder::OPTIONS,
            Self::TimeFormat => crate::region::TimeFormat::OPTIONS,
            Self::WeekStart => crate::region::WeekStart::OPTIONS,
            Self::Distance => crate::region::Distance::OPTIONS,
            Self::Altitude => crate::region::Altitude::OPTIONS,
            Self::Density => Density::OPTIONS,
            Self::Accent => Accent::OPTIONS,
            Self::Motion => AccessMode::OPTIONS,
            Self::Contrast => AccessMode::OPTIONS,
            Self::ProofSurround => Surround::OPTIONS,
            Self::GridCells => GridCells::OPTIONS,
            Self::LoupeSurround | Self::DevelopSurround => {
                return Surround::OPTIONS.iter().filter(|(id, _)| Surround::GREYS.contains(id))
                    .map(|&(id, label)| OptionItem::new(id, label)).collect();
            }
            Self::InfoLine { .. } => {
                return InfoField::options().map(|(id, label)| OptionItem::new(id, label)).collect();
            }
            Self::RemoveFill => crate::imaging::retouch::Fill::OPTIONS,
            Self::MergeProjection => crate::imaging::merge::Projection::OPTIONS,
            Self::FineDrag => crate::develop_defaults::FineDrag::OPTIONS,
            Self::ClickZoom | Self::SpaceZoom => crate::develop_defaults::ZoomTarget::OPTIONS,
            Self::ShadowColor | Self::HighlightColor | Self::PeakingColor => crate::develop_defaults::OverlayColor::OPTIONS,
            Self::Scope => crate::view_aids::Scope::OPTIONS,
            Self::MaskColor => {
                return crate::masking::OVERLAYS.iter()
                    .map(|(id, label, _)| OptionItem::new(*id, *label)).collect();
            }
            Self::CropGuide => crate::crop::Guides::OPTIONS,
            Self::ComparisonMode => {
                return crate::before_after::Mode::options().map(|(id, label)| OptionItem::new(id, label)).collect();
            }
            Self::Advance => Advance::OPTIONS,
            Self::ReturnOpens => OpenPhoto::OPTIONS,
            Self::DoubleClickOpens => OpenPhoto::OPTIONS,
            Self::DefaultSort => Sort::OPTIONS,
            Self::DefaultLibraryView => LibraryView::OPTIONS,
            Self::SecondWindowMode => crate::second_window::Mode::OPTIONS,
            Self::DayBoundary => DayBoundary::OPTIONS,
            Self::DeleteConfirmation => DeleteConfirmation::OPTIONS,
            Self::Display => &[
                ("system", "System"),
                ("srgb", "sRGB"),
                ("profile", "ICC profile"),
            ],
            Self::Schedule => {
                return BackupSchedule::ALL
                    .into_iter()
                    .map(|value| OptionItem::new(value.id(), value.label()))
                    .collect();
            }
            Self::Theme => {
                return Appearance::ALL
                    .into_iter()
                    .map(|(value, label)| OptionItem::new(value.id(), label))
                    .collect();
            }
            Self::EditorHandoff => {
                return What::ALL
                    .into_iter()
                    .map(|value| OptionItem::new(value.id(), value.label()))
                    .collect();
            }
            Self::EditorSpace => {
                return ColorSpace::ALL
                    .into_iter()
                    .map(|value| OptionItem::new(value.id(), value.label()))
                    .collect();
            }
        };
        fixed
            .iter()
            .map(|&(id, label)| OptionItem::new(id, label))
            .collect()
    }
}

#[derive(Clone, Copy)]
enum Picker {
    Catalog,
    Backup,
    Editor,
    AddEditor,
    Import,
    SecondImport,
    Archive,
    Lensfun,
    Ffmpeg,
    ExportFolder,
    SaveCopyFolder,
    EnhanceFolder,
    ExportApp,
    WatermarkImage,
    ProofProfile,
}

impl Picker {
    fn label(self) -> &'static str {
        match self {
            Self::Catalog => "Choose Catalog",
            Self::Backup => "Choose Backup Folder",
            Self::Editor => "Choose Default Editor",
            Self::AddEditor => "Add External Editor",
            Self::Import => "Choose Import Destination",
            Self::SecondImport => "Choose Second Copy Destination",
            Self::Archive => "Choose MBTiles Archive",
            Self::Lensfun => "Choose Lensfun Data Folder",
            Self::Ffmpeg => "Choose FFmpeg",
            Self::ExportFolder => "Choose Export Folder",
            Self::SaveCopyFolder => "Choose Save a Copy Folder",
            Self::EnhanceFolder => "Choose Enhance Folder",
            Self::ExportApp => "Choose After-export Application",
            Self::WatermarkImage => "Choose Watermark Image",
            Self::ProofProfile => "Choose Proof Profile",
        }
    }
}

impl Panel {
    fn gpu_adapter_control(
        &mut self,
        def: &'static Definition,
        prefs: &Prefs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let options = std::iter::once(OptionItem::new("last", "Automatic"))
            .chain(crate::imaging::gpu::adapter_choices().iter().map(|(id, label)| {
                OptionItem::new(format!("value:{id}"), label)
            })).collect();
        let selected = prefs.get(&GPU_ADAPTER).as_ref().map_or_else(|| "last".into(), |id| format!("value:{id}"));
        self.setting_picker(def, options, selected, "settings-gpu-adapter", window, cx)
    }

    pub(super) fn render_control(
        &mut self,
        def: &'static Definition,
        state: &Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prefs = &state.prefs;
        let id = def.id;
        if id == UPDATE_CHANNEL.definition.id {
            return self.choice(Choice::UpdateChannel, def.label, prefs.get(&UPDATE_CHANNEL), window, cx).into_any_element();
        }
        if id == SIMILAR_INDEX.definition.id {
            let options = [("on-import", "On Import"), ("on-demand", "On Demand"), ("never", "Never")]
                .into_iter().map(|(key, label)| OptionItem::new(format!("value:{key}"), label)).collect();
            return self.setting_picker(def, options, format!("value:{}", prefs.get(&SIMILAR_INDEX)),
                "settings-similarity-index", window, cx).into_any_element();
        }
        if id == UPDATE_DELIVERY.definition.id {
            return self.choice(Choice::UpdateDelivery, def.label, prefs.get(&UPDATE_DELIVERY), window, cx).into_any_element();
        }
        if id == LOG_LEVEL.definition.id {
            return self.choice(Choice::LogLevel, def.label, prefs.get(&LOG_LEVEL), window, cx).into_any_element();
        }
        if id == FFMPEG_BINARY.definition.id {
            let path = prefs.get(&FFMPEG_BINARY);
            use crate::video::{Tool, availability};
            return div().flex().flex_col().gap(px(8.))
                .child(self.path_row(path.as_deref(), Picker::Ffmpeg, path.is_some(), cx))
                .children(availability::notice(self.owner.clone(), &[Tool::Ffmpeg, Tool::Ffprobe, Tool::Ffplay], true, cx))
                .into_any_element();
        }
        if id == LENSFUN_FOLDER.definition.id {
            return self.path_row(prefs.get(&LENSFUN_FOLDER).as_deref(), Picker::Lensfun, prefs.get(&LENSFUN_FOLDER).is_some(), cx).into_any_element();
        }
        if let Some(row) = self.network_control(def, state, window, cx) {
            return row.into_any_element();
        }
        if id == DISPLAY_OVERRIDES.definition.id {
            return self.monitor_controls(state, cx).into_any_element();
        }
        if let Some(control) = self.colour_default_control(def, prefs, window, cx) {
            return control.into_any_element();
        }
        if id == GPU_ADAPTER.definition.id {
            return self.gpu_adapter_control(def, prefs, window, cx).into_any_element();
        }
        if id == ANNOTATION_FONT.definition.id || id == ANNOTATION_FONTS.definition.id {
            let choices = if id == ANNOTATION_FONT.definition.id {
                crate::imaging::lettering::fonts(prefs.value(&ANNOTATION_FONTS))
                    .into_iter().map(|name| OptionItem::new(format!("value:{name}"), name)).collect()
            } else {
                crate::imaging::lettering::FontSource::OPTIONS.iter()
                    .map(|(id, label)| OptionItem::new(format!("value:{id}"), *label)).collect()
            };
            let selected = if id == ANNOTATION_FONT.definition.id {
                format!("value:{}", prefs.get(&ANNOTATION_FONT))
            } else {
                format!("value:{}", prefs.value(&ANNOTATION_FONTS).id())
            };
            return self.setting_picker(def, choices, selected, "settings-annotation-font", window, cx).into_any_element();
        }
        if id == ANNOTATION_COLOUR.definition.id {
            let field = self.text_field(id, def.label, &prefs.value(&ANNOTATION_COLOUR).hex(), cx);
            return div().flex().gap(px(8.0)).child(field.clone()).child(self.button(
                "settings-annotation-colour-save", "Set Colour", false,
                move |panel, _, cx| {
                    let text = field.read(cx).text();
                    if let Some(colour) = crate::imaging::annotation::Ink::parse(text) {
                        panel.write_scoped(cx, |prefs| prefs.set(&ANNOTATION_COLOUR, colour));
                    } else {
                        panel.status = Some("Enter a hex colour such as #FFFFFF or #FFFFFF80.".into());
                        cx.notify();
                    }
                }, cx,
            )).into_any_element();
        }
        if def.section == Section::Export && id != SAVE_COPY_QUALITY.definition.id && id != PRINT_MARGIN.definition.id {
            return self.export_defaults_control(def, prefs, window, cx).into_any_element();
        }
        if id == EDITOR_PRESETS.definition.id {
            return self.editor_presets_control(prefs, cx).into_any_element();
        }
        if id == WATCHED_FOLDERS.definition.id {
            return self.watched_folders_control(cx).into_any_element();
        }
        if def.section == Section::Import {
            return self.import_control(def, prefs, window, cx).into_any_element();
        }
        if def.section == Section::Metadata && let Some(control) = self.metadata_control(def, prefs, window, cx) {
            return control.into_any_element();
        }
        match def.kind {
            Kind::Unsigned { min, max } | Kind::Decimal { min, max } => {
                return self
                    .number(def, state, min, max, window, cx)
                    .into_any_element();
            }
            Kind::Switch => {
                let value = if id == AUTO_WRITE_XMP.definition.id {
                    state.auto_xmp
                } else {
                    def.checked(prefs).unwrap_or_default()
                };
                let toggle = self.switch(def, id, def.label, value, window, cx);
                return toggle.into_any_element();
            }
            _ => {}
        }
        let row = div().flex().flex_col().gap(px(theme(cx).spacing.small));
        let result = match id {
            id if id == LAUNCH_CATALOG.definition.id => {
                let selected = match prefs.get(&LAUNCH_CATALOG) {
                    LaunchCatalog::LastUsed => "last_used",
                    LaunchCatalog::Default => "default",
                    LaunchCatalog::Specific(_) => "specific",
                };
                let path = match prefs.get(&LAUNCH_CATALOG) {
                    LaunchCatalog::Specific(path) => Some(path.as_path()),
                    _ => None,
                };
                row.child(self.choice(Choice::Launch, def.label, selected, window, cx))
                    .child(self.path_row(path, Picker::Catalog, false, cx))
            }
            id if id == LAUNCH_WELCOME.definition.id => row.child(self.choice(
                Choice::Welcome, def.label, prefs.value(&LAUNCH_WELCOME).id(), window, cx,
            )),
            id if id == UI_LANGUAGE.definition.id => row.child(self.choice(
                Choice::Language, def.label, prefs.value(&UI_LANGUAGE).id(), window, cx,
            )),
            id if id == DATE_ORDER.definition.id => row.child(self.choice(
                Choice::DateOrder, def.label, prefs.value(&DATE_ORDER).id(), window, cx,
            )),
            id if id == TIME_FORMAT.definition.id => row.child(self.choice(
                Choice::TimeFormat, def.label, prefs.value(&TIME_FORMAT).id(), window, cx,
            )),
            id if id == WEEK_START.definition.id => row.child(self.choice(
                Choice::WeekStart, def.label, prefs.value(&WEEK_START).id(), window, cx,
            )),
            id if id == DISTANCE_UNITS.definition.id => row.child(self.choice(
                Choice::Distance, def.label, prefs.value(&DISTANCE_UNITS).id(), window, cx,
            )),
            id if id == ALTITUDE_UNITS.definition.id => row.child(self.choice(
                Choice::Altitude, def.label, prefs.value(&ALTITUDE_UNITS).id(), window, cx,
            )),
            id if id == DENSITY.definition.id => row.child(self.choice(
                Choice::Density, def.label, prefs.value(&DENSITY).id(), window, cx,
            )),
            id if id == ACCENT.definition.id => row.child(self.choice(
                Choice::Accent, def.label, prefs.value(&ACCENT).id(), window, cx,
            )),
            id if id == REDUCE_MOTION.definition.id => row.child(self.choice(
                Choice::Motion, def.label, prefs.value(&REDUCE_MOTION).id(), window, cx,
            )),
            id if id == INCREASE_CONTRAST.definition.id => row.child(self.choice(
                Choice::Contrast, def.label, prefs.value(&INCREASE_CONTRAST).id(), window, cx,
            )),
            id if id == LOUPE_SURROUND.definition.id => row.child(self.choice(
                Choice::LoupeSurround, def.label, prefs.value(&LOUPE_SURROUND).id(), window, cx,
            )),
            id if id == DEVELOP_SURROUND.definition.id => row.child(self.choice(
                Choice::DevelopSurround, def.label, prefs.value(&DEVELOP_SURROUND).id(), window, cx,
            )),
            id if id == PROOF_SURROUND.definition.id => row.child(self.choice(
                Choice::ProofSurround, def.label, prefs.value(&PROOF_SURROUND).id(), window, cx,
            )),
            id if id == GRID_CELLS.definition.id => row.child(self.choice(
                Choice::GridCells, def.label, prefs.value(&GRID_CELLS).id(), window, cx,
            )),
            id if id == INFO_ONE.definition.id || id == INFO_TWO.definition.id => {
                let second = id == INFO_TWO.definition.id;
                let fields = prefs.value(if second { &INFO_TWO } else { &INFO_ONE });
                row.children(["Line 1", "Line 2", "Line 3"].into_iter().enumerate().map(|(index, label)| {
                    let choice = self.choice(Choice::InfoLine { second, index }, label, &fields[index].id(), window, cx);
                    self.labelled(label, choice, cx)
                }))
            }
            id if id == AUTO_ADVANCE.definition.id => row.child(self.choice(
                Choice::Advance, def.label, prefs.value(&AUTO_ADVANCE).id(), window, cx,
            )),
            id if id == RETURN_OPENS.definition.id => row.child(self.choice(
                Choice::ReturnOpens, def.label, prefs.value(&RETURN_OPENS).id(), window, cx,
            )),
            id if id == DOUBLE_CLICK_OPENS.definition.id => row.child(self.choice(
                Choice::DoubleClickOpens, def.label, prefs.value(&DOUBLE_CLICK_OPENS).id(), window, cx,
            )),
            id if id == DEFAULT_SORT.definition.id => row.child(self.choice(
                Choice::DefaultSort, def.label, prefs.value(&DEFAULT_SORT).id(), window, cx,
            )),
            id if id == DEFAULT_LIBRARY_VIEW.definition.id => row.child(self.choice(
                Choice::DefaultLibraryView, def.label, prefs.value(&DEFAULT_LIBRARY_VIEW).id(), window, cx,
            )),
            id if id == DEFAULT_SECOND_WINDOW_MODE.definition.id => row.child(self.choice(
                Choice::SecondWindowMode, def.label, prefs.get(&DEFAULT_SECOND_WINDOW_MODE), window, cx,
            )),
            id if id == TIMELINE_DAY_BOUNDARY.definition.id => row.child(self.choice(
                Choice::DayBoundary, def.label, prefs.value(&TIMELINE_DAY_BOUNDARY).id(), window, cx,
            )),
            id if id == DELETE_CONFIRMATION.definition.id => row.child(self.choice(
                Choice::DeleteConfirmation, def.label, prefs.value(&DELETE_CONFIRMATION).id(), window, cx,
            )),
            id if id == BACKUP_SCHEDULE.definition.id => {
                row.child(self.choice(Choice::Schedule, def.label, state.schedule.id(), window, cx))
            }
            id if id == BACKUP_RETENTION.definition.id => row.child(self.choice(
                Choice::BackupRetention, def.label, prefs.get(&BACKUP_RETENTION), window, cx,
            )),
            id if id == BACKUP_FOLDER.definition.id => row.child(self.path_row(
                Some(&state.backup_location),
                Picker::Backup,
                prefs.get(&BACKUP_FOLDER).is_some(),
                cx,
            )),
            id if id == EDITOR.definition.id => row
                .child(self.path_row(
                    prefs.get(&EDITOR).as_deref(),
                    Picker::Editor,
                    prefs.get(&EDITOR).is_some(),
                    cx,
                ))
                .when(prefs.get(&EDITOR).is_none(), |row| {
                    row.child(self.note("Choose from installed editors in Edit In.", cx))
                }),
            id if id == EDITORS.definition.id => self.editor_list(prefs, cx),
            id if id == EDIT_OPTIONS.definition.id => {
                let options = prefs.value(&EDIT_OPTIONS).unwrap_or_default();
                let handoff = self.choice(
                    Choice::EditorHandoff,
                    "What to send to the editor",
                    options.what.id(),
                    window,
                    cx,
                );
                row.child(self.labelled("Send to editor", handoff, cx))
                    .when(options.what == What::Adjusted, |row| {
                        let space = self.choice(
                            Choice::EditorSpace,
                            "External editor colour space",
                            options.space.id(),
                            window,
                            cx,
                        );
                        let depth = self.switch(
                            def,
                            "editor-depth",
                            "16-bit TIFF",
                            options.sixteen_bit,
                            window,
                            cx,
                        );
                        row.child(self.labelled("Colour space", space, cx))
                            .child(self.labelled("16-bit TIFF", depth, cx))
                    })
            }
            id if id == APPEARANCE.definition.id => row.child(self.choice(
                Choice::Theme,
                def.label,
                prefs.value(&APPEARANCE).id(),
                window,
                cx,
            )),
            id if id == DEVELOP_DEFAULTS.definition.id => row.child(self.develop_defaults_control(prefs, window, cx)),
            id if id == ENHANCE_FOLDER.definition.id => row.child(self.path_row(
                prefs.get(&ENHANCE_FOLDER).as_deref(), Picker::EnhanceFolder,
                prefs.get(&ENHANCE_FOLDER).is_some(), cx,
            )),
            id if id == REMOVE_FILL.definition.id => row.child(self.choice(
                Choice::RemoveFill, def.label, prefs.value(&REMOVE_FILL).id(), window, cx,
            )),
            id if id == MERGE_PROJECTION.definition.id => row.child(self.choice(
                Choice::MergeProjection, def.label, prefs.value(&MERGE_PROJECTION).id(), window, cx,
            )),
            id if id == SLIDER_FINE.definition.id => row.child(self.choice(
                Choice::FineDrag, def.label, prefs.value(&SLIDER_FINE).id(), window, cx,
            )),
            id if id == CLICK_ZOOM.definition.id => row.child(self.choice(
                Choice::ClickZoom, def.label, prefs.value(&CLICK_ZOOM).id(), window, cx,
            )),
            id if id == SPACE_ZOOM.definition.id => row.child(self.choice(
                Choice::SpaceZoom, def.label, prefs.value(&SPACE_ZOOM).id(), window, cx,
            )),
            id if id == SHADOW_CLIP_COLOR.definition.id => row.child(self.choice(
                Choice::ShadowColor, def.label, prefs.value(&SHADOW_CLIP_COLOR).id(), window, cx,
            )),
            id if id == HIGHLIGHT_CLIP_COLOR.definition.id => row.child(self.choice(
                Choice::HighlightColor, def.label, prefs.value(&HIGHLIGHT_CLIP_COLOR).id(), window, cx,
            )),
            id if id == AID_PEAKING_COLOR.definition.id => row.child(self.choice(
                Choice::PeakingColor, def.label, prefs.value(&AID_PEAKING_COLOR).id(), window, cx,
            )),
            id if id == AID_SCOPE.definition.id => row.child(self.choice(
                Choice::Scope, def.label, prefs.value(&AID_SCOPE).id(), window, cx,
            )),
            id if id == MASK_COLOR.definition.id => row.child(self.choice(
                Choice::MaskColor, def.label, prefs.value(&MASK_COLOR).id(), window, cx,
            )),
            id if id == CROP_GUIDE.definition.id => row.child(self.choice(
                Choice::CropGuide, def.label, prefs.value(&CROP_GUIDE).id(), window, cx,
            )),
            id if id == COMPARISON_MODE.definition.id => row.child(self.choice(
                Choice::ComparisonMode, def.label, prefs.value(&COMPARISON_MODE).id(), window, cx,
            )),
            id if id == LABEL_NAMES.definition.id => {
                let names = prefs.get(&LABEL_NAMES);
                let lightroom = crate::catalog::default_label_names();
                let bridge = crate::library_behavior::bridge_label_names();
                let active = if names == &lightroom { "Lightroom names" }
                    else if names == &bridge { "Bridge names" } else { "Custom names" };
                row.child(div().flex().flex_wrap().items_center().gap(px(theme(cx).spacing.small))
                    .child(self.note(active, cx))
                    .child(self.button("settings-label-lightroom", "Use Lightroom Names", names == &lightroom,
                        |panel, _, cx| { panel.write_scoped(cx, |prefs| prefs.set(&LABEL_NAMES, crate::catalog::default_label_names())); }, cx))
                    .child(self.button("settings-label-bridge", "Use Bridge Names", names == &bridge,
                        |panel, _, cx| { panel.write_scoped(cx, |prefs| prefs.set(&LABEL_NAMES, crate::library_behavior::bridge_label_names())); }, cx)))
                    .child(self.label_fields(names, cx))
            }
            id if id == DISPLAY.definition.id => {
                let profile = match prefs.get(&DISPLAY) {
                    DisplayPreference::Profile(path) => ("profile", Some(path.as_path())),
                    DisplayPreference::System => ("system", None),
                    DisplayPreference::Srgb => ("srgb", None),
                };
                row.child(self.choice(Choice::Display, def.label, profile.0, window, cx))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(self.button(
                                "settings-pick-icc",
                                "Choose ICC Profile…",
                                !state.allow_profile || state.choosing_profile,
                                |panel, _, cx| {
                                    panel
                                        .owner
                                        .update(cx, |app, cx| app.choose_display_profile(cx))
                                        .ok();
                                },
                                cx,
                            ))
                            .when_some(profile.1, |buttons, path| {
                                buttons.child(self.reveal_button("settings-reveal-icc", path, cx))
                            }),
                    )
                    .children(
                        profile
                            .1
                            .map(|path| self.note(path.display().to_string(), cx)),
                    )
                    .child(self.note(state.display_status.clone(), cx))
                    .children(state.display_note.map(|note| self.note(note, cx)))
            }
            id if id == MAP_ARCHIVE.definition.id => row.child(self.path_row(
                prefs.get(&MAP_ARCHIVE).as_deref(),
                Picker::Archive,
                prefs.get(&MAP_ARCHIVE).is_some(),
                cx,
            )),
            id if id == MAP_TILE_URL.definition.id => row.child(self.text_entry(
                def,
                def.label,
                prefs.get(&MAP_TILE_URL).as_deref().unwrap_or(OSM),
                cx,
            )),
            id if id == MAP_ATTRIBUTION.definition.id => row.child(self.text_entry(
                def,
                def.label,
                prefs.get(&MAP_ATTRIBUTION).as_deref().unwrap_or(OSM_CREDIT),
                cx,
            )),
            _ => row,
        };
        result.into_any_element()
    }

    fn labelled(&self, label: &'static str, control: impl IntoElement, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(theme(cx).spacing.small))
            .child(self.note(label, cx))
            .child(control)
    }

    pub(super) fn note(&self, text: impl Into<gpui_pre::SharedString>, cx: &Context<Self>) -> Div {
        div()
            .text_color(palette(cx).text_muted)
            .text_size(px(theme(cx).typography.caption))
            .child(text.into())
    }

    fn number(
        &mut self,
        def: &'static Definition,
        state: &Snapshot,
        min: u64,
        max: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let saved = def.numeric(&state.prefs);
        let from_copy_preset = def.id == SAVE_COPY_QUALITY.definition.id;
        let value = saved.unwrap_or_else(|| {
            if from_copy_preset {
                let presets = crate::export::Presets::load(&crate::export::presets_path());
                let preset = state.prefs.get(&SAVE_COPY_PRESET).as_deref();
                return f64::from(crate::export::PresetPurpose::SaveCopy.named(preset, &presets)
                    .map_or_else(|| crate::export::ExportSettings::default().quality, |preset| preset.settings.quality));
            }
            min as f64
        });
        let divisor = if def.id == THUMBNAIL_CACHE_MB.definition.id {
            1024.0
        } else {
            1.0
        };
        let unit = match def.id {
            id if id == THUMBNAIL_CACHE_MB.definition.id => "GB",
            id if [
                MAP_CACHE_MB.definition.id, SMART_PREVIEW_LIMIT_MB.definition.id,
                VIDEO_PROXY_LIMIT_MB.definition.id, MODEL_LIMIT_MB.definition.id,
                LOG_LIMIT_MB.definition.id, BACKUP_LIMIT_MB.definition.id,
            ].contains(&id) => "MiB",
            id if id == PREVIEW_PIXELS.definition.id => "px",
            id if id == SMART_PREVIEW_EXPIRE_DAYS.definition.id => "days",
            id if [UI_SCALE.definition.id, TEXT_SCALE.definition.id, MASK_OPACITY.definition.id, MERGE_DEGHOST.definition.id, MERGE_BOUNDARY_WARP.definition.id, AID_ZEBRA_LEVEL.definition.id, SAVE_COPY_QUALITY.definition.id, ANNOTATION_SIZE.definition.id].contains(&id) => "%",
            _ => "",
        };
        let step = if divisor > 1.0 { 1.0 / divisor } else { 1.0 };
        let display = value / divisor;
        let min = min as f64 / divisor;
        let max = max as f64 / divisor;
        let control = self.controls.numbers.entry(def.id).or_insert_with(|| {
            let slider = cx.new(|_| Slider::new(def.label, display, min, max, step));
            let field = cx.new(|_| {
                ScrubbableNumberField::new(display)
                    .precision_step(if matches!(def.kind, Kind::Decimal { .. }) { 0.01 } else { step })
                    .label(def.label)
                    .description(def.help)
                    .bounds(Some(min), Some(max))
                    .step(step)
                    .unit(unit)
            });
            self.subscriptions.push(cx.subscribe_in(
                &slider,
                window,
                move |panel, _, event: &InteractionEnded, _, cx| {
                    if let Some(value) = event.0.first() {
                        panel.apply_number(def, value * divisor, cx);
                    }
                },
            ));
            self.subscriptions.push(cx.subscribe_in(
                &field,
                window,
                move |panel, _, event: &ValueCommitted, _, cx| {
                    panel.apply_number(def, event.value * divisor, cx);
                },
            ));
            Number {
                field,
                slider,
                saved: value,
            }
        });
        if control.saved != value {
            control.saved = value;
            control
                .slider
                .update(cx, |slider, cx| slider.set_value(vec![display], cx));
            control
                .field
                .update(cx, |field, cx| field.set_value(display, cx));
        }
        let field = control.field.clone();
        let slider = control.slider.clone();
        let id = def.id;
        let mut row = div()
            .flex()
            .flex_col()
            .gap(px(theme(cx).spacing.small))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .child(div().flex_1().min_w(px(80.0)).child(slider))
                    .child(
                        div()
                            .w(px(112.0))
                            .debug_selector(move || format!("settings-number-{id}"))
                            .child(field),
                    ),
            );
        if from_copy_preset {
            row = row.child(self.button("settings-save-copy-use-preset-quality", "Use Preset Quality", saved.is_none(), |panel, _, cx| {
                panel.write_scoped(cx, |prefs| prefs.set(&SAVE_COPY_QUALITY, None));
            }, cx));
        }
        if id == THUMBNAIL_CACHE_MB.definition.id {
            let disk = self
                .disk_usage
                .map(|bytes| format!("{} on disk", crate::activity::file_size(bytes)));
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(self.button(
                        "settings-purge-thumbnails",
                        "Purge Thumbnails",
                        self.cache_busy,
                        |panel, _, cx| panel.refresh_cache(true, cx),
                        cx,
                    ))
                    .children(disk.map(|disk| self.note(disk, cx))),
            );
        }
        if id == BACKUPS_TO_KEEP.definition.id {
            row = row.child(div().flex().flex_wrap().gap(px(8.0)).child(self.button(
                "settings-backup-now",
                "Back Up Now",
                !state.catalog_open,
                |panel, _, cx| {
                    panel.owner.update(cx, |app, cx| app.back_up_now(cx)).ok();
                },
                cx,
            )).child(self.button(
                "settings-restore-backup",
                "Restore from Backup…",
                false,
                |panel, _, cx| {
                    let _ = panel.origin.update(cx, |app, window, cx| {
                        window.activate_window();
                        app.open_restore_backups(cx);
                    });
                },
                cx,
            )));
        }
        row
    }

    fn apply_number(
        &mut self,
        def: &'static Definition,
        value: f64,
        cx: &mut Context<Self>,
    ) {
        if !self.write_scoped(cx, |prefs| def.set_numeric(prefs, value)) {
            if let Some(saved) = self.owner.upgrade().and_then(|app| {
                let app = app.read(cx);
                if self.editing_catalog() {
                    def.numeric(&app.catalog.settings.resolve(&app.prefs))
                } else {
                    def.numeric(&app.prefs)
                }
            }) && let Some(control) = self.controls.numbers.get_mut(def.id)
            {
                let divisor = if def.id == THUMBNAIL_CACHE_MB.definition.id {
                    1024.0
                } else {
                    1.0
                };
                let saved_display = saved / divisor;
                control
                    .field
                    .update(cx, |field, cx| field.set_value(saved_display, cx));
                control
                    .slider
                    .update(cx, |slider, cx| slider.set_value(vec![saved_display], cx));
            }
            return;
        }
        match def.id {
            id if id == THUMBNAIL_CACHE_MB.definition.id => {
                crate::thumbs::disk::set_limit(value as u32);
                self.refresh_cache(false, cx);
            }
            id if id == MAP_CACHE_MB.definition.id => {
                self.owner.update(cx, |app, cx| app.trim_map_cache(cx)).ok();
            }
            id if id == SMART_PREVIEW_EXPIRE_DAYS.definition.id => {
                self.owner.update(cx, |app, cx| app.discard_expired_smart_previews(cx)).ok();
            }
            id if [VIDEO_PROXY_LIMIT_MB.definition.id, MODEL_LIMIT_MB.definition.id].contains(&id) => {
                self.maintain_future_stores(cx);
            }
            id if id == MEMORY_THUMBNAILS.definition.id => {
                self.owner.update(cx, |app, cx| app.evict_thumbs(cx)).ok();
            }
            _ => {}
        }
    }

    fn switch(
        &mut self,
        def: &'static Definition,
        key: &'static str,
        label: &'static str,
        value: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let control = self.controls.switches.entry(key).or_insert_with(|| {
            let toggle = cx.new(|_| Switch::controlled(label, value).label_hidden(true));
            self.subscriptions.push(cx.subscribe_in(
                &toggle,
                window,
                move |panel, _, event: &ChangeRequested, window, cx| {
                    panel.apply_switch(def, key, event.0, window, cx);
                },
            ));
            toggle
        });
        if control.read(cx).is_checked() != value {
            control.update(cx, |toggle, cx| {
                toggle.set_checked(value);
                cx.notify();
            });
        }
        div()
            .debug_selector(move || format!("settings-switch-{key}"))
            .child(control.clone())
    }

    fn apply_switch(
        &mut self,
        def: &'static Definition,
        key: &'static str,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = def.id;
        if key == "editor-depth" {
            self.edit_handoff(cx, |options| options.sixteen_bit = on);
        } else if id == AUTO_WRITE_XMP.definition.id {
            self.write_scoped(cx, |prefs| prefs.set(&AUTO_WRITE_XMP, Some(on)));
        } else if id == GPU.definition.id {
            self.owner
                .update(cx, |app, cx| app.set_gpu_preference(on, cx))
                .ok();
        } else if id == WORK_OFFLINE.definition.id {
            self.owner.update(cx, |app, cx| app.set_work_offline(on, cx)).ok();
        } else if id == UPDATE_AUTOMATIC.definition.id {
            self.owner
                .update(cx, |app, cx| app.set_automatic_updates(on, cx))
                .ok();
        } else if id == MAP_ONLINE.definition.id {
            let _ = self.owner.update(cx, |app, cx| app.set_map_consent(on, window, cx));
        } else {
            self.write_scoped(cx, |prefs| def.set_checked(prefs, on));
        }
    }

    fn choice(
        &mut self,
        kind: Choice,
        label: &'static str,
        current: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let control = self.controls.choices.entry(kind).or_insert_with(|| {
            let select =
                cx.new(|_| Select::controlled(label, kind.options(), Some(current.into())));
            self.subscriptions.push(cx.subscribe_in(
                &select,
                window,
                move |panel, _, event: &ValueChanged, _, cx| {
                    if let Some(chosen) = &event.0 {
                        panel.apply_choice(kind, chosen, cx);
                    }
                },
            ));
            select
        });
        if control.read(cx).value() != Some(current) {
            control.update(cx, |select, cx| select.set_value(Some(current.into()), cx));
        }
        if matches!(kind, Choice::Distance | Choice::Altitude) {
            control.update(cx, |select, cx| {
                for option in kind.options() {
                    select.set_option_label(&option.id, crate::strings::text(cx, &option.label), cx);
                }
            });
        }
        div().debug_selector(move || format!("settings-choice-{kind:?}")).child(control.clone())
    }

    fn apply_choice(
        &mut self,
        kind: Choice,
        id: &str,
        cx: &mut Context<Self>,
    ) {
        match kind {
            Choice::LogLevel => {
                self.write(cx, |prefs| prefs.set(&LOG_LEVEL, id.to_owned()));
            }
            Choice::BackupRetention => {
                self.write_scoped(cx, |prefs| prefs.set(&BACKUP_RETENTION, id.to_owned()));
            }
            Choice::UpdateChannel => {
                self.write(cx, |prefs| prefs.set(&UPDATE_CHANNEL, id.to_owned()));
            }
            Choice::UpdateDelivery => {
                self.write(cx, |prefs| prefs.set(&UPDATE_DELIVERY, id.to_owned()));
            }
            Choice::Launch if id == "specific" => self.choose_path(Picker::Catalog, cx),
            Choice::Launch => {
                let mode = if id == "default" {
                    LaunchCatalog::Default
                } else {
                    LaunchCatalog::LastUsed
                };
                self.write(cx, |prefs| prefs.set(&LAUNCH_CATALOG, mode));
            }
            Choice::Welcome => {
                if let Some(value) = crate::region::Welcome::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&LAUNCH_WELCOME, value));
                }
            }
            Choice::Language => {
                if let Some(value) = crate::region::UiLanguage::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&UI_LANGUAGE, value));
                }
            }
            Choice::DateOrder => {
                if let Some(value) = crate::region::DateOrder::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&DATE_ORDER, value));
                }
            }
            Choice::TimeFormat => {
                if let Some(value) = crate::region::TimeFormat::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&TIME_FORMAT, value));
                }
            }
            Choice::WeekStart => {
                if let Some(value) = crate::region::WeekStart::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&WEEK_START, value));
                }
            }
            Choice::Distance => {
                if let Some(value) = crate::region::Distance::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&DISTANCE_UNITS, value));
                }
            }
            Choice::Altitude => {
                if let Some(value) = crate::region::Altitude::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&ALTITUDE_UNITS, value));
                }
            }
            Choice::Schedule => {
                self.write_scoped(cx, |prefs| {
                    prefs.set(&BACKUP_SCHEDULE, Some(BackupSchedule::from_id(id)))
                });
            }
            Choice::Theme => {
                if let Some((theme, _)) = Appearance::ALL
                    .into_iter()
                    .find(|(theme, _)| theme.id() == id)
                {
                    self.write(cx, |prefs| prefs.set(&APPEARANCE, theme));
                }
            }
            Choice::Density => {
                if let Some(value) = Density::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&DENSITY, value));
                }
            }
            Choice::Accent => {
                if let Some(value) = Accent::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&ACCENT, value));
                }
            }
            Choice::Motion => {
                if let Some(value) = AccessMode::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&REDUCE_MOTION, value));
                }
            }
            Choice::Contrast => {
                if let Some(value) = AccessMode::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&INCREASE_CONTRAST, value));
                }
            }
            Choice::LoupeSurround => {
                if let Some(value) = Surround::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&LOUPE_SURROUND, value));
                }
            }
            Choice::DevelopSurround => {
                if let Some(value) = Surround::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&DEVELOP_SURROUND, value));
                }
            }
            Choice::ProofSurround => {
                if let Some(value) = Surround::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&PROOF_SURROUND, value));
                }
            }
            Choice::GridCells => {
                if let Some(value) = GridCells::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&GRID_CELLS, value));
                }
            }
            Choice::InfoLine { second, index } => {
                if let Some(field) = InfoField::from_id(id) {
                    self.write(cx, |prefs| {
                        let setting = if second { &INFO_TWO } else { &INFO_ONE };
                        prefs.edit(setting)[index] = field;
                    });
                }
            }
            Choice::RemoveFill => {
                if let Some(value) = crate::imaging::retouch::Fill::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&REMOVE_FILL, value));
                }
            }
            Choice::MergeProjection => {
                if let Some(value) = crate::imaging::merge::Projection::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&MERGE_PROJECTION, value));
                }
            }
            Choice::FineDrag => {
                if let Some(value) = crate::develop_defaults::FineDrag::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&SLIDER_FINE, value));
                }
            }
            Choice::ClickZoom => {
                if let Some(value) = crate::develop_defaults::ZoomTarget::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&CLICK_ZOOM, value));
                }
            }
            Choice::SpaceZoom => {
                if let Some(value) = crate::develop_defaults::ZoomTarget::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&SPACE_ZOOM, value));
                }
            }
            Choice::ShadowColor => {
                if let Some(value) = crate::develop_defaults::OverlayColor::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&SHADOW_CLIP_COLOR, value));
                }
            }
            Choice::HighlightColor => {
                if let Some(value) = crate::develop_defaults::OverlayColor::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&HIGHLIGHT_CLIP_COLOR, value));
                }
            }
            Choice::PeakingColor => {
                if let Some(value) = crate::develop_defaults::OverlayColor::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&AID_PEAKING_COLOR, value));
                }
            }
            Choice::Scope => {
                if let Some(value) = crate::view_aids::Scope::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&AID_SCOPE, value));
                }
            }
            Choice::MaskColor => {
                if let Some(value) = crate::develop_defaults::OverlayColor::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&MASK_COLOR, value));
                }
            }
            Choice::CropGuide => {
                if let Some(value) = crate::crop::Guides::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&CROP_GUIDE, value));
                }
            }
            Choice::ComparisonMode => {
                if let Some(value) = crate::before_after::Mode::from_id(id) {
                    self.write(cx, |prefs| prefs.set(&COMPARISON_MODE, value));
                }
            }
            Choice::Advance => {
                if let Some(value) = Advance::from_id(id) {
                    self.write_scoped(cx, |prefs| prefs.set(&AUTO_ADVANCE, value));
                }
            }
            Choice::ReturnOpens => {
                if let Some(value) = OpenPhoto::from_id(id) {
                    self.write_scoped(cx, |prefs| prefs.set(&RETURN_OPENS, value));
                }
            }
            Choice::DoubleClickOpens => {
                if let Some(value) = OpenPhoto::from_id(id) {
                    self.write_scoped(cx, |prefs| prefs.set(&DOUBLE_CLICK_OPENS, value));
                }
            }
            Choice::DefaultSort => {
                if let Some(value) = Sort::from_id(id) {
                    self.write_scoped(cx, |prefs| prefs.set(&DEFAULT_SORT, value));
                }
            }
            Choice::DefaultLibraryView => {
                if let Some(value) = LibraryView::from_id(id) {
                    self.write_scoped(cx, |prefs| prefs.set(&DEFAULT_LIBRARY_VIEW, value));
                }
            }
            Choice::SecondWindowMode => {
                if let Some(mode) = crate::second_window::Mode::parse(id) {
                    self.write(cx, |prefs| prefs.set(&DEFAULT_SECOND_WINDOW_MODE, mode.id().into()));
                }
            }
            Choice::DayBoundary => {
                if let Some(value) = DayBoundary::from_id(id) {
                    self.write_scoped(cx, |prefs| prefs.set(&TIMELINE_DAY_BOUNDARY, value));
                }
            }
            Choice::DeleteConfirmation => {
                if let Some(value) = DeleteConfirmation::from_id(id) {
                    self.write_scoped(cx, |prefs| prefs.set(&DELETE_CONFIRMATION, value));
                }
            }
            Choice::Display => {
                self.owner
                    .update(cx, |app, cx| match id {
                        "profile" => app.choose_display_profile(cx),
                        "srgb" => app.set_display_preference(DisplayPreference::Srgb, cx),
                        _ => app.set_display_preference(DisplayPreference::System, cx),
                    })
                    .ok();
            }
            Choice::EditorHandoff => {
                if let Some(what) = What::from_id(id) {
                    self.edit_handoff(cx, |options| options.what = what);
                }
            }
            Choice::EditorSpace => {
                self.edit_handoff(cx, |options| options.space = ColorSpace::from_id(id))
            }
        }
    }

    fn edit_handoff(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut crate::external::Options),
    ) {
        self.owner
            .update(cx, |app, cx| {
                let mut options = app.edit_in.options;
                edit(&mut options);
                if app.change_preferences(cx, |prefs| prefs.set(&EDIT_OPTIONS, Some(options))) {
                    app.edit_in.options = options;
                }
            })
            .ok();
    }

    fn text_field(
        &mut self,
        key: &'static str,
        label: &'static str,
        current: &str,
        cx: &mut Context<Self>,
    ) -> Entity<TextField> {
        let entry = self.controls.text.entry(key).or_insert_with(|| {
            let field = cx.new(|cx| {
                let mut field = TextField::new(cx).with_label(label).with_placeholder(label);
                field.set_value(current, cx);
                field
            });
            Text {
                field,
                saved: current.into(),
            }
        });
        if entry.saved != current {
            entry.saved = current.into();
            entry
                .field
                .update(cx, |field, cx| field.set_value(current, cx));
        }
        entry.field.clone()
    }

    fn label_fields(&mut self, names: &[String; 5], cx: &mut Context<Self>) -> Div {
        let fields: Vec<_> = LABEL_FIELDS
            .into_iter()
            .zip(names)
            .map(|((key, color), name)| {
                let field = self.text_field(key, color, name, cx);
                self.labelled(color, field, cx)
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(fields)
            .child(self.button(
                "settings-save-label-names",
                "Save label names",
                false,
                |panel, _, cx| panel.save_label_names(cx),
                cx,
            ))
    }

    fn save_label_names(&mut self, cx: &mut Context<Self>) {
        let names = LABEL_FIELDS.map(|(key, _)| {
            self.controls.text[key]
                .field
                .read(cx)
                .text()
                .trim()
                .to_owned()
        });
        if !LABEL_NAMES.accepts(&names) {
            self.status = Some("Enter five distinct, nonempty label names.".into());
            cx.notify();
            return;
        }
        self.write_scoped(cx, |prefs| prefs.set(&LABEL_NAMES, names));
    }

    fn text_entry(
        &mut self,
        def: &'static Definition,
        label: &'static str,
        current: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let field = self.text_field(def.id, label, current, cx);
        let id = def.id;
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .min_w(px(0.))
                    .flex_1()
                    .debug_selector(move || format!("settings-text-{id}"))
                    .on_key_down(cx.listener(
                        move |panel, event: &gpui_pre::KeyDownEvent, window, cx| {
                            if event.keystroke.key == "enter" {
                                panel.save_text(def, cx);
                                window.prevent_default();
                                cx.stop_propagation();
                            }
                        },
                    ))
                    .child(field),
            )
            .child(self.button(
                format!("settings-save-{id}"),
                "Save",
                false,
                move |panel, _, cx| panel.save_text(def, cx),
                cx,
            ))
    }

    fn save_text(&mut self, def: &'static Definition, cx: &mut Context<Self>) {
        let Some(entry) = self.controls.text.get(def.id) else {
            return;
        };
        let value = entry.field.read(cx).text().to_owned();
        if def.id == MAP_TILE_URL.definition.id {
            let value = value.trim();
            if !value.is_empty() && !valid_template(value) {
                self.status = Some("Use an HTTPS tile URL containing {z}, {x}, and {y}.".into());
                cx.notify();
                return;
            }
            if self.write(cx, |prefs| {
                let next = (!value.is_empty() && value != OSM).then(|| value.to_owned());
                if prefs.get(&MAP_TILE_URL) != &next {
                    prefs.set(&MAP_TILE_URL, next);
                    prefs.set(&MAP_ONLINE, false);
                }
            }) {
                self.owner.update(cx, |app, cx| app.map.tiles.reset()).ok();
            }
        } else if def.id == MAP_ATTRIBUTION.definition.id {
            let value = value.trim();
            if value.is_empty() {
                self.status = Some("Enter a credit for the map tile provider.".into());
                cx.notify();
                return;
            }
            self.write(cx, |prefs| {
                prefs.set(
                    &MAP_ATTRIBUTION,
                    (value != OSM_CREDIT).then(|| value.to_owned()),
                )
            });
        }
    }

    fn path_row(
        &self,
        path: Option<&Path>,
        picker: Picker,
        clear: bool,
        cx: &Context<Self>,
    ) -> Div {
        let id = picker.label().to_ascii_lowercase().replace(' ', "-");
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .children(path.map(|path| self.note(path.display().to_string(), cx)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(self.button(
                        format!("settings-{id}"),
                        format!("{}…", picker.label()),
                        false,
                        move |panel, _, cx| panel.choose_path(picker, cx),
                        cx,
                    ))
                    .children(
                        path.map(|path| {
                            self.reveal_button(&format!("settings-reveal-{id}"), path, cx)
                        }),
                    )
                    .when(clear, |row| {
                        row.child(self.button(
                            format!("settings-clear-{id}"),
                            match picker {
                                Picker::Backup => "Use Catalog Folder",
                                Picker::Ffmpeg => "Use System FFmpeg",
                                Picker::Import | Picker::SecondImport => "Use Last Import",
                                Picker::SaveCopyFolder => "Save Beside Original",
                                _ => "Use Default",
                            },
                            false,
                            move |panel, _, cx| panel.clear_path(picker, cx),
                            cx,
                        ))
                    }),
            )
    }

    fn reveal_button(&self, id: &str, path: &Path, cx: &Context<Self>) -> Div {
        let path = path.to_owned();
        self.button(
            id,
            "Reveal",
            false,
            move |panel, _, cx| {
                if let Err(error) = reveal(path.clone()) {
                    panel.status = Some(format!("Couldn’t reveal the path. {error}"));
                    cx.notify();
                }
            },
            cx,
        )
    }

    fn choose_path(&mut self, picker: Picker, cx: &mut Context<Self>) {
        let directories = matches!(picker, Picker::Backup | Picker::Import | Picker::SecondImport | Picker::ExportFolder | Picker::SaveCopyFolder | Picker::EnhanceFolder | Picker::Lensfun);
        let target = self.setting_target(cx);
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: !directories,
            directories,
            multiple: false,
            prompt: Some(picker.label().into()),
        });
        cx.spawn(async move |panel, cx| {
            let Ok(Ok(Some(paths))) = answer.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            panel
                .update(cx, |panel, cx| panel.apply_path(picker, path, target, cx))
                .ok();
        })
        .detach();
    }

    fn apply_path(
        &mut self,
        picker: Picker,
        path: PathBuf,
        target: SettingTarget,
        cx: &mut Context<Self>,
    ) {
        match picker {
            Picker::Catalog if crate::db::Db::check_catalog_name(&path).is_err() => {
                self.status = Some("Choose an existing Laika catalog.".into());
            }
            Picker::Catalog => {
                self.write(cx, |prefs| {
                    prefs.set(&LAUNCH_CATALOG, LaunchCatalog::Specific(path))
                });
            }
            Picker::Backup => {
                self.write_target(target, cx, |prefs| prefs.set(&BACKUP_FOLDER, Some(path)));
            }
            Picker::Import | Picker::SecondImport => {
                let setting = if matches!(picker, Picker::Import) { &IMPORT_DESTINATION } else { &IMPORT_SECOND_FOLDER };
                self.write_target(target, cx, |prefs| prefs.set(setting, Some(path)));
            }
            Picker::Editor | Picker::AddEditor => {
                let Some(editor) = Editor::at(&path) else {
                    self.status =
                        Some("Choose an installed application or executable command.".into());
                    cx.notify();
                    return;
                };
                if matches!(picker, Picker::Editor) {
                    self.owner
                        .update(cx, |app, cx| app.use_editor(&editor.path, cx))
                        .ok();
                } else if self.write(cx, |prefs| {
                    let list = prefs.edit(&EDITORS);
                    if !list.contains(&editor.path) {
                        list.push(editor.path);
                    }
                }) {
                    self.owner
                        .update(cx, |app, _| app.reset_editor_discovery())
                        .ok();
                }
            }
            Picker::EnhanceFolder => {
                self.write_target(target, cx, |prefs| prefs.set(&ENHANCE_FOLDER, Some(path)));
            }
            Picker::ExportFolder | Picker::SaveCopyFolder | Picker::ExportApp | Picker::WatermarkImage => {
                let setting = match picker {
                    Picker::ExportFolder => &EXPORT_FOLDER,
                    Picker::SaveCopyFolder => &SAVE_COPY_FOLDER,
                    Picker::ExportApp => &EXPORT_AFTER_APP,
                    _ => &EXPORT_WATERMARK_IMAGE,
                };
                if matches!(picker, Picker::ExportApp) && !crate::external::launchable(&path) {
                    self.status = Some("Choose an installed application or executable command.".into());
                } else {
                    self.write_target(target, cx, |prefs| prefs.set(setting, Some(path)));
                }
            }
            Picker::ProofProfile => {
                let worker = cx.background_executor().spawn(async move {
                    crate::imaging::proof::describe(&path).map(|_| path)
                });
                cx.spawn(async move |panel, cx| {
                    let path = worker.await;
                    let _ = panel.update(cx, |panel, cx| {
                        if let Some(path) = path {
                            panel.write_target(target, cx, |prefs| prefs.set(&PROOF_DEFAULT_PROFILE, Some(path)));
                        } else {
                            panel.status = Some("Choose a readable RGB, CMYK, or grey output ICC profile.".into());
                            cx.notify();
                        }
                    });
                }).detach();
            }
            Picker::Archive
                if !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("mbtiles")) =>
            {
                self.status = Some("Choose a raster MBTiles archive.".into());
            }
            Picker::Archive => {
                if self.write(cx, |prefs| prefs.set(&MAP_ARCHIVE, Some(path))) {
                    self.owner.update(cx, |app, cx| app.map.tiles.reset()).ok();
                }
            }
            Picker::Ffmpeg => {
                use std::os::unix::fs::PermissionsExt;
                if path.is_absolute() && path.metadata().is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0) {
                    self.write(cx, |prefs| prefs.set(&FFMPEG_BINARY, Some(path)));
                } else {
                    self.status = Some("Choose a local FFmpeg executable.".into());
                }
            }
            Picker::Lensfun if path.is_dir() => {
                self.write(cx, |prefs| prefs.set(&LENSFUN_FOLDER, Some(path)));
            }
            Picker::Lensfun => {
                self.status = Some("Choose an existing folder containing Lensfun profiles.".into());
            }
        }
        cx.notify();
    }

    fn clear_path(&mut self, picker: Picker, cx: &mut Context<Self>) {
        match picker {
            Picker::Backup => {
                self.write_scoped(cx, |prefs| prefs.set(&BACKUP_FOLDER, None));
            }
            Picker::Editor => {
                self.owner
                    .update(cx, |app, cx| app.clear_default_editor(cx))
                    .ok();
            }
            Picker::Import | Picker::SecondImport => {
                let setting = if matches!(picker, Picker::Import) { &IMPORT_DESTINATION } else { &IMPORT_SECOND_FOLDER };
                self.write_scoped(cx, |prefs| prefs.set(setting, None));
            }
            Picker::EnhanceFolder => {
                self.write_scoped(cx, |prefs| prefs.set(&ENHANCE_FOLDER, None));
            }
            Picker::ExportFolder | Picker::SaveCopyFolder | Picker::ExportApp | Picker::WatermarkImage => {
                let setting = match picker {
                    Picker::ExportFolder => &EXPORT_FOLDER,
                    Picker::SaveCopyFolder => &SAVE_COPY_FOLDER,
                    Picker::ExportApp => &EXPORT_AFTER_APP,
                    _ => &EXPORT_WATERMARK_IMAGE,
                };
                self.write_scoped(cx, |prefs| prefs.set(setting, None));
            }
            Picker::ProofProfile => {
                self.write_scoped(cx, |prefs| prefs.set(&PROOF_DEFAULT_PROFILE, None));
            }
            Picker::Ffmpeg => {
                self.write(cx, |prefs| prefs.set(&FFMPEG_BINARY, None));
            }
            Picker::Lensfun => {
                self.write(cx, |prefs| prefs.set(&LENSFUN_FOLDER, None));
            }
            Picker::Archive => {
                if self.write(cx, |prefs| prefs.set(&MAP_ARCHIVE, None)) {
                    self.owner.update(cx, |app, cx| app.map.tiles.reset()).ok();
                }
            }
            _ => {}
        }
    }

    fn editor_list(&self, prefs: &Prefs, cx: &Context<Self>) -> Div {
        let list = prefs.get(&EDITORS);
        div()
            .flex()
            .flex_col()
            .gap(px(theme(cx).spacing.small))
            .children(list.iter().enumerate().map(|(index, path)| {
                let selected = path.clone();
                let remove = path.clone();
                div()
                    .id(ui::id(&format!("settings-editor-list-item-{index}")))
                    .role(gpui_pre::accesskit::Role::ListItem)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(self.note(path.display().to_string(), cx))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(self.button(
                                format!("settings-editor-default-{index}"),
                                "Set as Default",
                                prefs.get(&EDITOR).as_ref() == Some(path),
                                move |panel, _, cx| {
                                    panel
                                        .owner
                                        .update(cx, |app, cx| app.use_editor(&selected, cx))
                                        .ok();
                                },
                                cx,
                            ))
                            .child(self.reveal_button(
                                &format!("settings-editor-reveal-{index}"),
                                path,
                                cx,
                            ))
                            .child(self.button(
                                format!("settings-editor-remove-{index}"),
                                "Remove",
                                false,
                                move |panel, _, cx| {
                                    if panel.write(cx, |prefs| {
                                        let list = prefs.edit(&EDITORS);
                                        list.retain(|path| path != &remove);
                                        if prefs.get(&EDITOR).as_ref() == Some(&remove) {
                                            prefs.set(&EDITOR, None);
                                        }
                                    }) {
                                        panel
                                            .owner
                                            .update(cx, |app, _| app.reset_editor_discovery())
                                            .ok();
                                    }
                                },
                                cx,
                            )),
                    )
            }))
            .child(self.button(
                "settings-editor-add",
                "Add Editor…",
                false,
                |panel, _, cx| panel.choose_path(Picker::AddEditor, cx),
                cx,
            ))
    }
}
