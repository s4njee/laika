//! The independent desktop Settings window and live application of preferences.

use gpui_pre::{
    AppContext, Context, KeyBinding, TitlebarOptions, Window, WindowBounds, WindowOptions, actions,
    px, size,
};

use crate::{
    app::Laika,
    imaging::gpu,
    settings::{APPEARANCE, GPU, REGISTRY, SETTINGS_WINDOW, THUMBNAIL_CACHE_MB},
    ui,
};

mod controls;
mod panel;
pub(crate) use panel::Panel;

actions!(settings_window, [CloseSettings, FindSettings]);
pub(crate) const CONTEXT: &str = "LaikaSettings";

pub(crate) fn key_bindings() -> [KeyBinding; 3] {
    [
        KeyBinding::new("secondary-w", CloseSettings, Some(CONTEXT)),
        KeyBinding::new("escape", CloseSettings, Some(CONTEXT)),
        KeyBinding::new("secondary-f", FindSettings, Some(CONTEXT)),
    ]
}

impl Laika {
    pub(crate) fn open_preferences(&mut self, cx: &mut Context<Self>) {
        self.show_settings(None, cx);
    }

    pub(crate) fn set_default_from_photo(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() || self.photo().exif.video.is_some() {
            return;
        }
        let photo = self.photo();
        let mut preset = crate::presets::DevelopPreset::capture(
            format!("Settings from {}", photo.name), crate::presets::USER_FOLDER,
            &photo.settings, photo.as_shot, &crate::presets::PRESET_GROUPS,
        );
        preset.id = "captured-default".into();
        let camera = photo.exif.camera.clone();
        self.open_settings_at(crate::settings::DEVELOP_DEFAULTS.definition.id, cx);
        let app = cx.weak_entity();
        cx.defer(move |cx| {
            let Some(settings) = app.upgrade().and_then(|app| app.read(cx).preferences) else { return };
            settings.update(cx, |panel, _, cx| panel.stage_develop_default(preset, camera, cx)).ok();
        });
    }

    pub(crate) fn open_settings_at(&mut self, id: &str, cx: &mut Context<Self>) {
        let definition = REGISTRY.iter().copied().find(|definition| {
            definition.id == id
                && definition.available()
                && crate::settings::Section::VISIBLE.contains(&definition.section)
        });
        self.show_settings(definition.map(|def| (def, def.section)), cx);
    }

    pub(crate) fn open_catalog_setting_at(&mut self, def: &'static crate::settings::Definition, cx: &mut Context<Self>) {
        if def.scope == crate::settings::Scope::Catalog && self.db.is_some() {
            self.show_settings(Some((def, crate::settings::Section::ThisCatalog)), cx);
        } else {
            self.open_settings_at(def.id, cx);
        }
    }

