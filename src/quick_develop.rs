//! The first controls in Develop, backed by the same edits as the detailed panels.

use std::sync::{Arc, Weak};

use gpui_pre::{AppContext, Context, Div, Entity, ObjectFit, RenderImage, Subscription, Task, div, img, prelude::*, px};
use mkit::button::{self, Button, Size, Variant};
use mkit::disclosure::DisclosurePanel;
use mkit::precision_slider::{self, PrecisionSlider};

use crate::app::{Laika, Module, render_image};
use crate::catalog::PhotoId;
use crate::develop::{adjustment_header, panel_trigger, stretch, toggler};
use crate::imaging::space::{self, Target};
use crate::imaging::{Param, Prepared, Settings, Show, SourceImage, auto_tone, develop_to, white};
use crate::presets::{DevelopPreset, PresetStore};
use crate::ui::{self, palette, theme};
use crate::workspace::Section;

const CONTROLS: [(Param, &str); 4] = [
    (Param::Exposure, "Light"),
    (Param::Vibrance, "Colour"),
    (Param::Temp, "Warmth"),
    (Param::Texture, "Detail"),
];
const DEFAULT_LOOKS: [&str; 3] = ["warm", "matte", "bwhc"];
const THUMB_EDGE: u32 = 176;

#[derive(PartialEq)]
struct ThumbEdit {
    looks: Vec<Settings>,
    white: (f32, f32),
    space: Target,
}

struct Thumbs {
    photo: PhotoId,
    source: Weak<SourceImage>,
    small: Arc<Prepared>,
    edit: ThumbEdit,
    images: Vec<Arc<RenderImage>>,
}

impl Thumbs {
    fn is_for(&self, photo: PhotoId, source: &Arc<SourceImage>) -> bool {
        self.photo == photo && self.source.ptr_eq(&Arc::downgrade(source))
    }
}

pub(crate) struct QuickPanel {
    pub(crate) open: bool,
    sliders: [Entity<PrecisionSlider>; CONTROLS.len()],
    amount: Entity<PrecisionSlider>,
    presets: Vec<DevelopPreset>,
    thumbs: Option<Thumbs>,
    thumb_task: Option<Task<()>>,
    auto_task: Option<Task<()>>,
}

fn quick_presets(store: &PresetStore) -> Vec<DevelopPreset> {
    let mut presets: Vec<_> = store.all().into_iter()
        .filter(|preset| store.is_favourite(&preset.id))
        .take(DEFAULT_LOOKS.len())
        .collect();
    for id in DEFAULT_LOOKS {
        if presets.len() == DEFAULT_LOOKS.len() {
            break;
        }
        if !presets.iter().any(|preset| preset.id == id) && let Some(preset) = store.get(id) {
            presets.push(preset);
        }
    }
    presets
}

impl QuickPanel {
    pub(crate) fn new(settings: &Settings, presets: &PresetStore, cx: &mut Context<Laika>) -> (Self, Vec<Subscription>) {
        let mut subscriptions = Vec::new();
        let sliders = CONTROLS.map(|(param, label)| {
            let (min, max, step) = param.range();
            let slider = cx.new(|_| PrecisionSlider::controlled(label, settings.get(param) as f64, min, max, step)
                .bipolar(param.bipolar())
                .reset_value(param.default_value() as f64));
            subscriptions.push(cx.subscribe(&slider, move |app, _, e: &precision_slider::ChangeRequested, cx| {
                // The detailed slider already handles edits, history and white balance sync.
                if let Some((_, detailed)) = app.sliders.iter().find(|(p, _)| *p == param) {
                    detailed.update(cx, |_, cx| cx.emit(precision_slider::ChangeRequested(e.0)));
                }
            }));
            slider
        });
        let amount = cx.new(|_| PrecisionSlider::controlled("Amount", 100.0, 0.0, 200.0, 1.0).reset_value(100.0));
        subscriptions.push(cx.subscribe(&amount, |app, _, e: &precision_slider::ChangeRequested, cx| {
            app.set_preset_amount(e.0 as f32 / 100.0, cx);
        }));
        (Self {
            open: true,
            sliders,
            amount,
            presets: quick_presets(presets),
            thumbs: None,
            thumb_task: None,
            auto_task: None,
        }, subscriptions)
    }

