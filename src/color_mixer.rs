//! The Color mixer panel (L18), which is the B&W mix panel for a black & white photo.
//!
//! - **Hue**, **Sat** and **Lum** each show eight sliders, Red to Magenta. **All** shows the
//!   three sets together. **Color** shows one colour's three sliders; the swatches pick it.
//! - In black & white the panel is eight grey levels, one per colour, with **Auto**.
//! - Each set has a targeted adjustment tool: press on a colour in the photo and drag up or
//!   down. The band that colour is most in moves with the pointer, and its neighbours by as
//!   much as they share the colour.
//! - The switch in the panel's header turns the mix off without losing it.

use crate::develop_help::{ControlHelp, ACTIVATE, CHOOSE};
use std::sync::Arc;

use gpui_pre::{AppContext, Context, Div, Entity, Hsla, IntoElement, Pixels, Point, Subscription, div, hsla, prelude::*, px};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::disclosure::DisclosurePanel;
use mkit::icon_button::{IconButton, Size as IconSize, Variant as IconVariant};
use mkit::segmented_control::{self, Item as Segment, SegmentedControl};
use mkit::switch::{self, Switch};
use mkit::tooltip::Tooltip;

use crate::app::{Preview, Laika};
use crate::assets::Icon;
use crate::workspace::Section;
use crate::develop::{adjustment_header, panel_trigger, toggler};
use crate::imaging::mixer::{Band, Mix, auto_grey_mix, bands_of};
use crate::imaging::{Param, Prepared, Settings};
use crate::target::TargetTool;
use crate::ui::{self, group_label, icon, layout, palette, theme};

/// The panel's id among the Develop panels.
pub const PANEL: &str = "color-mixer";
/// The targeted adjustment tool's travel: slider units per pixel, for a colour wholly in one band.
const TARGET_STEP: f32 = 0.5;

/// What the panel shows for a colour photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixerView {
    One(Mix),
    All,
    Color,
}

impl MixerView {
    const ALL: [MixerView; 5] = [
        MixerView::One(Mix::Hue),
        MixerView::One(Mix::Saturation),
        MixerView::One(Mix::Luminance),
        MixerView::All,
        MixerView::Color,
    ];

    fn id(self) -> &'static str {
        match self {
            MixerView::One(Mix::Hue) => "hue",
            MixerView::One(Mix::Saturation) => "saturation",
            MixerView::One(_) => "luminance",
            MixerView::All => "all",
            MixerView::Color => "color",
        }
    }

    fn from_id(id: &str) -> Option<MixerView> {
        Self::ALL.into_iter().find(|v| v.id() == id)
    }

    fn segment(self) -> Segment {
        match self {
            MixerView::One(Mix::Hue) => crate::develop_help::segment(Segment::new(self.id(), "Hue"), "Hue", "Shift the colors toward their neighbors."),
            MixerView::One(Mix::Saturation) => crate::develop_help::segment(Segment::new(self.id(), "Sat"), "Saturation", "Change the strength of each color."),
            MixerView::One(_) => crate::develop_help::segment(Segment::new(self.id(), "Lum"), "Luminance", "Brighten or darken each color."),
            MixerView::All => crate::develop_help::segment(Segment::new(self.id(), "All"), "All mixer sliders", "Show hue, saturation, and luminance together."),
            MixerView::Color => crate::develop_help::segment(Segment::new(self.id(), "Color"), "Color bands", "Choose one band to adjust at a time."),
        }
    }
}

/// A band's own colour, for swatches and slider tracks.
pub fn band_color(band: Band) -> Hsla {
    hsla(band.hue() / 360.0, 0.75, 0.55, 1.0)
}

/// The scale a mixer slider runs along, left to right: the neighbouring colours for Hue, grey
/// to the colour for Saturation, dark to light for Luminance and for the B&W mix.
pub fn track(mix: Mix, band: Band) -> (Hsla, Hsla) {
    let hue = band.hue() / 360.0;
    match mix {
        Mix::Hue => {
            let (before, after) = band.neighbours();
            (band_color(before), band_color(after))
        }
        Mix::Saturation => (hsla(hue, 0.0, 0.5, 1.0), hsla(hue, 0.9, 0.55, 1.0)),
        Mix::Luminance => (hsla(hue, 0.75, 0.2, 1.0), hsla(hue, 0.75, 0.75, 1.0)),
        Mix::Grey => (hsla(hue, 0.0, 0.15, 1.0), hsla(hue, 0.0, 0.85, 1.0)),
    }
}

