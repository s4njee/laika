//! Navigation and layout for Laika's non-modal Settings window.

use std::{collections::HashMap, path::PathBuf, time::Duration};

use gpui_pre::{
    AppContext, Context, Div, Entity, FocusHandle, Focusable, FontWeight, HighlightStyle,
    IntoElement, ScrollHandle, StyledText, Subscription, Task, WeakEntity, Window, WindowBounds,
    WindowHandle, div, point, prelude::*, px,
};
use mkit::{
    button::{Button, Size, Variant},
    search_field::{SearchChanged, SearchField},
};

use super::{CONTEXT, CloseSettings, FindSettings, controls::Controls};
use crate::{
    app::Laika,
    save::BackupSchedule,
    settings::{
        AUTO_WRITE_XMP, Apply, BACKUP_FOLDER, BACKUP_SCHEDULE, CatalogSettings, DEVELOP_HINTS, Definition, Prefs,
        REGISTRY, SETTINGS_WINDOW, Scope, Section, UPDATE_AUTOMATIC, WindowState, reset,
    },
    ui::{self, palette, theme},
};

#[path = "transfer.rs"]
mod transfer_ui;
#[path = "develop_defaults.rs"]
mod develop_defaults_ui;
#[path = "keyboard.rs"]
mod keyboard_ui;
#[path = "editors.rs"]
mod editor_ui;
#[path = "storage.rs"]
mod storage_ui;
#[path = "advanced.rs"]
mod advanced_ui;

pub(crate) struct Panel {
    pub(super) owner: WeakEntity<Laika>,
    pub(super) origin: WindowHandle<Laika>,
    pub(super) controls: Controls,
    pub(super) subscriptions: Vec<Subscription>,
    pub(super) status: Option<String>,
    pub(super) cache_busy: bool,
    pub(super) disk_usage: Option<u64>,
    smart_usage: Option<u64>,
    section: Section,
    root_focus: FocusHandle,
    search: Entity<SearchField>,
    query: String,
    scroll: ScrollHandle,
    row_focus: HashMap<&'static str, FocusHandle>,
    destination: Option<&'static str>,
    window_state: WindowState,
    saving_size: Option<Task<()>>,
    control_target: Option<SettingTarget>,
    changed_only: bool,
    confirmation: Option<Confirmation>,
    transfer: Option<transfer_ui::View>,
    transfer_busy: bool,
    pub(super) privacy_clear_busy: bool,
    keyboard: keyboard_ui::Editor,
    develop_defaults: develop_defaults_ui::Editor,
    editor_draft: Option<editor_ui::Draft>,
    storage: storage_ui::View,
}

enum Confirmation {
    Reset {
        title: String,
        target: SettingTarget,
        changes: Vec<reset::Change>,
        saved: bool,
    },
    KeepGpuOff,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingTarget {
    App,
    Catalog(u64),
}

pub(super) struct Snapshot {
    pub prefs: Prefs,
    pub schedule: BackupSchedule,
    pub backup_location: PathBuf,
    pub catalog_open: bool,
    pub auto_xmp: bool,
    pub checking: bool,
    pub update_message: String,
    pub update_offer: bool,
    pub map_online: bool,
    pub release_cached: bool,
    pub network: crate::network::Network,
    pub allow_profile: bool,
    pub choosing_profile: bool,
    pub display_status: String,
    pub display_note: Option<&'static str>,
    catalog_name: String,
    overrides: CatalogSettings,
    pub(super) safe_mode: bool,
    pub(super) monitors: Vec<crate::display::MonitorStatus>,
}

impl Snapshot {
    fn new(app: &Laika, catalog: bool) -> Self {
        let mut prefs = if catalog {
            app.catalog.settings.resolve(&app.prefs)
        } else {
            app.prefs.clone()
        };
        prefs.set(&UPDATE_AUTOMATIC, app.automatic_updates());
        let (allow_profile, choosing_profile, display_status, display_note) =
            app.display_settings_status();
        Self {
            schedule: prefs
                .value(&BACKUP_SCHEDULE)
                .unwrap_or(BackupSchedule::Weekly),
            backup_location: crate::save::backup_location(
                &app.catalog_path,
                prefs.get(&BACKUP_FOLDER).as_deref(),
            ),
            catalog_open: app.db.is_some(),
            auto_xmp: prefs.value(&AUTO_WRITE_XMP).unwrap_or(false),
            prefs,
            checking: app.update_check_running(),
            update_message: app.update_check_summary(),
            update_offer: app.update_offer(),
            map_online: app.map_tile_consent(),
            release_cached: app.has_release_cache(),
            network: app.network.clone(),
            allow_profile,
            choosing_profile,
            display_status,
            display_note,
            catalog_name: app.catalog.name.clone(),
            overrides: app.catalog.settings.clone(),
            safe_mode: app.safe_mode,
            monitors: app.monitor_status().to_vec(),
        }
    }
}

impl Panel {
    fn section_help(&self, section: Section, cx: &Context<Self>) -> Div {
        let id = format!("settings-help-{}", section.id());
        div().debug_selector({ let id = id.clone(); move || id.clone() }).child(
            Button::new("?").id(ui::id(&id)).size(Size::Small).variant(Variant::Ghost)
                .aria_label(format!("{} help", section.label()))
                .on_click(cx.listener(move |panel, _, _, cx| {
                    let _ = panel.origin.update(cx, |app, window, cx| {
                        window.activate_window();
                        app.open_help(Some(&format!("settings/{}", section.id())), cx);
                    });
                })),
        )
    }