    fn replace_thumbs(&mut self, thumbs: Option<Thumbs>, cx: &mut Context<Laika>) {
        if let Some(old) = std::mem::replace(&mut self.thumbs, thumbs) {
            for image in old.images {
                cx.drop_image(image, None);
            }
        }
    }

    pub(crate) fn refresh_presets(&mut self, store: &PresetStore, cx: &mut Context<Laika>) {
        let presets = quick_presets(store);
        if self.presets != presets {
            self.presets = presets;
            self.thumb_task = None;
            self.replace_thumbs(None, cx);
        }
    }

    pub(crate) fn forget_photo(&mut self, cx: &mut Context<Laika>) {
        self.auto_task = None;
        self.thumb_task = None;
        self.replace_thumbs(None, cx);
    }

    pub(crate) fn sync_param(&self, param: Param, value: f32, cx: &mut Context<Laika>) {
        if let Some(index) = CONTROLS.iter().position(|(p, _)| *p == param) {
            sync_slider(&self.sliders[index], value as f64, cx);
        }
    }

    pub(crate) fn sync_controls(&self, settings: &Settings, cx: &mut Context<Laika>) {
        for ((param, _), slider) in CONTROLS.into_iter().zip(&self.sliders) {
            sync_slider(slider, settings.get(param) as f64, cx);
        }
    }

    pub(crate) fn sync_amount(&self, value: f64, cx: &mut Context<Laika>) {
        sync_slider(&self.amount, value, cx);
    }
}

fn sync_slider(slider: &Entity<PrecisionSlider>, value: f64, cx: &mut Context<Laika>) {
    if slider.read(cx).value() != value {
        slider.update(cx, |slider, cx| slider.set_value(value, cx));
    }
}

fn auto_settings(prepared: &Prepared, current: &Settings, white: (f32, f32)) -> (Settings, bool) {
    let mut settings = auto_tone(prepared, current);
    let balance = white::auto(prepared, current, white);
    if let Some((temp, tint)) = balance {
        settings.set(Param::Temp, temp);
        settings.set(Param::Tint, tint);
    }
    (settings, balance.is_some())
}

impl Laika {
    fn quick_source(&self) -> Option<Arc<Prepared>> {
        if self.has_photos() && self.preview.photo == Some(self.selected) && !self.preview.reload {
            return self.preview.prepared.clone();
        }
        None
    }

    fn quick_auto(&mut self, cx: &mut Context<Self>) {
        if self.quick.auto_task.is_some() {
            return;
        }
        let Some(prepared) = self.quick_source() else { return };
        let (id, generation) = (self.selected, self.generation);
        let current = self.photo().settings;
        let white = prepared.source.as_shot.unwrap_or(self.photo().white());
        let source = Arc::downgrade(&prepared.source);
        let work = cx.background_executor().spawn(async move { auto_settings(&prepared, &current, white) });
        self.quick.auto_task = Some(cx.spawn(async move |app, cx| {
            let (settings, balanced) = work.await;
            app.update(cx, |app, cx| {
                app.quick.auto_task = None;
                cx.notify();
                if app.module != Module::Develop || app.generation != generation || app.selected != id
                    || !app.quick_source().is_some_and(|p| source.ptr_eq(&Arc::downgrade(&p.source)))
                    || app.photo().settings != current
                {
                    return;
                }
                if settings != current {
                    app.edit(cx, |photo| {
                        photo.settings = settings;
                        let label = if balanced { "Auto tone and white balance" } else { "Auto tone" };
                        photo.record(format!("quick-auto-{}", photo.history.len()), label, "");
                    });
                }
                if !balanced {
                    app.show_notice("Nothing in this photo to read white balance from", cx);
                }
            }).ok();
        }));
        cx.notify();
    }

