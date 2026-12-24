//! Point Colour controls shared by the Color mixer and Masks panels.

use gpui_pre::{Context, Div, Entity, Pixels, Point, Subscription, div, prelude::*, px, rgb};
use mkit::button::{Button, Size, Variant};
use mkit::precision_slider::{self, PrecisionSlider};

use crate::app::Laika;
use crate::develop_help::{ACTIVATE, ControlHelp, SLIDER};
use crate::imaging::masks::MaskSet;
use crate::imaging::point_colour::{MAX_SWATCHES, PointColours, Swatch};
use crate::target::TargetTool;
use crate::ui::{self, palette, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColourScope {
    Photo,
    Mask(usize),
}

#[derive(Clone, Copy)]
enum Control {
    Shift(usize),
    Width(usize),
    Range,
    Variance,
}

impl Control {
    const ALL: [Self; 8] = [
        Self::Shift(0),
        Self::Shift(1),
        Self::Shift(2),
        Self::Variance,
        Self::Range,
        Self::Width(0),
        Self::Width(1),
        Self::Width(2),
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Shift(i) => ["Hue shift", "Saturation shift", "Luminance shift"][i],
            Self::Width(i) => ["Hue range", "Saturation range", "Luminance range"][i],
            Self::Range => "Range",
            Self::Variance => "Variance",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::Shift(_) => "Change this property of colours that match the swatch.",
            Self::Width(_) => "Include a wider or narrower span around the sampled colour.",
            Self::Range => "Widen or narrow all three ranges together.",
            Self::Variance => "Spread out or bring together the colours within the selected range.",
        }
    }

    fn slider_defaults(self) -> (f64, f64) {
        match self {
            Self::Width(i) => (1.0, [34.0, 25.0, 34.0][i]),
            Self::Range => (0.0, 50.0),
            Self::Shift(_) | Self::Variance => (-100.0, 0.0),
        }
    }

    fn get(self, swatch: Swatch) -> f32 {
        match self {
            Self::Shift(i) => swatch.shift[i],
            Self::Width(i) => swatch.width(i),
            Self::Range => swatch.range,
            Self::Variance => swatch.variance,
        }
    }

    fn set(self, swatch: &mut Swatch, value: f32) {
        match self {
            Self::Shift(i) => swatch.shift[i] = value,
            Self::Width(i) => swatch.set_width(i, value),
            Self::Range => swatch.range = value,
            Self::Variance => swatch.variance = value,
        }
    }
}

pub struct PointPanel {
    sliders: Vec<(Control, Entity<PrecisionSlider>)>,
    expanded: bool,
    selected: usize,
    message: Option<&'static str>,
}

pub fn new_panel(local: bool, cx: &mut Context<Laika>) -> (PointPanel, Vec<Subscription>) {
    let mut subscriptions = Vec::new();
    let sliders = Control::ALL
        .into_iter()
        .map(|control| {
            let (min, reset) = control.slider_defaults();
            let slider = cx.new(|_| {
                PrecisionSlider::controlled(control.label(), reset, min, 100.0, 1.0)
                    .reset_value(reset)
                    .bipolar(min < 0.0)
            });
            subscriptions.push(
                cx.subscribe(&slider, move |this, _, event: &precision_slider::ChangeRequested, cx| {
                    let scope = if local {
                        this.selected_mask().filter(|_| this.masking.on).map(ColourScope::Mask)
                    } else {
                        Some(ColourScope::Photo)
                    };
                    if let Some(scope) = scope {
                        this.change_point_colour(scope, control, event.0 as f32, cx);
                    }
                }),
            );
            (control, slider)
        })
        .collect();
    (
        PointPanel {
            sliders,
            expanded: false,
            selected: 0,
            message: None,
        },
        subscriptions,
    )
}

impl Laika {
    fn point_panel(&mut self, scope: ColourScope) -> &mut PointPanel {
        match scope {
            ColourScope::Photo => &mut self.point_colours,
            ColourScope::Mask(_) => &mut self.mask_point_colours,
        }
    }

    fn points(&self, scope: ColourScope) -> PointColours {
        match scope {
            ColourScope::Photo => self.photo().settings.point_colours,
            ColourScope::Mask(index) => self.masks().masks.get(index).map(|m| m.adjust.point_colours).unwrap_or_default(),
        }
    }