    fn models_content(&self, cx: &Context<Self>) -> Div {
        use crate::{imaging::models::Model, storage::Store};

        let folder = Store::Models.app_dir();
        div().flex().flex_col().gap(px(12.0))
            .child(div().flex().items_center().gap(px(8.0)).child("Models")
                .child(self.section_help(Section::Models, cx)))
            .child(self.note("Laika asks before downloading a model. Installed models work offline.", cx))
            .children(Model::ALL.into_iter().map(|model| {
                let exists = model.path(&folder).is_file();
                let size = model.bytes() as f64 / 1_000_000.0;
                let status = if model.installed(&folder) { "Installed" } else { "Download needed" };
                div().flex().flex_col().gap(px(4.0))
                    .child(model.label())
                    .child(self.note(format!("{} · {size:.2} MB · {status}", model.license()), cx))
                    .when(exists, |row| row.child(self.button(
                        format!("settings-delete-model-{}", model.label()), "Delete Model", false,
                        move |panel, _, cx| {
                            panel.status = Some(match model.delete() {
                                Ok(()) => format!("Deleted {}.", model.label()),
                                Err(error) => error,
                            });
                            cx.notify();
                        }, cx,
                    )))
            }))
    }

    pub(super) fn new(
        owner: WeakEntity<Laika>,
        origin: WindowHandle<Laika>,
        prefs: Prefs,
        destination: Option<(&'static Definition, Section)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stored = prefs.value(&SETTINGS_WINDOW);
        let section = destination.map_or(stored.section, |(_, section)| section);
        let search = cx.new(|_| SearchField::new("Search Settings").placeholder("Search settings"));
        let search_change = cx.subscribe(&search, |panel, _, event: &SearchChanged, cx| {
            panel.query.clone_from(&event.query);
            panel.destination = None;
            panel.scroll.set_offset(point(px(0.0), px(0.0)));
            cx.notify();
        });
        let mut subscriptions = vec![search_change];
        if let Some(owner) = owner.upgrade() {
            subscriptions.push(cx.observe(&owner, |_, _, cx| cx.notify()));
        }
        subscriptions.push(cx.observe_window_appearance(window, |panel, window, cx| {
            panel.sync_appearance(window, cx);
        }));
        subscriptions.push(cx.observe_window_bounds(window, |panel, window, cx| {
            panel.remember_size(window, cx);
        }));
        let handle = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            handle
                .update(cx, |panel, cx| panel.save_state(window, cx))
                .ok();
            true
        });
        let mut panel = Self {
            owner,
            origin,
            subscriptions,
            section,
            root_focus: cx.focus_handle().tab_stop(false),
            search,
            controls: Controls::default(),
            query: String::new(),
            scroll: ScrollHandle::new(),
            row_focus: HashMap::new(),
            destination: destination.map(|(setting, _)| setting.id),
            window_state: stored,
            saving_size: None,
            control_target: None,
            changed_only: false,
            confirmation: None,
            transfer: None,
            transfer_busy: false,
            privacy_clear_busy: false,
            keyboard: keyboard_ui::Editor::default(),
            develop_defaults: develop_defaults_ui::Editor::default(),
            editor_draft: None,
            storage: storage_ui::View::default(),
            status: None,
            cache_busy: false,
            disk_usage: None,
            smart_usage: None,
        };
        panel.sync_appearance_from(&prefs, window, cx);
        if let Some((destination, _)) = destination {
            panel.focus_row(destination.id, window, cx);
        } else {
            window.focus(&panel.root_focus, cx);
        }
        if section == Section::Performance {
            panel.refresh_cache(false, cx);
            panel.refresh_gpu_choices(cx);
        }
        if section == Section::Storage {
            panel.refresh_storage(cx);
        }
        if destination.is_none() {
            cx.on_next_frame(window, |panel, window, cx| panel.focus_search(window, cx));
        }
        panel
    }

    fn sync_appearance_from(&self, prefs: &Prefs, window: &mut Window, cx: &mut Context<Self>) {
        let rem = px(16.0 * ui::scale_factor(prefs.value(&crate::settings::UI_SCALE)));
        if window.rem_size() != rem {
            window.set_rem_size(rem);
            cx.notify();
        }
    }