    fn apply_quick_preset(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.applied_preset().is_some_and(|applied| applied.preset.id == id) {
            self.set_preset_amount(1.0, cx);
        } else if self.presets.get(id).is_some() {
            self.apply_preset(id, cx);
        }
    }

    fn request_quick_thumbs(&mut self, cx: &mut Context<Self>) {
        if self.quick.thumb_task.is_some() {
            return;
        }
        let Some(prepared) = self.quick_source() else { return };
        let (id, generation) = (self.selected, self.generation);
        let photo = self.photo();
        let applied = self.applied_preset();
        let looks = self.quick.presets.iter().map(|preset| {
            let base = applied.as_ref().filter(|applied| applied.preset.id == preset.id)
                .map_or(&photo.settings, |applied| &applied.base);
            let mut settings = preset.apply(base, photo.as_shot);
            // Grain is too fine to represent on a thumbnail.
            settings.set(Param::GrainAmount, 0.0);
            settings
        }).collect();
        let edit = ThumbEdit { looks, white: prepared.source.as_shot.unwrap_or(photo.white()), space: space::display() };
        let cached = self.quick.thumbs.as_ref().filter(|thumbs| thumbs.is_for(id, &prepared.source));
        if cached.is_some_and(|thumbs| thumbs.edit == edit) {
            return;
        }

        let small = cached.map(|thumbs| thumbs.small.clone());
        let source = Arc::downgrade(&prepared.source);
        let work = cx.background_executor().spawn(async move {
            let small = small.unwrap_or_else(|| Arc::new(Prepared::new(Arc::new(prepared.source.shrunk(THUMB_EDGE)))));
            let images = edit.looks.iter().map(|settings| develop_to(&small, settings, edit.white, Show::Photo, &edit.space)).collect::<Vec<_>>();
            (small, edit, images)
        });
        self.quick.thumb_task = Some(cx.spawn(async move |app, cx| {
            let (small, edit, images) = work.await;
            app.update(cx, |app, cx| {
                app.quick.thumb_task = None;
                if app.generation == generation && app.selected == id
                    && app.quick_source().is_some_and(|p| source.ptr_eq(&Arc::downgrade(&p.source)))
                {
                    let images = images.into_iter().map(render_image).collect();
                    app.quick.replace_thumbs(Some(Thumbs { photo: id, source, small, edit, images }), cx);
                }
                cx.notify();
            }).ok();
        }));
    }