/// The photo developed without the mixer and in colour, for the targeted adjustment tool: it
/// needs the colour a pixel had before the mixer (or black & white) changed it.
pub struct MixerReference {
    /// The settings it was developed with.
    pub settings: Settings,
    pub width: usize,
    pub bgra: Arc<Vec<u8>>,
}

/// `view` as the reference develops it.
pub fn reference_settings(mut view: Settings) -> Settings {
    view.bw = false;
    view.mixer_on = false;
    view
}

/// A drag on the photo: the set it edits, the bands it moves (each with how strongly and its
/// starting value, the strongest first), where it began, and the history step it writes.
#[derive(Clone, Debug, PartialEq)]
pub struct MixerDrag {
    key: String,
    mix: Mix,
    bands: Vec<(Band, f32, f32)>,
    origin: Pixels,
}

pub struct MixerPanel {
    pub tabs: Entity<SegmentedControl>,
    pub switch: Entity<Switch>,
    pub view: MixerView,
    /// The colour the Color view shows.
    pub band: Band,
    pub drag: Option<MixerDrag>,
}

pub fn new_panel(cx: &mut Context<Laika>) -> (MixerPanel, Vec<Subscription>) {
    let view = MixerView::One(Mix::Hue);
    let tabs = cx.new(|cx| {
        let mut control = SegmentedControl::controlled(
            "Color mixer",
            MixerView::ALL.into_iter().map(MixerView::segment).collect(),
            Some(view.id().into()),
        );
        control.set_item_label("color", crate::strings::text(cx, "Color"), cx);
        control
    });
    let switch = cx.new(|_| Switch::controlled("Color mixer on", true).label_hidden(true));
    let subscriptions = vec![
        cx.subscribe(&tabs, |this, _, e: &segmented_control::ValueChanged, cx| {
            if let Some(view) = e.0.as_deref().and_then(MixerView::from_id) {
                this.set_mixer_view(view, cx);
            }
        }),
        cx.subscribe(&switch, |this, _, e: &switch::ChangeRequested, cx| this.set_mixer_on(e.0, cx)),
    ];
    (MixerPanel { tabs, switch, view, band: Band::Red, drag: None }, subscriptions)
}

impl Laika {
    /// Bring the header switch in line with the photo. Called every frame.
    pub fn sync_mixer(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        let on = self.photo().settings.mixer_on;
        if self.mixer.switch.read(cx).is_checked() != on {
            self.mixer.switch.update(cx, |switch, cx| {
                switch.set_checked(on);
                cx.notify();
            });
        }
    }

    pub fn set_mixer_view(&mut self, view: MixerView, cx: &mut Context<Self>) {
        self.mixer.view = view;
        self.mixer.tabs.update(cx, |tabs, cx| tabs.set_value(Some(view.id().into()), cx));
        cx.notify();
    }

    /// The header switch: the mix stays as set, and applies or doesn't.
    pub fn set_mixer_on(&mut self, on: bool, cx: &mut Context<Self>) {
        self.edit(cx, |photo| {
            if photo.settings.mixer_on != on {
                photo.settings.mixer_on = on;
                let label = if photo.settings.bw { "B&W mix" } else { "Color mixer" };
                photo.record("mixer-switch", label, if on { "On" } else { "Off" });
            }
        });
    }

    /// The sliders the panel is showing, which Reset puts back to zero.
    fn mixer_shown(&self) -> Vec<Param> {
        let of = |mix: Mix| Band::ALL.map(|band| Param::Mix(mix, band));
        match (self.photo().settings.bw, self.mixer.view) {
            (true, _) => of(Mix::Grey).to_vec(),
            (false, MixerView::One(mix)) => of(mix).to_vec(),
            (false, MixerView::All) => Param::COLOUR_MIX.to_vec(),
            (false, MixerView::Color) => Mix::COLOUR.map(|mix| Param::Mix(mix, self.mixer.band)).to_vec(),
        }
    }

