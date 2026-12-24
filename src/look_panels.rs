//! Profiles, Effects and Calibration (L22).
//!
//! - **The profile** is the photo's base look. The row at the top of Basic names it; Browse
//!   opens the browser: every profile as a thumbnail of this photo, in groups (your
//!   favourites first), with a star to keep one as a favourite. Point at one to see it on the
//!   photo, click to take it. Amount fades the look in or pushes it further.
//! - **Effects:** the post-crop vignette (its style, amount and shape) and grain.
//! - **Calibration:** a tint for the shadows and where the red, green and blue primaries sit.
//!
//! The header switches of Effects and Calibration turn each off without losing it.

use crate::develop_help::{ControlHelp, ACTIVATE, CHOOSE};
use std::sync::Arc;

use gpui_pre::{AppContext, Context, Div, Entity, IntoElement, ObjectFit, RenderImage, Subscription, Task, div, img, prelude::*, px};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::disclosure::DisclosurePanel;
use mkit::icon_button::{IconButton, Size as IconSize, Variant as IconVariant};
use mkit::select::{self, OptionItem, Select};
use mkit::switch::{self, Switch};

use crate::app::{Laika, render_image};
use crate::assets::Icon;
use crate::catalog::PhotoId;
use crate::workspace::Section;
use crate::develop::{adjustment_header, labelled_row, panel_trigger, toggler};
use crate::imaging::effects::{EffectsSettings, VignetteStyle};
use crate::imaging::profile::{self, LutSpace, PROFILES, ProfileGroup};
use crate::imaging::{Developed, Param, Prepared, Settings, develop};
use crate::ui::{self, group_label, icon, layout, palette, theme};

/// The Calibration panel's id among the Develop panels.
pub const CALIBRATION_PANEL: &str = "calibration";
/// A browser thumbnail's long side, in pixels of the photo.
const THUMB_EDGE: u32 = 176;
/// Thumbnails to a row.
const COLUMNS: usize = 3;