    pub(crate) fn render_quick(&mut self, cx: &mut Context<Self>) -> Div {
        let section = Section::Quick;
        let open = self.quick.open;
        let trigger = panel_trigger(section.id(), section.title(), open, cx).on_toggle(toggler(cx, |app, cx| {
            app.quick.open = !app.quick.open;
            app.save_ui_state();
            cx.notify();
        }));
        let p = palette(cx);
        let t = theme(cx);
        let panel = div().border_b_1().border_color(p.border).child(adjustment_header(section, trigger, cx));
        if !open {
            return panel;
        }

        self.request_quick_thumbs(cx);
        let prepared = self.quick_source();
        let images = self.quick.thumbs.as_ref().filter(|thumbs| {
            prepared.as_ref().is_some_and(|prepared| thumbs.is_for(self.selected, &prepared.source))
                && thumbs.edit.space == space::display()
        });
        let applied = self.applied_preset();
        let auto_running = self.quick.auto_task.is_some();
        let actions = div().flex().gap(px(t.spacing.small))
            .child(stretch(Button::new("Auto").id(ui::id("quick-auto")).size(Size::Small)
                .loading(auto_running).disabled(prepared.is_none()).on_activate(toggler(cx, Self::quick_auto)))
                .debug_selector(|| "quick-auto".into()))
            .child(stretch(Button::new("Crop").id(ui::id("quick-crop")).size(Size::Small).variant(Variant::Secondary)
                .on_activate(toggler(cx, Self::toggle_crop_tool))).debug_selector(|| "quick-crop".into()))
            .when(crate::export::OFFERED, |row| row.child(stretch(
                Button::new("Export…").id(ui::id("quick-export")).size(Size::Small).variant(Variant::Secondary)
                    .disabled(auto_running).on_activate(toggler(cx, Self::export)),
            ).debug_selector(|| "quick-export".into())));
        let presets = div().flex().gap(px(t.spacing.small)).children(self.quick.presets.iter().enumerate().map(|(i, preset)| {
            let image = images.map(|thumbs| thumbs.images[i].clone());
            let selected = applied.as_ref().is_some_and(|applied| applied.preset.id == preset.id);
            quick_tile(preset, image, selected, cx)
        }));
        let amount = applied.map(|applied| {
            let percent = (applied.amount * 100.0).round();
            crate::develop::labelled_row("Amount", cx)
                .child(div().flex_1().min_w(px(0.0)).debug_selector(|| "quick-amount".into()).child(self.develop_slider(self.quick.amount.clone(), cx)))
                .child(ui::numeric(format!("{percent:.0}%"), cx))
        });
        let sliders = CONTROLS.into_iter().zip(&self.quick.sliders).map(|((param, label), slider)| {
            if param == Param::Vibrance && self.photo().settings.bw {
                crate::develop::labelled_row(label, cx).child(ui::numeric("Black & white", cx))
            } else {
                self.render_param_slider(param, label, slider.clone(), cx)
                    .debug_selector(move || format!("quick-{}", param.key()))
            }
        }).collect::<Vec<_>>();
        panel.child(DisclosurePanel::new("quick-panel", "Quick").px(px(t.spacing.medium)).child(
            div().flex().flex_col().gap(px(t.spacing.small)).pb(px(t.spacing.small))
                .child(actions).child(presets).children(amount)
                .child(div().flex().flex_col().children(sliders)),
        ))
    }
}

fn quick_tile(preset: &DevelopPreset, image: Option<Arc<RenderImage>>, selected: bool, cx: &Context<Laika>) -> impl IntoElement {
    let p = palette(cx);
    let t = theme(cx);
    let id = format!("quick-preset-{}", preset.id);
    let preview_id = format!("{id}-preview");
    let preset_id = preset.id.clone();
    let activate = toggler(cx, move |app, cx| app.apply_quick_preset(&preset_id, cx));
    let preset_id = preset.id.clone();
    let click = toggler(cx, move |app, cx| app.apply_quick_preset(&preset_id, cx));
    let has_image = image.is_some();
    div().id(gpui_pre::SharedString::from(id.clone())).debug_selector(move || id.clone())
        .key_context(button::KEY_CONTEXT).tab_index(0)
        .role(gpui_pre::accesskit::Role::Button).aria_label(preset.name.clone())
        .when(selected, |tile| tile.aria_description("Applied preset"))
        .flex_1().min_w(px(0.0)).flex().flex_col().cursor_pointer()
        .rounded(px(t.radii.small)).border_1()
        .border_color(if selected { t.colors.accent } else { p.border })
        .hover(|style| style.border_color(p.text_muted))
        .focus_visible(|style| style.border_color(t.colors.focus))
        .on_click(move |_, window, cx| click(window, cx))
        .on_action(move |_: &button::Activate, window, cx| activate(window, cx))
        .child(div().w_full().h(ui::scaled(45.0, cx)).overflow_hidden().bg(p.background)
            .when(has_image, |tile| tile.debug_selector(move || preview_id.clone()))
            .children(image.map(|image| img(image).size_full().object_fit(ObjectFit::Cover))))
        .child(div().px(px(t.spacing.xsmall)).text_size(px(t.typography.caption)).text_center().truncate()
            .child(preset.name.clone()))
}