    pub(crate) fn sync_point_colours(&mut self, scope: ColourScope, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        let swatches = self.points(scope).get();
        let panel = self.point_panel(scope);
        panel.selected = panel.selected.min(swatches.len().saturating_sub(1));
        let Some(&swatch) = swatches.get(panel.selected) else { return };
        for (control, slider) in &panel.sliders {
            let value = f64::from((control.get(swatch) * 100.0).round()).max(control.slider_defaults().0);
            if slider.read(cx).value() != value {
                slider.update(cx, |s, cx| s.set_value(value, cx));
            }
        }
    }

    fn set_point_colours(&mut self, scope: ColourScope, colours: PointColours, key: String, text: String, cx: &mut Context<Self>) {
        self.edit(cx, |photo| {
            let text = match scope {
                ColourScope::Photo => {
                    photo.settings.point_colours = colours;
                    text
                }
                ColourScope::Mask(index) => {
                    let mut masks = (*photo.settings.masks.get()).clone();
                    let Some(mask) = masks.masks.get_mut(index) else { return };
                    mask.adjust.point_colours = colours;
                    let text = format!("{} · {text}", mask.name);
                    photo.settings.masks = MaskSet::of(masks);
                    text
                }
            };
            photo.record(format!("point-colour-{scope:?}-{key}"), "Point Colour", text);
        });
    }

    fn change_point_colour(&mut self, scope: ColourScope, control: Control, value: f32, cx: &mut Context<Self>) {
        if !self.has_photos() || self.photo().settings.bw || !value.is_finite() {
            return;
        }
        let mut swatches = self.points(scope).get().to_vec();
        let index = self.point_panel(scope).selected;
        if let Some(swatch) = swatches.get_mut(index) {
            let value = value.clamp(control.slider_defaults().0 as f32, 100.0);
            control.set(swatch, value / 100.0);
            let colours = PointColours::of(swatches);
            if self.points(scope) != colours {
                let label = control.label();
                self.set_point_colours(scope, colours, format!("{index}-{label}"), format!("{label} {value:.0}"), cx);
            }
        }
    }

    pub(crate) fn cancel_point_picker(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(TargetTool::PointColour(scope)) = self.target else {
            return false;
        };
        self.target = None;
        self.point_panel(scope).message = None;
        self.request_develop(cx);
        cx.notify();
        true
    }