    fn show_settings(
        &mut self,
        destination: Option<(&'static crate::settings::Definition, crate::settings::Section)>,
        cx: &mut Context<Self>,
    ) {
        let owner = cx.weak_entity();
        // GPUI paints a new window before open_window returns. Let the main entity
        // leave its update first, so that the first Settings frame can read it.
        cx.defer(move |cx| {
            let Some(app) = owner.upgrade() else { return };
            if let Some(settings) = app.read(cx).preferences
                && settings
                    .update(cx, |panel, window, cx| {
                        if let Some((definition, section)) = destination {
                            panel.go_to_section(definition, section, window, cx);
                        }
                        window.activate_window();
                    })
                    .is_ok()
            {
                return;
            }

            let prefs = app.read(cx).prefs.clone();
            let origin = app.read(cx).main_window;
            let state = prefs.value(&SETTINGS_WINDOW);
            let bounds = gpui_pre::Bounds::centered(
                None,
                size(px(state.width as f32), px(state.height as f32)),
                cx,
            );
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(
                    px(crate::settings::WindowState::MIN_WIDTH as f32),
                    px(crate::settings::WindowState::MIN_HEIGHT as f32),
                )),
                titlebar: Some(TitlebarOptions {
                    title: Some("Laika Settings".into()),
                    ..Default::default()
                }),
                #[cfg(target_os = "linux")]
                app_id: Some("dev.laika.app".into()),
                ..Default::default()
            };
            let opened = cx.open_window(options, |window, cx| {
                cx.new(|cx| Panel::new(owner, origin, prefs, destination, window, cx))
            });
            app.update(cx, |app, cx| match opened {
                Ok(settings) => app.preferences = Some(settings),
                Err(error) => app.show_notice(format!("Couldn’t open Settings: {error}"), cx),
            });
        });
    }

    pub(crate) fn apply_appearance(&self, window: &mut Window, cx: &mut Context<Self>) {
        let interface = self.prefs.interface();
        let theme = ui::appearance_theme(interface, self.system_access, window.appearance());
        cx.set_reduce_motion(interface.motion.resolve(self.system_access.reduce_motion));
        ui::set_interface_scale(interface.scale, cx);
        if theme != ui::theme(cx) {
            mkit::core::theme::set_theme(cx, theme);
        }
        let rem = px(16.0 * ui::scale_factor(interface.scale));
        if window.rem_size() != rem {
            window.set_rem_size(rem);
        }
    }

    fn apply_preferred_theme(&self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        cx.set_window_appearance(match self.prefs.value(&APPEARANCE) {
            crate::settings::Appearance::System => None,
            crate::settings::Appearance::Light => Some(gpui_pre::WindowAppearance::Light),
            crate::settings::Appearance::Dark | crate::settings::Appearance::Editing => {
                Some(gpui_pre::WindowAppearance::Dark)
            }
        });
        self.apply_appearance(window, cx);
    }

    pub(crate) fn init_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(all(target_os = "macos", not(test)))]
        { self.system_access = crate::appearance::system_access(); }
        self.apply_preferred_theme(window, cx);
        self.refresh_develop_view(None, cx);
        #[cfg(not(test))]
        self.watch_system_access(cx);
        crate::storage::configure(&self.prefs);
        self.check_video_tools(false, cx);
        #[cfg(not(test))]
        self.watch_background_power(cx);
        let app = cx.weak_entity();
        let watch = window.observe_window_appearance(move |window, cx| {
            let _ = app.update(cx, |app, cx| app.apply_appearance(window, cx));
        });
        let owner = cx.weak_entity();
        let closed = cx.on_window_closed(move |cx, closed| {
            owner
                .update(cx, |app, cx| {
                    if app
                        .preferences
                        .is_some_and(|window| window.window_id() == closed)
                    {
                        app.preferences = None;
                        cx.notify();
                    }
                })
                .ok();
        });
        self._subscriptions.extend([watch, closed]);
        if self.prefs_enabled {
            gpu::set_enabled(self.prefs.value(&GPU));
            crate::thumbs::disk::set_limit(self.prefs.value(&THUMBNAIL_CACHE_MB));
            cx.background_executor()
                .spawn(async {
                    crate::storage::refresh_power();
                    if crate::storage::background_paused() {
                        return;
                    }
                    if let Err(error) = crate::thumbs::disk::maintain(false) {
                        log::warn!("Couldn't trim the thumbnail cache: {error}");
                    }
                })
                .detach();
        }
    }

    #[cfg(not(test))]
    fn watch_background_power(&mut self, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        self.tasks.push(cx.spawn(async move |app, cx| {
            let mut last_day = None;
            loop {
                let changed = executor.spawn(async { crate::storage::refresh_power() }).await;
                let day = chrono::Local::now().date_naive();
                if app.update(cx, |app, cx| {
                    let generation = (app.generation, day, app.catalog_setting(&crate::settings::SMART_PREVIEW_EXPIRE_DAYS));
                    if last_day != Some(generation) && !crate::storage::background_paused() {
                        last_day = Some(generation);
                        app.discard_expired_smart_previews(cx);
                    }
                    if changed {
                        if !crate::storage::background_paused() {
                            app.trim_map_cache(cx);
                            cx.background_executor().spawn(async { let _ = crate::thumbs::disk::maintain(false); }).detach();
                        }
                        app.pump_thumbs(cx);
                        cx.notify();
                    }
                }).is_err() {
                    break;
                }
                executor.timer(std::time::Duration::from_secs(15)).await;
            }
        }));
    }

    pub(crate) fn set_gpu_preference(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.safe_mode {
            self.show_notice("GPU acceleration stays off in Safe Mode.", cx);
            return;
        }
        if self.prefs.value(&GPU) == enabled
            || !self.change_preferences(cx, |prefs| prefs.set(&GPU, enabled))
        {
            return;
        }
        self.apply_gpu_preference(cx);
    }

    fn apply_gpu_preference(&mut self, cx: &mut Context<Self>) {
        let enabled = self.prefs.value(&GPU);
        gpu::set_enabled(enabled);
        if enabled {
            let probe = cx
                .background_executor()
                .spawn(async { gpu::adapter_name() });
            cx.spawn(async move |app, cx| {
                let _ = probe.await;
                let _ = app.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        self.request_develop(cx);
    }

    pub(crate) fn render_safe_mode(&self, cx: &mut Context<Self>) -> gpui_pre::Div {
        use gpui_pre::{InteractiveElement, ParentElement, Styled, div};
        use mkit::button::{Button, Size, Variant};
        let p = ui::palette(cx);
        let t = ui::theme(cx);
        div()
            .debug_selector(|| "safe-mode-banner".into())
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(t.spacing.medium))
            .p(px(t.spacing.medium))
            .bg(p.surface)
            .child("Safe Mode · CPU rendering, sRGB and temporary preferences")
            .child(
                Button::new("Review Saved Settings…")
                    .id(ui::id("safe-mode-settings"))
                    .size(Size::Small)
                    .variant(Variant::Outline)
                    .on_click(cx.listener(|app, _, _, cx| app.open_preferences(cx))),
            )
    }

    pub(crate) fn keep_gpu_off(&mut self, cx: &mut Context<Self>) -> std::io::Result<()> {
        crate::settings::Prefs::modify(&crate::prefs::default_path(), |prefs| {
            prefs.set(&GPU, false)
        })?;
        cx.notify();
        Ok(())
    }

    pub(crate) fn app_reset_changes(
        &self,
        definitions: &[&'static crate::settings::Definition],
        saved: bool,
    ) -> std::io::Result<Vec<crate::settings::reset::Change>> {
        use crate::settings::{UPDATE_AUTOMATIC, reset::Change};
        if self.prefs_enabled || saved {
            return crate::settings::Prefs::saved_reset_changes(
                &crate::prefs::default_path(),
                definitions,
            );
        }
        let mut prefs = self.prefs.clone();
        prefs.set(&UPDATE_AUTOMATIC, self.automatic_updates());
        Ok(definitions
            .iter()
            .filter_map(|entry| Change::app(entry, &prefs, None))
            .collect())
    }

    pub(crate) fn reset_app_preferences(
        &mut self,
        changes: &[crate::settings::reset::Change],
        saved: bool,
        cx: &mut Context<Self>,
    ) -> std::io::Result<()> {
        use crate::settings::*;
        let old_view = crate::develop_defaults::Viewing::new(&self.prefs);
        if self.prefs_enabled || saved {
            let next = Prefs::reset_saved(&crate::prefs::default_path(), changes)?;
            if saved {
                return Ok(());
            }
            self.prefs = next;
        } else {
            let defs: Vec<_> = changes.iter().map(|change| change.definition).collect();
            let current = self.app_reset_changes(&defs, false)?;
            if !current
                .iter()
                .map(|change| (&change.before, change.definition.id))
                .eq(changes
                    .iter()
                    .map(|change| (&change.before, change.definition.id)))
            {
                return Err(std::io::Error::other(
                    "Settings changed while the confirmation was open.",
                ));
            }
            for change in changes {
                change.apply(&mut self.prefs);
            }
            self.prefs.clear_edits();
        }
        self.apply_preference_changes(changes, old_view, cx);
        Ok(())
    }

    pub(crate) fn refresh_appearance(&self, cx: &mut Context<Self>) {
        let origin = self.main_window;
        cx.defer(move |cx| {
            origin.update(cx, |app, window, cx| app.apply_preferred_theme(window, cx)).ok();
        });
    }

    #[cfg(not(test))]
    fn watch_system_access(&mut self, cx: &mut Context<Self>) {
        let origin = self.main_window;
        self.tasks.push(cx.spawn(async move |_, cx| {
            loop {
                #[cfg(target_os = "macos")]
                let access = crate::appearance::system_access();
                #[cfg(target_os = "linux")]
                let access = cx.background_executor().spawn(async { crate::appearance::system_access() }).await;
                if origin.update(cx, |app, window, cx| {
                    if app.system_access != access {
                        app.system_access = access;
                        app.apply_appearance(window, cx);
                    }
                }).is_err() {
                    break;
                }
                cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
            }
        }));
    }

    pub(crate) fn refresh_shortcuts(&mut self, cx: &mut Context<Self>) {
        let maps = self.prefs.get(&crate::settings::SHORTCUTS);
        let keymap_changed = crate::shortcuts::active(cx) != maps;
        crate::shortcuts::install(&self.prefs, cx);
        if !keymap_changed {
            return;
        }
        self.module_nav.update(cx, |control, cx| {
            for (value, title, command) in [
                ("library", "Library", crate::shortcuts::Command::ShowLibrary),
                ("develop", "Develop", crate::shortcuts::Command::ShowDevelop),
                ("album", "Album", crate::shortcuts::Command::ShowAlbum),
            ] {
                control.set_tooltip(value, ui::shortcut_hint(title, command, cx), cx);
            }
        });
        if crate::develop_help::SUPPORTED {
            let tips = crate::histogram::clipping_help(cx);
            self.histogram_view.update(cx, |view, cx| view.set_clip_tooltips(tips, cx));
        }
        cx.notify();
    }

    pub(crate) fn apply_preference_changes(
        &mut self,
        changes: &[crate::settings::reset::Change],
        old_view: crate::develop_defaults::Viewing,
        cx: &mut Context<Self>,
    ) {
        use crate::settings::*;
        crate::storage::configure(&self.prefs);
        self.check_video_tools(false, cx);
        self.apply_network_preferences(cx);
        self.refresh_shortcuts(cx);
        self.refresh_language(cx);
        let reset = |id: &str| changes.iter().any(|change| change.definition.id == id);
        self.catalog_preferences_changed(cx);
        self.refresh_develop_view(Some(old_view), cx);
        if reset(GPU.definition.id) && !self.safe_mode {
            self.apply_gpu_preference(cx);
        }
        if reset(DISPLAY.definition.id) || reset(DISPLAY_OVERRIDES.definition.id) {
            self.recheck_display(cx);
        }
        if reset(THUMBNAIL_CACHE_MB.definition.id) {
            crate::thumbs::disk::set_limit(self.prefs.value(&THUMBNAIL_CACHE_MB));
            cx.background_executor()
                .spawn(async {
                    crate::thumbs::disk::maintain(false).ok();
                })
                .detach();
        }
        if reset(MEMORY_THUMBNAILS.definition.id) {
            self.evict_thumbs(cx);
        }
        if reset(MAP_CACHE_MB.definition.id) {
            self.trim_map_cache(cx);
        }
        if [
            MAP_ONLINE.definition.id,
            MAP_ARCHIVE.definition.id,
            MAP_TILE_URL.definition.id,
        ]
        .into_iter()
        .any(reset)
        {
            self.map.tiles.reset();
        }
        if reset(EDIT_OPTIONS.definition.id) {
            self.edit_in.options = self.prefs.value(&EDIT_OPTIONS).unwrap_or_default();
        }
        if reset(EDITOR.definition.id) || reset(EDITORS.definition.id) {
            self.reset_editor_discovery();
        }
        if [APPEARANCE.definition.id, UI_SCALE.definition.id, TEXT_SCALE.definition.id,
            DENSITY.definition.id, ACCENT.definition.id, REDUCE_MOTION.definition.id, INCREASE_CONTRAST.definition.id]
            .into_iter().any(reset)
        {
            self.refresh_appearance(cx);
        }
        cx.notify();
    }
}

pub(super) fn reveal(path: std::path::PathBuf) -> std::io::Result<()> {
    crate::file_manager::show(&[path], true)
}
