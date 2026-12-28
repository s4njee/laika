//! Desktop menus and command availability for the active Laika window.

use gpui_pre::Context;
#[cfg(target_os = "linux")]
use gpui_pre::{AnyElement, AppContext, Entity, IntoElement, Window};
#[cfg(target_os = "linux")]
use mkit::menu_bar::MenuBar;
use mkit::menu_bar::{MenuBarModel, MenuDefinition, MenuEntry};

use crate::app::{Laika, LibraryView, Module};
use crate::catalog::{Origin, Source};
use crate::{edit_in::EditUsingPreset, external::EditorPreset};
use crate::{region::UiLanguage, strings};
use crate::shortcuts::{self, Command, Group, Keymaps, Platform};

fn entries(group: Group, enabled: impl Fn(Command) -> bool + Copy, native: bool, maps: &Keymaps, language: UiLanguage, editors: &[EditorPreset]) -> Vec<MenuEntry> {
    let platform = Platform::CURRENT;
    let mut rows: Vec<_> = Command::ALL
        .iter()
        .copied()
        .filter(|command| command.group() == group && command.available())
        .map(|command| {
            let shortcut = command.shortcut_for(maps, platform);
            // AppKit must leave photo and editor keys to the focused GPUI control.
            // Show those bindings in the title so they stay visible in the native menu.
            let title = strings::translated(language, command.title());
            let label = match &shortcut {
                Some(keys) if native && !command.native_key_equivalent_for(maps) => {
                    format!("{}    ({keys})", title)
                }
                Some(_) if native && maps.bindings(command).len() > 1 => {
                    let alternatives = maps.bindings(command).iter().skip(1)
                        .map(|key| key.label(platform)).collect::<Vec<_>>().join(" / ");
                    format!("{}    ({alternatives})", title)
                }
                _ => title.into(),
            };
            let row = MenuEntry::Command {
                id: command.id().into(),
                label,
                shortcut,
                disabled: !enabled(command),
                checked: None,
                action: command.menu_action(),
            };
            if command != Command::EditIn {
                return row;
            }
            let mut items: Vec<_> = editors.iter().map(|preset| {
                let shortcut = shortcuts::editor_binding(preset, maps).map(|key| key.label(platform));
                let label = match &shortcut {
                    Some(key) if native => format!("{}    ({key})", preset.name),
                    _ => preset.name.clone(),
                };
                MenuEntry::Command {
                    id: format!("edit-in-preset-{}", preset.id),
                    label,
                    shortcut,
                    disabled: !enabled(command),
                    checked: None,
                    action: Box::new(EditUsingPreset { id: preset.id, from_menu: true }),
                }
            }).collect();
            if !items.is_empty() {
                items.push(MenuEntry::separator());
            }
            items.push(row);
            MenuEntry::submenu("edit-in-menu", strings::translated(language, "Edit In"), items)
                .disabled(!enabled(command))
        })
        .collect();
    for &sub in group.submenus() {
        let items = entries(sub, enabled, native, maps, language, editors);
        let unavailable = !Command::ALL
            .iter()
            .any(|&command| command.group() == sub && command.available() && enabled(command));
        rows.push(MenuEntry::submenu(sub.name(), strings::translated(language, sub.name()), items).disabled(unavailable));
    }
    rows
}

fn model(enabled: impl Fn(Command) -> bool + Copy, native: bool, maps: &Keymaps, language: UiLanguage, editors: &[EditorPreset], actions: &[crate::actions::Workflow], run_actions: bool) -> MenuBarModel {
    MenuBarModel::new(
        Group::TOP_LEVEL
            .iter()
            .copied()
            .filter(|&group| native || group != Group::App)
            .map(|group| {
                let mut items = entries(group, enabled, native, maps, language, editors);
                if group == Group::Photo && !actions.is_empty() {
                    let actions = actions.iter().map(|action| {
                        let shortcut = shortcuts::action_binding(action, maps, editors).map(|key| key.label(Platform::CURRENT));
                        let label = match (&shortcut, native) {
                            (Some(key), true) => format!("{}    ({key})", action.name),
                            _ => action.name.clone(),
                        };
                        MenuEntry::Command {
                            id: format!("run-action-{}", action.id), label, shortcut,
                            disabled: !run_actions, checked: None,
                            action: Box::new(crate::actions::RunMenuAction { id: action.id.clone() }),
                        }
                    }).collect::<Vec<_>>();
                    items.push(MenuEntry::submenu("run-actions-menu", "Run Action", actions).disabled(!run_actions));
                }
                if group == Group::File && !native {
                    items.push(MenuEntry::separator());
                    items.extend(entries(Group::App, enabled, native, maps, language, editors));
                }
                MenuDefinition::new(group.name(), strings::translated(language, group.name())).items(items)
            }),
    )
}