    pub(super) fn sync_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(app) = self.owner.upgrade() {
            let prefs = app.read(cx).prefs.clone();
            self.sync_appearance_from(&prefs, window, cx);
        }
    }

    pub(super) fn go_to(
        &mut self,
        definition: &'static Definition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go_to_section(definition, definition.section, window, cx);
    }

    pub(super) fn go_to_section(
        &mut self,
        definition: &'static Definition,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.changed_only = false;
        self.select_section(section, window, cx);
        self.destination = Some(definition.id);
        self.focus_row(definition.id, window, cx);
        cx.notify();
    }

    fn focus_row(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self
            .row_focus
            .entry(id)
            .or_insert_with(|| cx.focus_handle().tab_stop(false))
            .clone();
        window.focus(&focus, cx);
    }

    fn select_section(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        self.section = section;
        self.destination = None;
        self.status = None;
        self.query.clear();
        self.search.update(cx, |field, cx| field.set_query("", cx));
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        if section == Section::Performance {
            if self.disk_usage.is_none() {
                self.refresh_cache(false, cx);
            }
            self.refresh_gpu_choices(cx);
        }
        if section == Section::Storage {
            self.refresh_storage(cx);
        }
        let view = cx.weak_entity();
        // Opening a different section can originate in a main-window action.
        window.on_next_frame(move |window, cx| {
            view.update(cx, |panel, cx| panel.save_state(window, cx))
                .ok();
        });
        cx.notify();
    }

    fn remember_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(window.window_bounds(), WindowBounds::Windowed(_)) {
            return;
        }
        let job = cx.background_executor().timer(Duration::from_millis(350));
        self.saving_size = Some(cx.spawn_in(window, async move |panel, cx| {
            job.await;
            panel
                .update_in(cx, |panel, window, cx| panel.save_state(window, cx))
                .ok();
        }));
    }

    fn save_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut state = self.window_state;
        state.section = self.section;
        if let WindowBounds::Windowed(bounds) = window.window_bounds() {
            state = WindowState::new(
                f32::from(bounds.size.width).round() as u32,
                f32::from(bounds.size.height).round() as u32,
                state.section,
            );
        }
        if state != self.window_state && self.write(cx, |prefs| prefs.set(&SETTINGS_WINDOW, state))
        {
            self.window_state = state;
        }
    }

    fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.search.read(cx).focus_handle(cx), cx);
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirmation.take().is_some() || self.transfer.take().is_some() {
            cx.on_next_frame(window, |panel, window, cx| panel.focus_search(window, cx));
            cx.notify();
            return;
        }
        self.save_state(window, cx);
        window.remove_window();
        let origin = self.origin;
        cx.defer(move |cx| {
            origin
                .update(cx, |_, window, _| window.activate_window())
                .ok();
        });
    }

    pub(super) fn write(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Prefs)) -> bool {
        self.write_target(SettingTarget::App, cx, edit)
    }

    pub(super) fn editing_catalog(&self) -> bool {
        self.section == Section::ThisCatalog
    }

    pub(super) fn setting_target(&self, cx: &Context<Self>) -> SettingTarget {
        if self.editing_catalog()
            && let Some(owner) = self.owner.upgrade()
        {
            return SettingTarget::Catalog(owner.read(cx).generation);
        }
        SettingTarget::App
    }

    pub(super) fn write_scoped(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Prefs),
    ) -> bool {
        self.write_target(self.setting_target(cx), cx, edit)
    }

    pub(super) fn write_target(
        &mut self,
        target: SettingTarget,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Prefs),
    ) -> bool {
        let saved = self
            .owner
            .update(cx, |app, cx| match target {
                SettingTarget::App => Some(app.change_preferences(cx, edit)),
                SettingTarget::Catalog(generation) if generation == app.generation => {
                    Some(app.change_catalog_preferences(cx, edit))
                }
                SettingTarget::Catalog(_) => None,
            })
            .unwrap_or(Some(false));
        self.status = match saved {
            Some(true) => None,
            Some(false) => Some("Couldn’t save this setting.".into()),
            None => Some("The catalog changed. Choose the folder again.".into()),
        };
        cx.notify();
        saved == Some(true)
    }

    fn reset_settings(
        &mut self,
        target: SettingTarget,
        title: &str,
        definitions: Vec<&'static Definition>,
        saved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let app = owner.read(cx);
        let changes = match target {
            SettingTarget::Catalog(_) => {
                Ok(app.catalog.settings.reset_changes(&app.prefs, &definitions))
            }
            SettingTarget::App => app.app_reset_changes(&definitions, saved),
        };
        let changes = match changes {
            Ok(changes) if !changes.is_empty() => changes,
            Ok(_) => {
                self.status = Some("These settings already use defaults.".into());
                cx.notify();
                return;
            }
            Err(error) => {
                self.status = Some(format!("Couldn’t read saved settings. {error}"));
                cx.notify();
                return;
            }
        };
        self.show_confirmation(
            Confirmation::Reset {
                title: title.into(),
                target,
                changes,
                saved,
            },
            window,
            cx,
        );
    }

    fn show_confirmation(
        &mut self,
        confirmation: Confirmation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.status = None;
        self.confirmation = Some(confirmation);
        window.focus(&self.root_focus, cx);
        cx.notify();
    }

    fn confirm_settings_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirmation) = self.confirmation.take() else {
            return;
        };
        let message = match &confirmation {
            Confirmation::Reset { saved: true, .. } => {
                "Saved settings reset. Reopen Laika to use them."
            }
            Confirmation::Reset { .. } => "Settings reset.",
            Confirmation::KeepGpuOff => "GPU acceleration will stay off on the next launch.",
        };
        let result = self.owner.update(cx, |app, cx| match confirmation {
            Confirmation::Reset {
                target: SettingTarget::Catalog(generation),
                changes,
                ..
            } if generation == app.generation => app
                .reset_catalog_preferences(&changes, cx)
                .then_some(())
                .ok_or_else(|| {
                    std::io::Error::other("The catalog settings changed or could not be saved.")
                }),
            Confirmation::Reset {
                target: SettingTarget::Catalog(_),
                ..
            } => Err(std::io::Error::other(
                "The catalog switched while the confirmation was open.",
            )),
            Confirmation::Reset { changes, saved, .. } => {
                app.reset_app_preferences(&changes, saved, cx)
            }
            Confirmation::KeepGpuOff => app.keep_gpu_off(cx),
        });
        self.status = Some(match result {
            Ok(Ok(())) => message.into(),
            Ok(Err(error)) => format!("Couldn’t save the change. {error}"),
            Err(_) => "Couldn’t save the change. The main window closed.".into(),
        });
        self.controls.reset_text();
        // The search field is rendered again once the preview closes.
        cx.on_next_frame(window, |panel, window, cx| panel.focus_search(window, cx));
        cx.notify();
    }

    fn render_confirmation(
        &self,
        confirmation: &Confirmation,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let (title, button, changes) = match confirmation {
            Confirmation::Reset { title, changes, .. } => {
                (title.as_str(), "Reset", changes.as_slice())
            }
            Confirmation::KeepGpuOff => ("Keep GPU acceleration off?", "Keep Off", &[][..]),
        };
        div()
            .id("settings-confirmation")
            .debug_selector(|| "settings-confirmation".into())
            .key_context(CONTEXT)
            .track_focus(&self.root_focus)
            .on_action(cx.listener(|panel, _: &CloseSettings, window, cx| panel.close(window, cx)))
            .size_full()
            .bg(p.background)
            .text_color(p.text)
            .p(px(t.spacing.large))
            .gap(px(t.spacing.medium))
            .flex()
            .flex_col()
            .child(
                div()
                    .id("settings-confirmation-title")
                    .role(gpui_pre::accesskit::Role::Heading)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(t.typography.heading))
                    .child(title.to_owned()),
            )
            .child(
                div()
                    .id("settings-confirmation-list")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .overflow_x_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(t.spacing.small))
                    .when(changes.is_empty(), |body| {
                        body.child("GPU acceleration will stay off when Laika starts normally.")
                    })
                    .children(changes.iter().map(|change| {
                        let id = change.definition.id;
                        div()
                            .debug_selector(move || format!("settings-reset-change-{id}"))
                            .flex_none()
                            .p(px(t.spacing.small))
                            .rounded(px(t.radii.small))
                            .bg(p.surface)
                            .child(change.description())
                    })),
            )
            .child(
                div()
                    .flex()
                    .gap(px(t.spacing.small))
                    .justify_end()
                    .child(self.button(
                        "settings-confirmation-cancel",
                        "Cancel",
                        false,
                        |panel, window, cx| panel.close(window, cx),
                        cx,
                    ))
                    .child(self.button(
                        "settings-confirmation-apply",
                        button,
                        false,
                        |panel, window, cx| panel.confirm_settings_change(window, cx),
                        cx,
                    )),
            )
    }

    fn reset_section(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        let definitions = REGISTRY
            .iter()
            .copied()
            .filter(|def| {
                reset::visible(def)
                    && if section == Section::ThisCatalog {
                        def.scope == Scope::Catalog
                    } else {
                        def.section == section
                    }
            })
            .collect();
        self.reset_settings(
            self.setting_target(cx),
            "Reset section settings?",
            definitions,
            false,
            window,
            cx,
        );
    }

    fn reset_all(&mut self, saved: bool, window: &mut Window, cx: &mut Context<Self>) {
        let title = if saved {
            "Reset skipped settings?"
        } else {
            "Reset all app settings?"
        };
        let definitions = REGISTRY
            .iter()
            .copied()
            .filter(|def| {
                reset::visible(def) || (saved && def.id == crate::settings::CATALOG.definition.id)
            })
            .collect();
        self.reset_settings(SettingTarget::App, title, definitions, saved, window, cx);
    }

    pub(super) fn refresh_cache(&mut self, purge: bool, cx: &mut Context<Self>) {
        if self.cache_busy {
            return;
        }
        self.cache_busy = true;
        let proxies = crate::smart_preview::Proxies::current();
        let work = cx.background_executor().spawn(async move {
            (
                crate::thumbs::disk::maintain(purge),
                proxies.map(|proxies| proxies.total_size()),
            )
        });
        cx.spawn(async move |panel, cx| {
            let (disk, smart) = work.await;
            panel
                .update(cx, |panel, cx| {
                    panel.cache_busy = false;
                    panel.smart_usage = smart;
                    match disk {
                        Ok(bytes) => {
                            panel.disk_usage = Some(bytes);
                            if purge {
                                panel
                                    .owner
                                    .update(cx, |app, cx| app.clear_memory_thumbnails(cx))
                                    .ok();
                            }
                        }
                        Err(error) => {
                            panel.status =
                                Some(format!("Couldn’t update the thumbnail cache. {error}"))
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn button(
        &self,
        id: impl Into<String>,
        label: impl Into<String>,
        disabled: bool,
        click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Div {
        let id = id.into();
        div()
            .flex_none()
            .debug_selector({
                let id = id.clone();
                move || id.clone()
            })
            .child(
                Button::new(label)
                    .id(ui::id(&id))
                    .variant(Variant::Outline)
                    .size(Size::Small)
                    .disabled(disabled)
                    .on_click(cx.listener(move |panel, _, window, cx| click(panel, window, cx))),
            )
    }
}

impl gpui_pre::Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(dialog) = &self.keyboard.dialog {
            return self.render_keyboard_dialog(dialog, cx).into_any_element();
        }
        if let Some(view) = &self.transfer {
            return self.render_transfer(view, cx).into_any_element();
        }
        if let Some(confirmation) = &self.confirmation {
            return self
                .render_confirmation(confirmation, cx)
                .into_any_element();
        }
        let Some(owner) = self.owner.upgrade() else {
            return div().into_any_element();
        };
        let catalog_view = self.editing_catalog();
        let target = self.setting_target(cx);
        if self.control_target != Some(target) {
            self.controls.reset_text();
            self.control_target = Some(target);
        }
        let state = Snapshot::new(owner.read(cx), catalog_view);
        if self.section == Section::Storage && self.storage.generation != Some(owner.read(cx).generation) {
            self.refresh_storage(cx);
        }
        self.sync_appearance_from(&state.prefs, window, cx);
        let p = palette(cx);
        let t = theme(cx);
        let terms: Vec<_> = self
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let searching = !terms.is_empty();
        let keyboard = self.section == Section::Keyboard;
        let mut content = if keyboard { self.keyboard_content(cx) } else { Vec::new() };
        let mut experiments = Vec::new();
        if keyboard && !state.prefs.get(&crate::settings::EDITOR_PRESETS).is_empty() {
            content.insert(1, self.editor_shortcuts(&state.prefs, cx).into_any_element());
        }
        if !keyboard && !catalog_view && !self.changed_only
            && (self.section == Section::Storage || (searching && terms.iter().all(|term| "storage disk usage overview".contains(term))))
        {
            if self.storage.generation.is_none() {
                self.refresh_storage(cx);
            }
            content.push(self.storage_overview(cx).into_any_element());
        }
        if self.section == Section::General && !searching && !self.changed_only {
            content.push(self.transfer_controls(&state, cx).into_any_element());
        }
        if self.section == Section::Models && !searching && !self.changed_only {
            content.push(self.models_content(cx).into_any_element());
        }
        for section in Section::VISIBLE {
            if keyboard || section == Section::Keyboard
                || catalog_view != (section == Section::ThisCatalog)
                || (!searching && !self.changed_only && section != self.section)
            {
                continue;
            }
            let entries: Vec<_> = REGISTRY
                .iter()
                .copied()
                .filter(|definition| {
                    let belongs = if catalog_view {
                        definition.scope == Scope::Catalog
                    } else {
                        definition.section == section
                    };
                    belongs
                        && definition.available()
                        && matches(definition, &terms, cx)
                        && (!self.changed_only
                            || if catalog_view {
                                state.overrides.contains(definition.id)
                            } else {
                                definition.changed(&state.prefs)
                            })
                })
                .collect();
            if entries.is_empty() {
                continue;
            }
            content.push(
                div()
                    .id(ui::id(section.id()))
                    .role(gpui_pre::accesskit::Role::Heading)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(t.typography.heading))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(t.spacing.small))
                            .child(div().flex().items_center().gap(px(t.spacing.small))
                                .child(section.label()).child(self.section_help(section, cx)))
                            .when(!catalog_view || state.catalog_open, |heading| {
                                heading.child(self.button(
                                    format!("settings-reset-section-{}", section.id()),
                                    if catalog_view {
                                        "Reset Catalog…"
                                    } else {
                                        "Reset Section…"
                                    },
                                    false,
                                    move |panel, window, cx| {
                                        panel.reset_section(section, window, cx)
                                    },
                                    cx,
                                ))
                            }),
                    )
                    .when(catalog_view && state.catalog_open, |header| {
                        header.child(
                            div()
                                .text_size(px(t.typography.caption))
                                .text_color(p.text_muted)
                                .child(state.catalog_name.clone()),
                        )
                    })
                    .into_any_element(),
            );
            if catalog_view && !state.catalog_open {
                content.push(
                    div()
                        .text_color(p.text_muted)
                        .child("Open a catalog to set overrides.")
                        .into_any_element(),
                );
                continue;
            }
            for definition in entries {
                if !searching && !self.changed_only && !catalog_view {
                    let heading = match definition.id {
                        "general.launch_catalog" => Some("Startup"),
                        "general.language" => Some("Language and Region"),
                        "appearance.theme" => Some("Interface"),
                        "appearance.loupe_surround" => Some("Photo Surround"),
                        "appearance.grid_cells" => Some("Grid Cells"),
                        "appearance.filmstrip_rating" => Some("Filmstrip"),
                        "appearance.info_one" => Some("Loupe Information"),
                        "library.auto_advance" => Some("Culling"),
                        "library.default_sort" => Some("New Catalogs"),
                        "library.collapse_import_stacks" => Some("Stacks and Timeline"),
                        "library.delete_confirmation" => Some("Delete Rejected"),
                        "files.label_names" => Some("Colour Labels"),
                        _ => None,
                    };
                    if let Some(heading) = heading {
                        content.push(div().font_weight(FontWeight::SEMIBOLD).child(heading).into_any_element());
                    }
                }
                let focus = self
                    .row_focus
                    .entry(definition.id)
                    .or_insert_with(|| cx.focus_handle().tab_stop(false))
                    .clone();
                if self.destination == Some(definition.id) {
                    self.destination = None;
                    self.scroll.scroll_to_top_of_item(content.len());
                }
                let id = definition.id;
                let can_reset = catalog_view && state.overrides.contains(id);
                let overridden = catalog_view && state.overrides.uses_override(definition);
                let changed = if catalog_view {
                    overridden
                } else {
                    definition.changed(&state.prefs)
                };
                let controls = self.render_control(definition, &state, window, cx);
                let runtime = self.runtime_note(definition, &state, section == Section::Advanced, cx);
                let row =
                    div()
                        .id(ui::id(id))
                        .debug_selector(move || format!("settings-row-{id}"))
                        .track_focus(&focus)
                        .role(gpui_pre::accesskit::Role::Group)
                        .aria_label(crate::strings::text(cx, definition.label))
                        .aria_description(if changed && !catalog_view {
                            "Changed from default"
                        } else {
                            crate::strings::text(cx, definition.help)
                        })
                        .p(px(t.spacing.medium))
                        .rounded(px(t.radii.medium))
                        .bg(p.surface)
                        .border_1()
                        .border_color(p.border)
                        .focus_visible(|row| row.border_color(t.colors.focus))
                        .flex()
                        .flex_col()
                        .gap(px(t.spacing.small))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(t.spacing.small))
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(highlight(
                                    crate::strings::text(cx, definition.label),
                                    &terms,
                                    cx,
                                )))
                                .when(changed, |title| {
                                    title.child(
                                        div()
                                            .debug_selector(move || {
                                                format!("settings-changed-{id}")
                                            })
                                            .size(px(7.))
                                            .rounded_full()
                                            .bg(t.colors.accent),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_color(p.text_muted)
                                .text_size(px(t.typography.caption))
                                .child(highlight(crate::strings::text(cx, definition.help), &terms, cx)),
                        )
                        .when(searching, |row| {
                            let keywords = definition
                                .keywords
                                .iter()
                                .copied()
                                .filter(|keyword| {
                                    terms
                                        .iter()
                                        .any(|term| keyword.to_lowercase().contains(term))
                                })
                                .collect::<Vec<_>>();
                            row.child(
                                div()
                                    .text_color(p.text_muted)
                                    .text_size(px(t.typography.caption))
                                    .child(highlight(definition.section.label(), &terms, cx))
                                    .when(!keywords.is_empty(), |caption| {
                                        caption.child(highlight(
                                            format!(" · {}", keywords.join(", ")),
                                            &terms,
                                            cx,
                                        ))
                                    }),
                            )
                        })
                        .when(definition.apply == Apply::Restart, |row| {
                            row.child(
                                div()
                                    .text_color(p.text_muted)
                                    .text_size(px(t.typography.caption))
                                    .debug_selector(move || format!("settings-restart-{id}"))
                                    .child("Applies after restart"),
                            )
                        })
                        .child(controls)
                        .when(id == crate::settings::PEOPLE_ENABLED.definition.id && state.catalog_open, |row| {
                            row.child(self.button("settings-delete-people", "Delete People Data…", false, |panel, _, cx| {
                                let _ = panel.origin.update(cx, |app, window, cx| {
                                    window.activate_window();
                                    app.confirm_delete_people(window, cx);
                                });
                            }, cx))
                        })
                        .children(runtime)
                        .when(id == crate::settings::LENSFUN_FOLDER.definition.id, |row| {
                            row.child(self.lensfun_path_note(cx))
                        })
                        .when(definition.scope == Scope::Catalog, |row| {
                            row.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(t.spacing.small))
                                    .child(
                                        div()
                                            .debug_selector(move || format!("settings-source-{id}"))
                                            .text_color(p.text_muted)
                                            .text_size(px(t.typography.caption))
                                            .child(if overridden {
                                                "Catalog override"
                                            } else {
                                                "App default"
                                            }),
                                    )
                                    .when(can_reset, |source| {
                                        source.child(self.button(
                                            format!("settings-inherit-{id}"),
                                            "Use app default",
                                            false,
                                            move |panel, window, cx| {
                                                panel.reset_settings(
                                                    target,
                                                    "Use the app default?",
                                                    vec![definition],
                                                    false,
                                                    window,
                                                    cx,
                                                )
                                            },
                                            cx,
                                        ))
                                    }),
                            )
                        })
                        .when(!catalog_view, |row| {
                            row.child(self.button(
                                format!("settings-reset-{id}"),
                                "Reset…",
                                false,
                                move |panel, window, cx| {
                                    panel.reset_settings(
                                        target,
                                        "Reset this setting?",
                                        vec![definition],
                                        false,
                                        window,
                                        cx,
                                    )
                                },
                                cx,
                            ))
                        })
                        .into_any_element();
                if definition.experiment() {
                    experiments.push(row);
                } else {
                    content.push(row);
                }
            }

        }
        if !catalog_view && !keyboard && !self.changed_only
            && ((!searching && self.section == Section::Privacy)
                || searching && terms.iter().all(|term| "save diagnostics preview zip logs privacy".contains(term)))
        {
            content.push(self.privacy_diagnostics(cx).into_any_element());
        }
        let hidden_notices = state.prefs.value(&DEVELOP_HINTS);
        let advanced_visible = self.section == Section::Advanced && !searching && !self.changed_only;
        if !catalog_view && !keyboard && !self.changed_only && (advanced_visible || searching) {
            content.extend(self.runtime_rows(&state, &terms, cx));
            if advanced_visible || terms.iter().all(|term| "open settings file advanced".contains(term)) {
                content.push(self.advanced_actions(hidden_notices, cx).into_any_element());
            }
        }
        if advanced_visible || !experiments.is_empty() {
            content.push(div().debug_selector(|| "settings-experiments".into())
                .flex().flex_col().gap(px(t.spacing.small))
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Experiments"))
                .when(experiments.is_empty(), |group| group.child(self.note("No optional previews are available in this build.", cx)))
                .children(experiments)
                .into_any_element());
        }
        let notice_matches = terms.iter().all(|term| {
            "confirmations reset all warnings hidden dismiss don't show again develop tips"
                .contains(term)
        });
        if !catalog_view && !keyboard && (self.section == Section::General || searching || self.changed_only)
            && (!self.changed_only || hidden_notices != 0) && notice_matches
        {
            content.push(self.notice_settings(hidden_notices, cx).into_any_element());
        }
        if content.is_empty() {
            content.push(
                div()
                    .text_color(p.text_muted)
                    .child(if self.changed_only {
                        "No changed settings match."
                    } else {
                        "No settings match your search."
                    })
                    .into_any_element(),
            );
        }

        let sections = Section::VISIBLE
            .into_iter()
            .filter(|section| {
                matches!(section, Section::Keyboard | Section::Storage | Section::Models) || REGISTRY.iter().any(|definition| {
                    definition.available()
                        && if *section == Section::ThisCatalog {
                            definition.scope == Scope::Catalog
                        } else {
                            definition.section == *section
                        }
                })
            })
            .map(|section| {
                let id = format!("settings-section-{}", section.id());
                let active = !searching && !self.changed_only && self.section == section;
                div()
                    .debug_selector({
                        let id = id.clone();
                        move || id.clone()
                    })
                    .child(
                        Button::new(section.label())
                            .id(ui::id(&id))
                            .size(Size::Small)
                            .variant(if active {
                                Variant::Secondary
                            } else {
                                Variant::Ghost
                            })
                            .on_click(cx.listener(move |panel, _, window, cx| {
                                panel.select_section(section, window, cx)
                            })),
                    )
            })
            .collect::<Vec<_>>();
        div()
            .id("settings-window")
            .debug_selector(|| "settings-window".into())
            .key_context(CONTEXT)
            .track_focus(&self.root_focus)
            .on_action(cx.listener(|panel, _: &CloseSettings, window, cx| panel.close(window, cx)))
            .on_action(
                cx.listener(|panel, _: &FindSettings, window, cx| panel.focus_search(window, cx)),
            )
            .on_action(
                cx.listener(|panel, _: &crate::shortcuts::OpenPreferences, window, cx| {
                    panel.focus_search(window, cx)
                }),
            )
            .on_action(cx.listener(|_panel, _: &crate::shortcuts::Quit, _, cx| cx.quit()))
            .size_full()
            .flex()
            .bg(p.background)
            .text_color(p.text)
            .child(
                div()
                    .id("settings-sidebar")
                    .h_full()
                    .w(px(206.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .bg(p.surface)
                    .border_r_1()
                    .border_color(p.border)
                    .p(px(t.spacing.medium))
                    .gap(px(t.spacing.small))
                    .child(
                        div()
                            .debug_selector(|| "settings-search".into())
                            .child(self.search.clone()),
                    )
                    .child(self.button(
                        "settings-changed-only",
                        if self.changed_only {
                            "Show All Settings"
                        } else {
                            "Changed"
                        },
                        false,
                        |panel, _, cx| {
                            panel.changed_only = !panel.changed_only;
                            panel.destination = None;
                            panel.scroll.set_offset(point(px(0.0), px(0.0)));
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(self.button(
                        "settings-reset-all",
                        "Reset All App Settings…",
                        false,
                        |panel, window, cx| panel.reset_all(false, window, cx),
                        cx,
                    ))
                    .when(state.safe_mode, |sidebar| {
                        sidebar
                            .child(self.button(
                                "settings-reset-skipped",
                                "Reset Skipped Settings…",
                                false,
                                |panel, window, cx| panel.reset_all(true, window, cx),
                                cx,
                            ))
                            .child(self.button(
                                "settings-keep-gpu-off",
                                "Keep GPU Off…",
                                false,
                                |panel, window, cx| {
                                    panel.show_confirmation(Confirmation::KeepGpuOff, window, cx)
                                },
                                cx,
                            ))
                    })
                    .child(
                        div()
                            .id("settings-sections")
                            .role(gpui_pre::accesskit::Role::List)
                            .overflow_y_scroll()
                            .min_h(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(t.spacing.xsmall))
                            .children(sections),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .children(self.status.as_ref().map(|status| {
                        div()
                            .id("settings-status")
                            .role(gpui_pre::accesskit::Role::Status)
                            .px(px(t.spacing.large))
                            .py(px(t.spacing.small))
                            .text_color(p.text_muted)
                            .child(status.clone())
                    }))
                    .child(
                        div()
                            .id("settings-content")
                            .track_scroll(&self.scroll)
                            .overflow_y_scroll()
                            .flex_1()
                            .min_h(px(0.))
                            .p(px(t.spacing.large))
                            .flex()
                            .flex_col()
                            .gap(px(t.spacing.medium))
                            .children(content),
                    ),
            )
            .into_any_element()
    }
}

fn matches(definition: &Definition, terms: &[String], cx: &gpui_pre::App) -> bool {
    let source = format!(
        "{} {} {} {} {} {} {}",
        definition.label,
        definition.help,
        crate::strings::text(cx, definition.label),
        crate::strings::text(cx, definition.help),
        definition.keywords.join(" "),
        definition.section.label(),
        definition.id
    )
    .to_lowercase();
    terms.iter().all(|term| source.contains(term))
}

fn highlight(
    text: impl Into<gpui_pre::SharedString>,
    terms: &[String],
    cx: &Context<Panel>,
) -> StyledText {
    let text = text.into();
    let ranges = match_ranges(&text, terms);
    let style = HighlightStyle {
        font_weight: Some(FontWeight::BOLD),
        background_color: Some(theme(cx).colors.accent.opacity(0.28).into()),
        ..Default::default()
    };
    StyledText::new(text).with_highlights(ranges.into_iter().map(|range| (range, style)))
}

fn match_ranges(text: &str, terms: &[String]) -> Vec<std::ops::Range<usize>> {
    if terms.is_empty() {
        return Vec::new();
    }
    let mut folded = String::new();
    let mut offsets = Vec::new();
    for (offset, ch) in text.char_indices() {
        for lower in ch.to_lowercase() {
            folded.push(lower);
            offsets.extend(std::iter::repeat_n(
                offset..offset + ch.len_utf8(),
                lower.len_utf8(),
            ));
        }
    }
    let mut ranges: Vec<_> = terms
        .iter()
        .flat_map(|term| {
            folded
                .match_indices(term)
                .map(|(start, found)| offsets[start].start..offsets[start + found.len() - 1].end)
        })
        .collect();
    ranges.sort_unstable_by_key(|range| range.start);
    let mut merged: Vec<std::ops::Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut()
            && last.end >= range.start
        {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    merged
}

impl Panel {
    fn notice_settings(&self, hidden: u8, cx: &Context<Self>) -> Div {
        use crate::develop_help::Hint;
        let t = theme(cx);
        let p = palette(cx);
        let heading = div().flex().items_center().justify_between()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Confirmations"))
            .child(self.button("settings-reset-all-warnings", "Reset All Warnings", hidden == 0,
                |panel, _, cx| panel.restore_notices(u8::MAX, cx), cx));
        div().debug_selector(|| "settings-confirmations".into())
            .flex().flex_col().gap(px(t.spacing.small)).p(px(t.spacing.medium))
            .rounded(px(t.radii.medium)).bg(p.surface)
            .child(heading)
            .children(Hint::ALL.into_iter().map(|hint| {
                let bit = hint.bit();
                let suppressed = hidden & bit != 0;
                div().flex().items_center().justify_between().gap(px(t.spacing.small))
                    .child(hint.title())
                    .child(div().flex().items_center().gap(px(t.spacing.small))
                        .child(div().debug_selector(move || format!("settings-notice-{bit}-{}", if suppressed { "hidden" } else { "shown" }))
                            .text_color(p.text_muted).child(if suppressed { "Hidden" } else { "Shown" }))
                        .when(suppressed, |row| row.child(self.button(format!("settings-restore-notice-{bit}"),
                            "Show Again", false, move |panel, _, cx| panel.restore_notices(bit, cx), cx))))
            }))
    }

    fn restore_notices(&mut self, bits: u8, cx: &mut Context<Self>) {
        let restored = self.owner.update(cx, |app, cx| {
            if !app.change_preferences(cx, |prefs| {
                prefs.set(&DEVELOP_HINTS, prefs.value(&DEVELOP_HINTS) & !bits);
            }) {
                return false;
            }
            app.seen_develop_hints &= !bits;
            true
        }).unwrap_or(false);
        self.status = Some(if restored { "Warnings restored." } else { "Couldn’t restore warnings." }.into());
        cx.notify();
    }
}