    pub fn reset_mixer_view(&mut self, cx: &mut Context<Self>) {
        let shown = self.mixer_shown();
        let label = match (self.photo().settings.bw, self.mixer.view) {
            (true, _) => "B&W mix".to_string(),
            (false, MixerView::One(mix)) => mix.label().to_string(),
            (false, MixerView::All) => crate::strings::text(cx, "Color mixer").to_string(),
            (false, MixerView::Color) => self.mixer.band.label().to_string(),
        };
        self.edit(cx, |photo| {
            if shown.iter().all(|&p| photo.settings.get(p) == 0.0) {
                return;
            }
            for &param in &shown {
                photo.settings.set(param, 0.0);
            }
            let key = format!("mixer-reset-{}", photo.history.len());
            photo.record(key, label, "Reset");
        });
    }

    /// Auto for the B&W mix: grey levels that keep the photo's colours apart.
    pub fn auto_grey_mix(&mut self, cx: &mut Context<Self>) {
        let prepared = match &self.preview {
            Preview { photo: Some(id), prepared: Some(p), .. } if *id == self.selected => p.clone(),
            _ => match self.thumbs.get(&self.selected) {
                Some(thumb) => Arc::new(Prepared::new(thumb.source.clone())),
                None => return,
            },
        };
        let mix = auto_grey_mix(&prepared.source.rgb);
        self.edit(cx, |photo| {
            for (band, value) in Band::ALL.into_iter().zip(mix) {
                photo.settings.set(Param::Mix(Mix::Grey, band), value);
            }
            let key = format!("auto-mix-{}", photo.history.len());
            photo.record(key, "B&W mix", "Auto");
        });
    }

    // ---------------------------------------------------------------- targeted adjustment

    /// The set the tool edits on this photo: the grey mix in black & white, whichever button
    /// turned it on.
    fn mixer_target_mix(&self, mix: Mix) -> Mix {
        match (self.photo().settings.bw, mix) {
            (true, _) => Mix::Grey,
            (false, Mix::Grey) => Mix::Luminance,
            (false, mix) => mix,
        }
    }

    /// The colour under a window position before the mixer touched it.
    fn mixer_colour_at(&self, position: Point<Pixels>, cx: &gpui_pre::App) -> Option<[f32; 3]> {
        let (x, y, width, height) = self.loupe_pixel(position, cx)?;
        let read = |bytes: &[u8]| {
            let bgra = bytes.get((y * width + x) * 4..(y * width + x) * 4 + 3)?;
            Some([bgra[2], bgra[1], bgra[0]].map(|c| c as f32 / 255.0))
        };
        let view = self.view_settings(self.photo().settings);
        match &self.preview.mixer_reference {
            Some(reference)
                if reference.settings == reference_settings(view)
                    && reference.width == width
                    && reference.bgra.len() == width * height * 4 =>
            {
                read(&reference.bgra)
            }
            // Not developed yet: what's on screen, which is the same colour while the mixer
            // hasn't changed it.
            _ => self.loupe.image.borrow().as_ref().and_then(|image| read(image.as_bytes(0)?)),
        }
    }

    /// A press on the photo with the tool on: find the colour there and the bands it moves.
    pub(crate) fn mixer_target_press(&mut self, mix: Mix, position: Point<Pixels>, cx: &mut Context<Self>) {
        let mix = self.mixer_target_mix(mix);
        let Some(colour) = self.mixer_colour_at(position, cx) else { return };
        let Some(mut parts) = bands_of(colour) else {
            self.show_notice(crate::strings::text(cx, "That part of the photo is grey: there's no colour to adjust"), cx);
            return;
        };
        parts.sort_by(|a, b| b.1.total_cmp(&a.1));
        let settings = self.photo().settings;
        let bands: Vec<_> = parts.into_iter().map(|(band, part)| (band, part, settings.get(Param::Mix(mix, band)))).collect();
        // The Color view follows the colour that was picked.
        self.mixer.band = bands[0].0;
        let key = format!("mixer-drag-{}", self.photo().history.len());
        self.mixer.drag = Some(MixerDrag { key, mix, bands, origin: position.y });
        cx.notify();
    }