#[cfg(target_os = "macos")]
pub(crate) fn native_menus(cx: &gpui_pre::App) -> Vec<gpui_pre::Menu> {
    // GPUI validates each typed invocation against the active window's action listeners.
    model(|_| true, true, shortcuts::active(cx), strings::language(cx), shortcuts::editor_presets(cx), shortcuts::actions(cx), true).to_gpui_menus()
}

#[cfg(target_os = "linux")]
#[derive(Default)]
pub(crate) struct InWindowMenus {
    bar: Option<Entity<MenuBar>>,
    enabled: Vec<Command>,
    shortcuts_revision: u64,
    language: Option<UiLanguage>,
    run_actions: bool,
}

impl Laika {
    pub(crate) fn enabled_commands(&self, cx: &Context<Self>) -> Vec<Command> {
        let modal = self.activity.visible() || self.diagnostics_dialog().is_some() || self.import_dialog.is_some()
            || self.sync_dialog.is_some()
            || self.export_dialog.is_some()
            || self.history_dialog.is_some()
            || self.smart_editor.is_some()
            || self.catalog_dialog.is_some()
            || self.reject_dialog.is_some()
            || self.edit_in.dialog.is_some()
            || self.preset_dialog.is_some()
            || self.lightroom_dialog.is_some()
            || self.xmp_review_dialog.is_some()
            || self.help_dialog.is_some() || self.actions.editor.is_some()
            || self.command_tools.sheet_open();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let modal = modal || self.update_dialog().is_some() || self.catalog_transfer_dialog.is_some()
            || self.watch_review_dialog().is_some() || self.publish_dialog.is_some() || self.tether.setup.is_some();
        #[cfg(all(not(target_family = "wasm"), not(target_os = "macos")))]
        let modal = modal || self.save_copy_options.is_some();
        #[cfg(not(target_family = "wasm"))]
        let modal = modal || self.print_dialog.is_some() || self.slideshow_dialog.is_some();
        let album = self.module == Module::Album;
        let photo = (self.catalog.contains(self.selected) && (!album || self.album_photo_selected()))
            .then(|| self.photo());
        let has_photo = photo.is_some();
        let file = photo.is_some_and(|photo| matches!(photo.origin, Origin::File { .. }));
        let develops = has_photo && self.module == Module::Develop;
        let library = self.module == Module::Library;
        let timeline = library && self.library_view == LibraryView::Timeline && !self.visible_order().is_empty();
        let review = library && self.library_view.is_review();
        let comparing = self.in_compare() && self.review.compare.is_some();
        let several = self.selection.len() > 1;
        let curve = develops.then(|| self.curve.editor.read(cx));
        let selected_point = curve.and_then(|curve| curve.selected_point());
        let import = self.import_dialog.is_some();
        let sample = self.sample_session.is_some();
        #[cfg(not(target_family = "wasm"))]
        let slideshow = self.can_play_slideshow();
        #[cfg(target_family = "wasm")]
        let slideshow = false;

        Command::ALL.iter().copied().filter(|&command| {
            use Command::*;
            if !command.available() {
                return false;
            }
            if modal {
                return match command {
                    StartImport => import && !self.importing,
                    CancelImport | OpenCommandPalette => import,
                    Quit | MinimizeWindow | ToggleFullScreen => true,
                    _ => false,
                };
            }
            match command {
                OpenFiles | OpenCatalogs | ImportLightroomCatalog | ImportLightroomLibrary | OpenPreferences | UserGuide
                | CheckForUpdates | UpdateSettings | SaveDiagnostics | ToggleFullScreen
                | MinimizeWindow | ZoomWindow | FocusMenus | OpenCommandPalette | ShowShortcutSheet | Quit => true,
                Import | ImportApplePhotos => !sample,
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                OpenTether => self.can_tether(),
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                OpenTether => false,
                ImportCatalogPackage => self.db.is_some() && !sample && !self.importing,
                ExportCatalogPackage => self.db.is_some() && !sample && !self.importing
                    && !self.catalog.photos().is_empty(),
                SyncApplePhotos => self.catalog.follows.is_some() && !self.photos_sync.reading,
                BackUpCatalog => self.db.is_some() && !sample,
                RestoreFromBackup => !sample,
                StartImport | CancelImport => false,
                Export | ExportWithPrevious => has_photo && self.export_run.is_none(),
                PrintPhotos => has_photo && !album && photo.is_some_and(|photo| photo.exif.video.is_none()),
                PlaySlideshow => slideshow,
                SecondWindow => !self.safe_mode,
                ManageActions => !self.safe_mode,
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                CullMode => self.can_cull(),
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                CullMode => false,
                CullKeeper | CullFocus => false,
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                PublishSource => self.can_publish_source(),
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                PublishSource => false,
                #[cfg(not(target_family = "wasm"))]
                SaveCopy => self.can_save_copy(),
                #[cfg(target_family = "wasm")]
                SaveCopy => false,
                EditIn | RotateLeft | RotateRight | FlipHorizontal | FlipVertical => has_photo,
                GroupStack => self.stack_view() && several,
                ToggleStack => self.stack_view() && self.catalog.stacks.containing(self.selected).is_some(),
                AutoStack => self.stack_view() && has_photo,
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                Enhance => !sample && self.can_enhance(),
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                Enhance => false,
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                MergePhotos | MergeHdr => !sample && self.can_merge(),
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                MergePhotos | MergeHdr => false,
                RemoveBackground => !album && photo.is_some_and(|photo| photo.exif.video.is_none()),
                Undo => self.can_undo(),
                Redo => self.can_redo(),
                #[cfg(not(target_family = "wasm"))]
                CopyPhoto => self.can_copy_photo(),
                #[cfg(not(target_family = "wasm"))]
                PastePhoto => self.can_paste_photo(),
                #[cfg(target_family = "wasm")]
                CopyPhoto | PastePhoto => false,
                NewSnapshot => has_photo,
                Deselect | MatchExposures | SyncSettings => has_photo && several,
                PasteSettings => has_photo && self.clipboard.is_some(),
                PasteFromPrevious => has_photo && self.previous_photo_id().is_some(),
                OpenSelected => self.crop_tool.is_some() || has_photo && library,
                ShowInFiles => file && !self.is_missing(self.selected),
                LocateOriginal => file && self.is_missing(self.selected),
                SaveMetadata | ReadMetadata => file || several,
                ReviewXmp => file,
                EditCaptureTime => has_photo,
                DeleteRejected => self.has_rejected_in_source(),
                CycleCropGuides => develops && (self.crop_tool.is_some() || self.masking.on),
                LockCropAspect | SwapCropAspect | ResetCrop | ApplyCrop => develops && self.crop_tool.is_some(),
                ToggleMaskOverlay => develops && self.masking.on,
                CreateProofCopy => develops && self.proof.on && self.proof_setup().is_some(),
                FitZoom | FillZoom | ActualSizeZoom | TripleZoom => develops,
                BuildSmartPreviews | DiscardSmartPreviews => file || several,
                ToggleGamutWarning => develops && self.proof.on,
                ToggleBefore | ToggleCropTool | ToggleAnnotate | ToggleWhitePicker | ToggleReferenceView
                | ToggleSpotRemoval | ToggleRemove | ToggleEyeCorrection | VisualizeSpots
                | ToggleSoftProofing | ToggleMasking | ToggleClipping | ToggleCurveTarget
                | NewPreset => develops,
                NudgeLeft | NudgeRight | NudgeUp | NudgeDown | FineLeft | FineRight | FineUp
                | FineDown => selected_point.is_some(),
                DeletePoint => selected_point.is_some_and(|i| i > 0 && i + 1 < curve.unwrap().points().len()),
                ShowLibrary | ShowDevelop | ShowAlbum => true,
                ToggleWorkspaceSides | ToggleWorkspaceAll | ToggleWorkspaceTop | ToggleWorkspaceFilmstrip
                | ToggleWorkspaceLeft | ToggleWorkspaceRight => (album || has_photo) && (!library || self.library_view != LibraryView::Gallery),
                ToggleWorkspaceSolo => develops,
                ShowWorkspaceSections => (album || has_photo) && self.workspace.has_hidden(self.module),
                ShowMap => crate::map::SUPPORTED,
                ShowGallery | ShowTimeline | ShowLoupe | ShowCompare | ShowSurvey => has_photo,
                NewCollection | NewSmartCollection | NewCollectionSet => library,
                NewAlbum => library && has_photo,
                FocusNextAlbumControl | FocusPreviousAlbumControl => album,
                PlaceAlbumPhotos => self.can_arrange_album() && self.album_has_unplaced_selection(),
                MoveAlbumEarlier | MoveAlbumLater => self.can_arrange_album() && self.album_has_placed_selection(),
                ExportAlbum => {
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    { self.can_export_album() }
                    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                    { false }
                }
                UnplaceAlbumPhotos | AlbumSpanNarrower | AlbumSpanWider | AlbumSpanShorter | AlbumSpanTaller =>
                    self.can_arrange_album() && self.album_has_placed_selection(),
                RemoveFromAlbum => self.can_arrange_album() && has_photo,
                ToggleFilters | ClearFilters | LockFilters => library && has_photo,
                IncludeSubfolders => library && matches!(self.source, Source::Folder(_)),
                RemoveFromCollection => !album && has_photo && matches!(&self.source, Source::Collection(id)
                    if self.catalog.collection(id).is_some_and(|collection| collection.takes_photos())),
                OtherPane | CompareSwap | CompareSelect => comparing,
                TimelineNewest | TimelineOldest | TimelineMonthUp | TimelineMonthDown | TimelineYearUp | TimelineYearDown => timeline,
                RemoveFromSurvey => library && self.library_view == LibraryView::Survey && several,
                ToggleZoom => develops || self.review.preview.is_some()
                    || (review && self.library_view != LibraryView::Survey),
                CycleInfo | CycleLights => review || self.review.preview.is_some(),
                ExitGallery => self.album_gesture_active() || self.painting_keywords() || self.picker.on || self.masking.on || self.crop_tool.is_some() || self.retouch.mode().is_some()
                    || self.review.preview.is_some() || self.review.lights != crate::review::Lights::On
                    || (library && self.library_view != LibraryView::Grid),
                Find | SelectAll | ExtendPrevious | ExtendNext | CreateVirtualCopy | TogglePick
                | Unpick | Reject | Rate0 | Rate1 | Rate2 | Rate3 | Rate4 | Rate5 | LabelRed
                | LabelYellow | LabelGreen | LabelBlue | LabelPurple | AutoTone | AutoWhiteBalance
                | ResetSettings | CopySettings | ToggleAutoSync | ToggleQuickCollection | UpdateMasks | RetryFailedMasks
                | PreviousPhoto | NextPhoto | PhotoAbove | PhotoBelow | FullScreenPreview
                | LargerPhotos | SmallerPhotos => has_photo,
            }
        }).collect()
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn render_menu_bar(
        &mut self,
        enabled: &[Command],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let revision = shortcuts::revision(cx);
        let language = strings::language(cx);
        let run_actions = enabled.contains(&Command::ManageActions) && self.action_available(cx);
        let state = &mut self.menus;
        let needs_model = state.bar.is_none() || state.enabled != enabled || state.shortcuts_revision != revision
            || state.language != Some(language) || state.run_actions != run_actions;
        if needs_model {
            let items = model(|command| enabled.contains(&command), false, shortcuts::active(cx), language,
                self.prefs.get(&crate::settings::EDITOR_PRESETS), &self.prefs.get(&crate::settings::ACTIONS).entries, run_actions);
            state.enabled = enabled.to_vec();
            state.shortcuts_revision = revision;
            state.language = Some(language);
            state.run_actions = run_actions;
            match &state.bar {
                Some(bar) => bar.update(cx, |bar, cx| bar.set_model(items, cx)),
                None => state.bar = Some(cx.new(|cx| MenuBar::new(items, cx).overlay())),
            }
        }
        state.bar.as_ref().expect("menu bar initialized").clone().into_any_element()
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn focus_menu_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bar) = &self.menus.bar {
            bar.update(cx, |bar, cx| bar.open_first(window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn the_desktop_menu_covers_every_command_on_this_platform() {
        fn collect<'a>(entries: &'a [MenuEntry], ids: &mut HashSet<&'a str>) {
            for item in entries {
                match item {
                    MenuEntry::Command { id, disabled, .. } => {
                        assert!(ids.insert(id), "{id} appears twice");
                        assert_eq!(*disabled, id != Command::OpenFiles.id());
                    }
                    MenuEntry::Submenu { items, .. } => collect(items, ids),
                    MenuEntry::Separator => {}
                }
            }
        }
        let model = model(
            |command| command == Command::OpenFiles,
            cfg!(target_os = "macos"),
            &Keymaps::default(),
            UiLanguage::Us,
            &[],
            &[],
            false,
        );
        let mut ids = HashSet::new();
        for menu in &model.menus {
            collect(&menu.items, &mut ids);
        }
        let expected = Command::ALL
            .iter()
            .filter(|command| command.available())
            .map(|command| command.id())
            .collect();
        assert_eq!(ids, expected);
    }
}