    pub(crate) fn point_colour_press(&mut self, scope: ColourScope, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.photo().settings.bw || matches!(scope, ColourScope::Mask(index) if !self.masking.on || self.selected_mask() != Some(index))
        {
            self.cancel_point_picker(cx);
            return;
        }
        let Some((x, y, width, height)) = self.loupe_pixel(position, cx) else {
            return;
        };
        let reference = self.preview.point_reference.as_ref().filter(|r| {
            self.preview.photo == Some(self.selected)
                && r.settings == self.view_settings(self.photo().settings)
                && r.width == width
                && r.bgra.len() == width * height * 4
        });
        let Some(reference) = reference else {
            self.point_panel(scope).message = Some("Wait for the preview, then click the photo.");
            cx.notify();
            return;
        };
        let mut sample = [0.0; 3];
        let mut count = 0;
        for row in y.saturating_sub(1)..=(y + 1).min(height - 1) {
            for col in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                let start = (row * width + col) * 4;
                for (channel, byte) in sample.iter_mut().zip(reference.bgra[start..start + 3].iter().rev()) {
                    *channel += f32::from(*byte) / 255.0;
                }
                count += 1;
            }
        }
        let Some(swatch) = Swatch::sampled_reference(sample.map(|c| c / count as f32)) else {
            self.point_panel(scope).message = Some("Choose a brighter or more saturated colour.");
            cx.notify();
            return;
        };
        let mut swatches = self.points(scope).get().to_vec();
        if swatches.len() >= MAX_SWATCHES {
            self.cancel_point_picker(cx);
            return;
        }
        self.cancel_point_picker(cx);
        self.point_panel(scope).selected = swatches.len();
        swatches.push(swatch);
        self.set_point_colours(
            scope,
            PointColours::of(swatches),
            format!("add-{}", self.photo().history.len()),
            "Added swatch".into(),
            cx,
        );
    }

    pub(crate) fn render_point_colours(&mut self, scope: ColourScope, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let p = palette(cx);
        let panel_name = match scope {
            ColourScope::Photo => "point-colour",
            ColourScope::Mask(_) => "mask-point-colour",
        };
        let swatches = self.points(scope).get();
        let picking = self.target == Some(TargetTool::PointColour(scope));
        let panel = self.point_panel(scope);
        let (expanded, selected, message) = (panel.expanded, panel.selected, panel.message);
        let button = |label, suffix: &str| Button::new(label).id(ui::id(&format!("{panel_name}-{suffix}"))).size(Size::Small);
        let disclosure = button(if expanded { "▾  Point Colour" } else { "▸  Point Colour" }, "expand")
            .variant(Variant::Ghost)
            .on_click(cx.listener(move |this, _, _, cx| {
                let panel = this.point_panel(scope);
                panel.expanded = !panel.expanded;
                if !panel.expanded && this.target == Some(TargetTool::PointColour(scope)) {
                    this.cancel_point_picker(cx);
                }
                this.sync_point_colours(scope, cx);
                cx.notify();
            }));
        let mut section = div()
            .debug_selector(move || panel_name.into())
            .flex()
            .flex_col()
            .gap(px(t.spacing.xsmall))
            .child(div().debug_selector(move || format!("{panel_name}-expand")).child(disclosure));
        if !expanded {
            return section;
        }

        let pick = button(if picking { "Cancel picker" } else { "Pick colour" }, "pick")
            .variant(if picking { Variant::Default } else { Variant::Outline })
            .disabled(!picking && swatches.len() >= MAX_SWATCHES)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.point_panel(scope).message = None;
                this.toggle_target(TargetTool::PointColour(scope), cx);
            }))
            .help(
                &format!("{panel_name}-pick-help"),
                "Point Colour picker",
                "Sample a colour from the photo.",
                ACTIVATE,
            );
        let delete = button("Delete swatch", "delete")
            .variant(Variant::Ghost)
            .on_click(cx.listener(move |this, _, _, cx| {
                let mut swatches = this.points(scope).get().to_vec();
                let index = this.point_panel(scope).selected;
                if index < swatches.len() {
                    this.cancel_point_picker(cx);
                    swatches.remove(index);
                    this.point_panel(scope).message = None;
                    this.set_point_colours(
                        scope,
                        PointColours::of(swatches),
                        format!("delete-{}", this.photo().history.len()),
                        "Deleted swatch".into(),
                        cx,
                    );
                }
            }));
        section = section.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().debug_selector(move || format!("{panel_name}-pick")).child(pick))
                .when(!swatches.is_empty(), |e| {
                    e.child(div().debug_selector(move || format!("{panel_name}-delete")).child(delete))
                }),
        );
        let hint = if picking {
            Some(message.unwrap_or("Click a colour on the photo."))
        } else if swatches.len() >= MAX_SWATCHES {
            Some("All eight swatches are in use.")
        } else {
            None
        };
        if let Some(hint) = hint {
            section = section.child(div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(hint));
        }
        if swatches.is_empty() {
            return section;
        }

        let row = swatches
            .iter()
            .enumerate()
            .fold(div().flex().flex_wrap().gap(px(t.spacing.xsmall)), |row, (index, swatch)| {
                let [r, g, b] = swatch.display_rgb().map(u32::from);
                let color = rgb(r << 16 | g << 8 | b);
                row.child(
                    div().debug_selector(move || format!("{panel_name}-swatch-{index}")).child(
                        Button::new("")
                            .id(ui::id(&format!("{panel_name}-swatch-{index}")))
                            .aria_label(format!("Swatch {}", index + 1))
                            .size(Size::Small)
                            .variant(if index == selected { Variant::Default } else { Variant::Outline })
                            .leading(div().size(px(13.0)).rounded(px(t.radii.small)).bg(color))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.point_panel(scope).selected = index;
                                this.sync_point_colours(scope, cx);
                                cx.notify();
                            })),
                    ),
                )
            });
        section = section.child(row);
        let Some(&swatch) = swatches.get(selected) else { return section };
        let sliders = self.point_panel(scope).sliders.clone();
        section.children(sliders.into_iter().map(|(control, slider)| {
            let label = control.label();
            let value = (control.get(swatch) * 100.0).round();
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .text_size(px(t.typography.caption))
                        .text_color(p.text_muted)
                        .child(label)
                        .child(format!("{value:.0}")),
                )
                .child(
                    div()
                        .debug_selector(move || format!("{panel_name}-{}", label.to_ascii_lowercase().replace(' ', "-")))
                        .child(slider.help(&format!("{panel_name}-{label}-help"), label, control.help(), SLIDER)),
                )
        }))
    }
}