    /// The pointer moved with the tool's button down: up raises the bands' sliders.
    pub(crate) fn mixer_target_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.mixer.drag.clone() else { return };
        let travel = f32::from(drag.origin - position.y) * TARGET_STEP;
        let values: Vec<(Param, f32)> = drag
            .bands
            .iter()
            .map(|&(band, part, start)| (Param::Mix(drag.mix, band), (start + travel * part).round().clamp(-100.0, 100.0)))
            .collect();
        if values.iter().all(|&(param, value)| self.photo().settings.get(param) == value) {
            return;
        }
        // The step is named after the band the colour is most in.
        let (param, value) = values[0];
        let photo = self.photo_mut();
        for (param, value) in values {
            photo.settings.set(param, value);
        }
        let text = photo.format(param, value);
        photo.record(drag.key, param.history_label(), text);
        self.sync_controls(cx);
        self.request_develop(cx);
        cx.notify();
    }

    pub(crate) fn mixer_target_release(&mut self, cx: &mut Context<Self>) {
        if self.mixer.drag.take().is_some() {
            self.save_now(cx);
            cx.notify();
        }
    }

    // ---------------------------------------------------------------- the panel

    /// A set's title with its targeted adjustment tool.
    fn mixer_heading(&mut self, mix: Mix, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        let on = matches!(self.target, Some(TargetTool::Mixer(m)) if self.mixer_target_mix(m) == mix);
        let name = format!("mixer-target-{}", mix.label());
        let selector = name.clone();
        div()
            .mt(px(t.spacing.xsmall))
            .h(px(t.controls.small))
            .flex()
            .items_center()
            .justify_between()
            .child(group_label(mix.label(), cx))
            .child(
                div().debug_selector(move || selector.clone()).child(
                    Tooltip::new(
                        crate::strings::text(cx, "Targeted adjustment: drag up or down on a colour in the photo"),
                        IconButton::new(
                            format!("Targeted adjustment for {}", mix.label()),
                            icon(Icon::Target, layout::ICON, p.text),
                        )
                        .id(ui::id(&name))
                        .variant(if on { IconVariant::Secondary } else { IconVariant::Ghost })
                        .size(IconSize::Small)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_target(TargetTool::Mixer(mix), cx))),
                    )
                    .id(ui::id(&format!("{name}-tip"))),
                ),
            )
    }

    /// One set: its heading and eight sliders, Red to Magenta.
    fn mixer_set(&mut self, mix: Mix, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let heading = self.mixer_heading(mix, cx);
        let rows: Vec<Div> = Band::ALL.iter().map(|&band| self.slider_row(Param::Mix(mix, band), cx)).collect();
        div().flex().flex_col().gap(px(t.spacing.xsmall)).child(heading).children(rows)
    }

    /// The Color view: swatches to pick a colour, and its three sliders.
    fn mixer_colour(&mut self, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        let chosen = self.mixer.band;
        let swatches = Band::ALL.map(|band| {
            let ring = if band == chosen { p.text.into() } else { gpui_pre::transparent_black() };
            Tooltip::new(
                crate::develop_help::text(band.label(), "Show the controls for this band.", "Click to choose"),
                div()
                    .id(("mixer-swatch", band as usize))
                    .debug_selector(move || format!("mixer-swatch-{}", band.label()))
                    .role(gpui_pre::accesskit::Role::Button)
                    .aria_label(band.label())
                    .size(px(20.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.0))
                    .cursor_pointer()
                    .border_1()
                    .border_color(ring)
                    .child(div().size(px(12.0)).rounded(px(6.0)).bg(band_color(band)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mixer.band = band;
                        cx.notify();
                    })),
            )
            .id(ui::id(&format!("mixer-swatch-{}-tip", band.label())))
        });
        let rows: Vec<Div> =
            Mix::COLOUR.iter().map(|&mix| self.slider_row_labelled(Param::Mix(mix, chosen), mix.label(), cx)).collect();
        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.xsmall))
            .child(div().h(px(t.controls.medium)).flex().items_center().justify_between().children(swatches))
            .child(group_label(chosen.label(), cx).h(ui::scaled(layout::SECTION_TITLE, cx)).flex().items_center())
            .children(rows)
    }

    pub fn render_color_mixer(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let open = self.open_panels.contains(&PANEL);
        let bw = self.photo().settings.bw;
        let title = if bw { "B&W mix" } else { crate::strings::text(cx, "Color mixer") };
        let trigger = panel_trigger(PANEL, title, open, cx)
            .trailing(div().debug_selector(|| "color-mixer-switch".into()).child(self.mixer.switch.clone().help("tip-color-mixer", crate::strings::text(cx, "Color mixer"), crate::strings::text(cx, "Enable the saved individual color adjustments."), ACTIVATE)))
            .on_toggle(toggler(cx, |app, cx| app.toggle_adjustment(Section::ColorMixer, cx)));
        let trigger = adjustment_header(Section::ColorMixer, trigger, cx)
            .debug_selector(move || format!("mixer-heading-{title}"));
        if !open {
            return div().border_b_1().border_color(p.border).child(trigger);
        }
        let reset = Button::new("Reset")
            .id(ui::id("mixer-reset"))
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::Small)
            .on_click(cx.listener(|this, _, _, cx| this.reset_mixer_view(cx)))
            .help("mixer-reset-help", crate::strings::text(cx, "Reset Color Mixer"), "Restore the defaults for the current mixer view.", ACTIVATE);
        let sets = match (bw, self.mixer.view) {
            (true, _) => vec![self.mixer_set(Mix::Grey, cx)],
            (false, MixerView::One(mix)) => vec![self.mixer_set(mix, cx)],
            (false, MixerView::All) => Mix::COLOUR.iter().map(|&mix| self.mixer_set(mix, cx)).collect(),
            (false, MixerView::Color) => vec![self.mixer_colour(cx)],
        };
        let top = if bw {
            div().flex().items_center().justify_end().gap(px(t.spacing.small)).child(
                div().debug_selector(|| "mixer-auto".into()).child(
                    Tooltip::new(
                        crate::develop_help::text("Auto black-and-white mix", "Set the grayscale mix from the photo’s original colors.", ACTIVATE),
                        Button::new("Auto")
                            .id(ui::id("mixer-auto"))
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| this.auto_grey_mix(cx))),
                    )
                    .id(ui::id("mixer-auto-tip")),
                ),
            )
        } else {
            div().flex().items_center().gap(px(t.spacing.small)).child(div().flex_1().min_w(px(0.0)).child(self.mixer.tabs.clone().help("tip-mixer-view", "Mixer view", crate::strings::text(cx, "Choose a color dimension, all sliders, or one band at a time."), CHOOSE)))
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.xsmall))
            .pb(px(t.spacing.small))
            .child(top.child(reset))
            .when(!bw, |body| body.child(self.render_point_colours(crate::point_colour_panel::ColourScope::Photo, cx)))
            .children(sets);
        div()
            .border_b_1()
            .border_color(p.border)
            .child(trigger)
            .child(DisclosurePanel::new("color-mixer-panel", title).px(px(t.spacing.medium)).child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_have_stable_ids() {
        for view in MixerView::ALL {
            assert_eq!(MixerView::from_id(view.id()), Some(view));
        }
        assert_eq!(MixerView::from_id("nope"), None);
    }

    /// Each slider's scale reads the way the slider works: a hue slider runs between the band's
    /// neighbours, the others from less to more.
    #[test]
    fn tracks_show_what_the_slider_does() {
        let (from, to) = track(Mix::Hue, Band::Orange);
        assert_eq!((from, to), (band_color(Band::Red), band_color(Band::Yellow)));
        let (from, to) = track(Mix::Saturation, Band::Blue);
        assert!(from.s == 0.0 && to.s > 0.8 && to.h == band_color(Band::Blue).h);
        for mix in [Mix::Luminance, Mix::Grey] {
            let (from, to) = track(mix, Band::Green);
            assert!(from.l < 0.3 && to.l > 0.7);
        }
        let mut bw = Settings::default();
        bw.bw = true;
        let reference = reference_settings(bw);
        assert!(!reference.bw && !reference.mixer_on && reference_settings(Settings::default()) == reference);
    }
}