/// The profile browser's thumbnails: this photo under every profile.
#[derive(Default)]
pub struct ProfileThumbs {
    /// The photo and the settings (profile aside) the thumbnails were made from.
    made_for: Option<(PhotoId, Settings, Vec<&'static str>)>,
    images: Vec<(&'static str, Arc<RenderImage>)>,
    /// The photo carries the camera's own rendering, so the camera's profile can be offered.
    pub camera: bool,
    running: bool,
    task: Option<Task<()>>,
}

pub struct LookPanel {
    pub effects_switch: Entity<Switch>,
    pub calibration_switch: Entity<Switch>,
    pub style: Entity<Select>,
    /// The profile browser is open.
    pub browsing: bool,
    /// The profile under the pointer in the browser: the photo shows it while it is there.
    pub hover: Option<&'static str>,
    pub thumbs: ProfileThumbs,
    lut_space: Entity<Select>,
    importing_luts: bool,
}

pub fn new_panel(cx: &mut Context<Laika>) -> (LookPanel, Vec<Subscription>) {
    let effects_switch = cx.new(|_| Switch::controlled("Effects on", true).label_hidden(true));
    let calibration_switch = cx.new(|_| Switch::controlled("Calibration on", true).label_hidden(true));
    let style = cx.new(|_| {
        let options = VignetteStyle::ALL.map(|style| OptionItem::new(style.id(), style.label())).to_vec();
        Select::controlled("Vignette style", options, Some(VignetteStyle::default().id().into()))
    });
    let lut_space = cx.new(|_| {
        let options = LutSpace::ALL.map(|space| OptionItem::new(space.id(), space.label())).to_vec();
        Select::controlled("LUT colour space", options, Some(LutSpace::default().id().into()))
    });
    let subscriptions = vec![
        cx.subscribe(&lut_space, |_, select, e: &select::ValueChanged, cx| {
            select.update(cx, |s, cx| s.set_value(e.0.clone(), cx));
        }),
        cx.subscribe(&effects_switch, |this, _, e: &switch::ChangeRequested, cx| this.set_effects_on(e.0, cx)),
        cx.subscribe(&calibration_switch, |this, _, e: &switch::ChangeRequested, cx| this.set_calibration_on(e.0, cx)),
        cx.subscribe(&style, |this, select, e: &select::ValueChanged, cx| {
            select.update(cx, |s, cx| s.set_value(e.0.clone(), cx));
            if let Some(style) = e.0.as_deref().and_then(VignetteStyle::from_id) {
                this.set_vignette_style(style, cx);
            }
        }),
    ];
    let panel = LookPanel {
        effects_switch, calibration_switch, style, browsing: false, hover: None, thumbs: ProfileThumbs::default(),
        lut_space, importing_luts: false,
    };
    (panel, subscriptions)
}

/// The settings a set of thumbnails stands for: everything but which profile, and how much.
fn without_profile(mut settings: Settings) -> Settings {
    settings.profile = profile::DEFAULT;
    settings.set(Param::ProfileAmount, 100.0);
    settings
}

/// This photo, small, under every profile it can have.
fn render_thumbs(prepared: &Prepared, settings: Settings, white: (f32, f32), creative: &[&'static str]) -> (Vec<(&'static str, Developed)>, bool) {
    let small = Prepared::new(Arc::new(prepared.source.shrunk(THUMB_EDGE)));
    let camera = settings.negative.and_then(|negative| negative.base()).is_none() && small.camera_look().is_some();
    let mut base = without_profile(settings);
    // Grain is far finer than a thumbnail; the crop tool's frame isn't the photo's.
    base.set(Param::GrainAmount, 0.0);
    let thumbs = PROFILES
        .iter()
        .filter(|info| camera || info.id != profile::CAMERA)
        .map(|info| info.id)
        .chain(creative.iter().copied())
        .map(|id| {
            let mut with = base;
            with.profile = id;
            (id, develop(&small, &with, white))
        })
        .collect();
    (thumbs, camera)
}

impl Laika {
    // ---------------------------------------------------------------- profile

    /// Take a profile. Its Amount starts again at 100.
    pub fn set_profile(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = profile::known(id);
        self.look.hover = None;
        self.edit(cx, |photo| {
            if photo.settings.profile != id {
                photo.settings.profile = id;
                photo.settings.set(Param::ProfileAmount, 100.0);
                photo.record(format!("profile-{}", photo.history.len()), "Profile", profile::name(id));
            }
        });
    }

    pub fn toggle_profile_browser(&mut self, cx: &mut Context<Self>) {
        self.look.browsing = !self.look.browsing;
        if !self.look.browsing {
            self.hover_profile(None, cx);
        }
        cx.notify();
    }

    /// Show a profile on the photo while the pointer is on its thumbnail.
    pub fn hover_profile(&mut self, id: Option<&'static str>, cx: &mut Context<Self>) {
        if self.look.hover != id {
            self.look.hover = id;
            self.request_develop(cx);
            cx.notify();
        }
    }

    pub fn toggle_favourite_profile(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.presets.favourite_profiles.remove(id) {
            self.presets.favourite_profiles.insert(id.to_string());
        }
        self.save_presets(cx);
        cx.notify();
    }

    /// Keep the browser's thumbnails in line with the photo. Called every frame; they are
    /// made again, in the background, only when the photo or its other settings change.
    pub fn request_profile_thumbs(&mut self, cx: &mut Context<Self>) {
        let id = self.selected;
        if !self.look.browsing || !self.has_photos() || self.look.thumbs.running || self.preview.photo != Some(id) {
            return;
        }
        let Some(prepared) = self.preview.prepared.clone() else { return };
        let photo = self.catalog.photo(id);
        let settings = without_profile(photo.settings);
        let creative: Vec<_> = self.presets.creative_profiles.iter().map(profile::CreativeProfile::id).collect();
        let key = (id, settings, creative);
        if self.look.thumbs.made_for.as_ref() == Some(&key) {
            return;
        }
        let white = prepared.source.as_shot.unwrap_or(photo.white());
        let generation = self.generation;
        self.look.thumbs.running = true;
        let work = cx.background_executor().spawn(async move {
            let (thumbs, camera) = render_thumbs(&prepared, settings, white, &key.2);
            (thumbs, camera, key)
        });
        self.look.thumbs.task = Some(cx.spawn(async move |this, cx| {
            let (thumbs, camera, key) = work.await;
            this.update(cx, |this, cx| {
                this.look.thumbs.running = false;
                if generation != this.generation {
                    return;
                }
                for (_, old) in this.look.thumbs.images.drain(..) {
                    cx.drop_image(old, None);
                }
                this.look.thumbs.images = thumbs.into_iter().map(|(id, developed)| (id, render_image(developed))).collect();
                this.look.thumbs.camera = camera;
                this.look.thumbs.made_for = Some(key);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Another catalog: its photos are other photos, whatever their ids.
    pub fn forget_profile_thumbs(&mut self, cx: &mut Context<Self>) {
        for (_, old) in self.look.thumbs.images.drain(..) {
            cx.drop_image(old, None);
        }
        self.look.thumbs.made_for = None;
        self.look.hover = None;
    }

    /// A settings archive or a file import has installed new rendering data.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn refresh_creative_profiles(&mut self, cx: &mut Context<Self>) {
        self.presets.register_profiles();
        self.forget_profile_thumbs(cx);
        self.forget_detail_pane(cx);
        self.loupe.layer.borrow_mut().photo = None;
        self.request_develop(cx);
        cx.notify();
    }

    #[cfg(not(target_family = "wasm"))]
    fn choose_luts(&mut self, cx: &mut Context<Self>) {
        use gpui_pre::PathPromptOptions;

        let Some(space) = self.look.lut_space.read(cx).value().and_then(LutSpace::from_id) else { return };
        self.look.importing_luts = true;
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: true, prompt: Some("Import .cube LUTs".into()),
        });
        self.tasks.push(cx.spawn(async move |this, cx| {
            let results = match paths.await {
                Ok(Ok(Some(paths))) => cx.background_executor().spawn(async move {
                    paths.iter().map(|path| {
                        read_cube_profile(path, space).map_err(|error| {
                            format!("{}: {error}", path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned()))
                        })
                    }).collect::<Vec<_>>()
                }).await,
                _ => Vec::new(),
            };
            this.update(cx, |this, cx| {
                this.look.importing_luts = false;
                if !results.is_empty() {
                    this.install_luts(results, &crate::presets::presets_path(), cx);
                }
                cx.notify();
            }).ok();
        }));
        cx.notify();
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn install_luts(
        &mut self,
        results: Vec<Result<profile::CreativeProfile, String>>,
        path: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        let mut next = self.presets.clone();
        let mut duplicates = 0;
        let mut failures = Vec::new();
        for result in results {
            match result {
                Ok(profile) if !next.creative_profiles.contains(&profile) => next.creative_profiles.push(profile),
                Ok(_) => duplicates += 1,
                Err(error) => failures.push(error),
            }
        }
        let count = next.creative_profiles.len() - self.presets.creative_profiles.len();
        if count > 0 {
            if let Err(error) = next.save_confirmed(path, &self.presets) {
                self.show_notice(format!("Couldn’t save creative LUTs. {error}"), cx);
                return;
            }
            self.presets = next;
            self.refresh_creative_profiles(cx);
        }
        let mut message = Vec::new();
        if count > 0 {
            message.push(format!("Imported {count} creative {}.", if count == 1 { "LUT" } else { "LUTs" }));
        }
        if duplicates > 0 {
            message.push(format!("Already imported: {duplicates}."));
        }
        if !failures.is_empty() {
            message.push(format!("Couldn’t import {}.", failures.join(" · ")));
        }
        self.show_notice(message.join(" "), cx);
    }

    // ---------------------------------------------------------------- effects and calibration

    pub fn set_effects_on(&mut self, on: bool, cx: &mut Context<Self>) {
        self.edit(cx, |photo| {
            if photo.settings.effects.on != on {
                photo.settings.effects.on = on;
                photo.record("effects-switch", "Effects", if on { "On" } else { "Off" });
            }
        });
    }

    pub fn set_calibration_on(&mut self, on: bool, cx: &mut Context<Self>) {
        self.edit(cx, |photo| {
            if photo.settings.calibration_on != on {
                photo.settings.calibration_on = on;
                photo.record("calibration-switch", "Calibration", if on { "On" } else { "Off" });
            }
        });
    }

    pub fn set_vignette_style(&mut self, style: VignetteStyle, cx: &mut Context<Self>) {
        self.edit(cx, |photo| {
            if photo.settings.effects.style != style {
                photo.settings.effects.style = style;
                photo.record("vignette-style", "Vignette style", style.label());
            }
        });
    }

    pub fn reset_effects(&mut self, cx: &mut Context<Self>) {
        self.edit(cx, |photo| {
            let params = Param::VIGNETTE.into_iter().chain(Param::GRAIN);
            let rest = EffectsSettings { on: photo.settings.effects.on, ..EffectsSettings::default() };
            if photo.settings.effects == rest && params.clone().all(|p| photo.settings.get(p) == p.default_value()) {
                return;
            }
            photo.settings.effects = rest;
            for param in params {
                photo.settings.set(param, param.default_value());
            }
            photo.record(format!("effects-reset-{}", photo.history.len()), "Effects", "Reset");
        });
    }

    pub fn reset_calibration(&mut self, cx: &mut Context<Self>) {
        self.edit(cx, |photo| {
            if Param::CALIBRATION.iter().all(|&p| photo.settings.get(p) == 0.0) {
                return;
            }
            for param in Param::CALIBRATION {
                photo.settings.set(param, 0.0);
            }
            photo.record(format!("calibration-reset-{}", photo.history.len()), "Calibration", "Reset");
        });
    }

    /// Bring the switches and the style box in line with the photo. Called every frame.
    pub fn sync_look(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        let settings = self.photo().settings;
        for (switch, on) in [(self.look.effects_switch.clone(), settings.effects.on), (self.look.calibration_switch.clone(), settings.calibration_on)] {
            if switch.read(cx).is_checked() != on {
                switch.update(cx, |switch, cx| {
                    switch.set_checked(on);
                    cx.notify();
                });
            }
        }
        let style = settings.effects.style.id();
        if !self.look.style.read(cx).is_open() && self.look.style.read(cx).value() != Some(style) {
            self.look.style.update(cx, |select, cx| select.set_value(Some(style.into()), cx));
        }
        // The pointer can leave the browser without the thumbnail hearing of it (the panel
        // scrolled, or the browser closed).
        if self.look.hover.is_some() && !self.look.browsing {
            self.look.hover = None;
            self.request_develop(cx);
        }
    }

    // ---------------------------------------------------------------- the panels

    fn caption(&self, text: impl Into<gpui_pre::SharedString>, cx: &Context<Self>) -> Div {
        let (p, t) = (palette(cx), theme(cx));
        div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(text.into())
    }

    fn heading(&self, label: &'static str, cx: &Context<Self>) -> Div {
        let t = theme(cx);
        group_label(label, cx).mt(px(t.spacing.small)).h(ui::scaled(layout::SECTION_TITLE, cx)).flex().items_center()
    }

    /// The Profile row at the top of Basic: the profile's name, Browse, and (for any profile
    /// but the default) its Amount.
    pub fn render_profile_row(&mut self, cx: &mut Context<Self>) -> Div {
        let (p, t) = (palette(cx), theme(cx));
        let settings = self.photo().settings;
        let browsing = self.look.browsing;
        let row = labelled_row("Profile", cx)
            .child(
                div()
                    .debug_selector(|| "profile-name".into())
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_color(p.text)
                    .child(profile::name(settings.profile)),
            )
            .child(
                div().debug_selector(|| "profile-browse".into()).child(
                    Button::new(if browsing { "Close" } else { "Browse" })
                        .id(ui::id("profile-browse"))
                        .variant(if browsing { ButtonVariant::Secondary } else { ButtonVariant::Outline })
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_profile_browser(cx)))
                        .help("profile-browse-help", "Browse profiles", "Preview a rendering profile for this photo.", ACTIVATE),
                ),
            );
        let amount = (settings.profile != profile::DEFAULT).then(|| self.slider_row(Param::ProfileAmount, cx));
        let space = self.presets.creative_profiles.iter().find(|p| p.key() == settings.profile).map(|p| p.space.label());
        div().flex().flex_col().gap(px(t.spacing.xsmall)).child(row)
            .children(space.map(|space| self.caption(format!("LUT colour space · {space}"), cx))).children(amount)
    }

    /// One thumbnail of the browser.
    fn profile_tile(&self, id: &'static str, section: &'static str, cx: &mut Context<Self>) -> Div {
        let (p, t) = (palette(cx), theme(cx));
        let chosen = self.photo().settings.profile == id;
        let favourite = self.presets.favourite_profiles.contains(id);
        let image = self.look.thumbs.images.iter().find(|(thumb, _)| *thumb == id).map(|(_, image)| image.clone());
        let aspect = image.as_ref().map_or(1.5, |image| {
            let size = image.size(0);
            (i32::from(size.width) as f32 / (i32::from(size.height) as f32).max(1.0)).clamp(0.5, 2.0)
        });
        let width = (layout::RIGHT_PANEL - 2.0 * t.spacing.medium - (COLUMNS - 1) as f32 * t.spacing.xsmall) / COLUMNS as f32;
        let tile = div()
            .id(gpui_pre::SharedString::from(format!("profile-{section}-{id}")))
            .debug_selector(move || format!("profile-{section}-{id}"))
            .w(px(width.floor()))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .cursor_pointer()
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hover_profile(Some(id), cx);
                } else if this.look.hover == Some(id) {
                    this.hover_profile(None, cx);
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.set_profile(id, cx)))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px((width / aspect.max(1.0)).floor().max(24.0)))
                    .rounded(px(t.radii.small))
                    .overflow_hidden()
                    .bg(p.background)
                    .border_1()
                    .border_color(if chosen { p.text } else { p.border })
                    .children(image.map(|image| {
                        div().size_full().debug_selector(move || format!("profile-image-{section}-{id}"))
                            .child(img(image).size_full().object_fit(ObjectFit::Cover))
                    }))
                    .child(
                        div().absolute().top(px(1.0)).right(px(1.0)).child(
                            IconButton::new(
                                if favourite { crate::strings::text(cx, "Remove from favourites") } else { crate::strings::text(cx, "Add to favourites") },
                                icon(if favourite { Icon::StarFilled } else { Icon::Star }, 12.0, if favourite { p.text } else { p.text_muted }),
                            )
                            .id(ui::id(&format!("profile-star-{section}-{id}")))
                            .variant(IconVariant::Ghost)
                            .size(IconSize::Small)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_favourite_profile(id, cx);
                            })).help(&format!("profile-favourite-{section}-{id}-help"), crate::strings::text(cx, "Favorite profile"),
                                crate::strings::text(cx, "Add or remove the profile from your favorites."), ACTIVATE),
                        ),
                    ),
            )
            .child(
                div()
                    .text_size(px(t.typography.caption))
                    .text_color(if chosen { p.text } else { p.text_muted })
                    .truncate()
                    .child(profile::name(id)),
            );
        let colour_space = self.presets.creative_profiles.iter().find(|p| p.key() == id).map(|p| p.space.label());
        let tile = tile.children(colour_space.map(|space| self.caption(space, cx).truncate()
            .debug_selector(move || format!("lut-space-{section}-{id}"))));
        div().child(crate::develop_help::on(tile, profile::name(id), "Choose this rendering profile for the photo.", "Click to apply"))
    }

    /// The profile browser, above Basic while it is open.
    pub fn render_profile_browser(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.look.browsing || !self.has_photos() {
            return None;
        }
        let (p, t) = (palette(cx), theme(cx));
        let camera = self.look.thumbs.camera;
        let offered = |info: &&profile::ProfileInfo| camera || info.id != profile::CAMERA;
        let grid = |tiles: Vec<Div>| div().flex().flex_wrap().gap(px(t.spacing.xsmall)).children(tiles);
        let mut body = div().flex().flex_col().gap(px(t.spacing.xsmall)).px(px(t.spacing.medium)).pb(px(t.spacing.small));
        #[cfg(not(target_family = "wasm"))]
        {
            let import = Button::new(if self.look.importing_luts { "Importing…" } else { "Import .cube…" })
                .id(ui::id("profile-import-lut"))
                .variant(ButtonVariant::Secondary)
                .size(ButtonSize::Small)
                .disabled(self.look.importing_luts)
                .on_click(cx.listener(|this, _, _, cx| this.choose_luts(cx)));
            body = body.child(
                div().flex().flex_col().gap(px(t.spacing.xsmall))
                    .child(self.caption("LUT colour space", cx))
                    .child(div().debug_selector(|| "lut-import-space".into()).child(self.look.lut_space.clone()))
                    .child(div().debug_selector(|| "profile-import-lut".into()).child(import)),
            );
        }
        body = body.child(self.slider_row(Param::ProfileAmount, cx));
        let creative: Vec<_> = self.presets.creative_profiles.iter().map(profile::CreativeProfile::id).collect();
        let favourites: Vec<_> = PROFILES.iter().filter(offered).map(|info| info.id).chain(creative.iter().copied())
            .filter(|id| self.presets.favourite_profiles.contains(*id)).collect();
        if !favourites.is_empty() {
            let tiles = favourites.into_iter().map(|id| self.profile_tile(id, "favourite", cx)).collect();
            body = body.child(self.heading(crate::strings::text(cx, "Favourites"), cx)).child(grid(tiles));
        }
        if !creative.is_empty() {
            let tiles = creative.into_iter().map(|id| self.profile_tile(id, "all", cx)).collect();
            body = body.child(self.heading("Creative LUTs", cx)).child(grid(tiles));
        }
        for group in ProfileGroup::ALL {
            body = body.child(self.heading(group.label(), cx));
            if group == ProfileGroup::Camera && !camera {
                let note = if self.look.thumbs.made_for.is_some() {
                    "This photo doesn't carry the camera's own rendering to match. RAW files with an embedded preview do."
                } else {
                    "Looking at the photo…"
                };
                body = body.child(div().debug_selector(|| "profile-camera-note".into()).child(self.caption(note, cx)));
                continue;
            }
            let tiles = PROFILES.iter().filter(|info| info.group == group).filter(offered).map(|info| self.profile_tile(info.id, "all", cx)).collect();
            body = body.child(grid(tiles));
        }
        Some(
            div()
                .debug_selector(|| "profile-browser".into())
                .border_b_1()
                .border_color(p.border)
                .child(
                    div()
                        .h(px(t.controls.large))
                        .px(px(t.spacing.medium))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_color(p.text).child("Profiles"))
                        .child(crate::develop_help::panel_help("profile-browser", "Profiles", cx))
                        .child(
                            Button::new("Close")
                                .id(ui::id("profile-close"))
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_profile_browser(cx)))
                                .help("profile-close-help", "Close profile browser", "Return to the Basic panel.", ACTIVATE),
                        ),
                )
                .child(body),
        )
    }

    fn reset_button(&self, key: &str, on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> Div {
        div().flex().justify_end().child(
            Button::new("Reset")
                .id(ui::id(key))
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
                .help(&format!("{key}-help"), "Reset panel", "Restore this panel’s default values.", ACTIVATE),
        )
    }

    pub fn render_effects(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (p, t) = (palette(cx), theme(cx));
        let open = self.effects_open;
        let trigger = panel_trigger("effects", "Effects", open, cx)
            .trailing(div().debug_selector(|| "effects-switch".into()).child(self.look.effects_switch.clone().help("tip-effects", "Effects", "Enable post-crop vignetting and grain.", ACTIVATE)))
            .on_toggle(toggler(cx, |app, cx| app.toggle_adjustment(Section::Effects, cx)));
        let trigger = adjustment_header(Section::Effects, trigger, cx);
        if !open {
            return div().border_b_1().border_color(p.border).child(trigger);
        }
        let style = self.photo().settings.effects.style;
        let vignette = Param::VIGNETTE.map(|param| self.slider_row(param, cx));
        let grain = Param::GRAIN.map(|param| self.slider_row(param, cx));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.xsmall))
            .pb(px(t.spacing.small))
            .child(self.heading("Post-crop vignetting", cx))
            .child(labelled_row("Style", cx).child(div().debug_selector(|| "vignette-style".into()).flex_1().min_w(px(0.0)).child(self.look.style.clone().help("tip-vignette-style", "Vignette style", "Choose how the post-crop vignette blends with the photo.", CHOOSE))))
            .children(vignette)
            .when(style == VignetteStyle::PaintOverlay, |body| {
                body.child(self.caption("Highlights works in the Highlight priority and Color priority styles.", cx))
            })
            .child(self.heading("Grain", cx))
            .children(grain)
            .child(self.caption("Grain is sized in the original's pixels: judge it at 1:1.", cx))
            .child(self.reset_button("effects-reset", |this, cx| this.reset_effects(cx), cx));
        div()
            .border_b_1()
            .border_color(p.border)
            .child(trigger)
            .child(DisclosurePanel::new("effects-panel", "Effects").px(px(t.spacing.medium)).child(body))
    }

    pub fn render_calibration(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (p, t) = (palette(cx), theme(cx));
        let open = self.open_panels.contains(&CALIBRATION_PANEL);
        let trigger = panel_trigger(CALIBRATION_PANEL, "Calibration", open, cx)
            .trailing(div().debug_selector(|| "calibration-switch".into()).child(self.look.calibration_switch.clone().help("tip-calibration", "Calibration", "Enable shadow tint and camera primary adjustments.", ACTIVATE)))
            .on_toggle(toggler(cx, |app, cx| app.toggle_adjustment(Section::Calibration, cx)));
        let trigger = adjustment_header(Section::Calibration, trigger, cx);
        if !open {
            return div().border_b_1().border_color(p.border).child(trigger);
        }
        let tint = self.slider_row(Param::CalShadowTint, cx);
        let primary = |this: &mut Self, hue: Param, saturation: Param, cx: &mut Context<Self>| [this.slider_row(hue, cx), this.slider_row(saturation, cx)];
        let red = primary(self, Param::CalRedHue, Param::CalRedSaturation, cx);
        let green = primary(self, Param::CalGreenHue, Param::CalGreenSaturation, cx);
        let blue = primary(self, Param::CalBlueHue, Param::CalBlueSaturation, cx);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.xsmall))
            .pb(px(t.spacing.small))
            .child(
                labelled_row("Process", cx)
                    .child(div().debug_selector(|| "process-version".into()).flex_1().text_color(p.text).child("Version 1 (current)")),
            )
            .child(self.heading("Shadows", cx))
            .child(tint)
            .child(self.heading("Red primary", cx))
            .children(red)
            .child(self.heading("Green primary", cx))
            .children(green)
            .child(self.heading("Blue primary", cx))
            .children(blue)
            .child(self.reset_button("calibration-reset", |this, cx| this.reset_calibration(cx), cx));
        div()
            .border_b_1()
            .border_color(p.border)
            .child(trigger)
            .child(DisclosurePanel::new("calibration-panel", "Calibration").px(px(t.spacing.medium)).child(body))
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn read_cube_profile(path: &std::path::Path, space: LutSpace) -> Result<profile::CreativeProfile, String> {
    use std::io::Read;

    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("cube")) {
        return Err("Choose a .cube file.".into());
    }
    let info = path.metadata().map_err(|e| e.to_string())?;
    if !info.is_file() {
        return Err("Choose a regular .cube file.".into());
    }
    if info.len() > profile::MAX_CUBE_BYTES as u64 {
        return Err("The LUT exceeds the 16 MB file limit.".into());
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut text = String::new();
    file.take(profile::MAX_CUBE_BYTES as u64 + 1).read_to_string(&mut text).map_err(|e| e.to_string())?;
    let fallback = path.file_stem().and_then(|name| name.to_str()).unwrap_or("Creative LUT");
    profile::CreativeProfile::from_cube(&text, fallback, space)
}

/// What the loupe shows for `settings` while a profile is pointed at in the browser.
pub fn with_hovered_profile(mut settings: Settings, hover: Option<&'static str>) -> Settings {
    if let Some(id) = hover
        && settings.profile != id
    {
        settings.profile = id;
        settings.set(Param::ProfileAmount, 100.0);
    }
    settings
}
