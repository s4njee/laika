//! Histogram visualization for image and signal editing tools: a stateless chart, and an
//! interactive view whose value regions can be hovered, dragged and nudged.
extern crate gpui_pre as gpui;

use gpui::{
    App, Bounds, Context, CursorStyle, DispatchPhase, EventEmitter, FocusHandle, Focusable,
    IntoElement, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Render, RenderOnce, Rgba, Window, actions, canvas, div, point, prelude::*, px, relative,
};
use mkit_core::{
    contrast::{composite, relative_luminance},
    theme::{ShadowToken, Theme},
};

/// Mix `foreground` into `base` by `weight`, like CSS `color-mix(in srgb, ...)`.
fn mix(foreground: Rgba, base: Rgba, weight: f32) -> Rgba {
    composite(Rgba { a: weight, ..foreground }, Rgba { a: 1.0, ..base })
}
/// The card border and plot baseline (the shadcn "border" role); see the spec's theme table.
fn border_role(t: &Theme) -> Rgba {
    let c = t.colors;
    if t.name != "high-contrast" && relative_luminance(c.background) < 0.5 {
        mix(c.text, c.background, 0.1)
    } else {
        c.border
    }
}
fn box_shadow(shadow: ShadowToken) -> gpui::BoxShadow {
    gpui::BoxShadow {
        color: shadow.color.into(),
        offset: point(px(shadow.x), px(shadow.y)),
        blur_radius: px(shadow.blur),
        spread_radius: px(shadow.spread),
        inset: false,
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Series {
    label: String,
    values: Vec<f32>,
    color: SeriesColor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SeriesColor {
    Accent,
    Success,
    Warning,
    Danger,
}

/// Stateless image-value distribution chart.
#[derive(IntoElement)]
pub struct Histogram {
    label: String,
    summary: String,
    series: Vec<Series>,
    shadows_clipped: bool,
    highlights_clipped: bool,
    height: f32,
    overlay: bool,
    bare: bool,
    channel_colors: Option<[Rgba; 3]>,
}

impl Histogram {
    /// Create an empty histogram with an accessible name and textual summary.
    pub fn new(label: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            summary: summary.into(),
            series: Vec::new(),
            shadows_clipped: false,
            highlights_clipped: false,
            height: 78.0,
            overlay: false,
            bare: false,
            channel_colors: None,
        }
    }

    /// Draw every series over the others in one plot, on a shared scale, instead of one row
    /// per series.
    pub fn overlay(mut self, overlay: bool) -> Self {
        self.overlay = overlay;
        self
    }

    /// Drop the card (border, padding, shadow, fill) and the series legends, for a host that
    /// places the plot in its own panel.
    pub fn bare(mut self, bare: bool) -> Self {
        self.bare = bare;
        self
    }

    /// Data colours for the red, green and blue series, instead of the semantic tokens.
    pub fn channel_colors(mut self, red: Rgba, green: Rgba, blue: Rgba) -> Self {
        self.channel_colors = Some([red, green, blue]);
        self
    }

    /// Replace the visualization with one luminance distribution.
    pub fn luminance(mut self, values: impl Into<Vec<f32>>) -> Self {
        self.series = vec![Series {
            label: "Luminance".into(),
            values: values.into(),
            color: SeriesColor::Accent,
        }];
        self
    }

    /// Replace the visualization with red, green, and blue distributions.
    pub fn rgb(
        mut self,
        red: impl Into<Vec<f32>>,
        green: impl Into<Vec<f32>>,
        blue: impl Into<Vec<f32>>,
    ) -> Self {
        self.series = vec![
            Series { label: "Red".into(), values: red.into(), color: SeriesColor::Danger },
            Series { label: "Green".into(), values: green.into(), color: SeriesColor::Success },
            Series { label: "Blue".into(), values: blue.into(), color: SeriesColor::Warning },
        ];
        self
    }

    /// Set shadow and highlight clipping indicators.
    pub fn clipping(mut self, shadows: bool, highlights: bool) -> Self {
        self.shadows_clipped = shadows;
        self.highlights_clipped = highlights;
        self
    }

    /// Set chart plot height in logical pixels. Defaults to 78px to match the established Laika
    /// histogram footprint; hosts may choose a different size for their layout.
    pub fn height(mut self, height: f32) -> Self {
        if height.is_finite() && height > 0.0 {
            self.height = height;
        }
        self
    }
}

fn safe_bin(value: f32) -> f32 {
    if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 }
}

/// The shared scale of an overlay plot: the tallest bin that isn't a series' first or last, so a
/// spike of clipped values at either end doesn't flatten everything else. Series too short to
/// have interior bins use their tallest bin.
fn overlay_peak(series: &[Series]) -> f32 {
    series
        .iter()
        .flat_map(|s| {
            let n = s.values.len();
            let interior = if n > 2 { 1..n - 1 } else { 0..n };
            s.values[interior].iter().copied().map(safe_bin)
        })
        .fold(0.0_f32, f32::max)
}

fn series_color(series: &Series, theme: &Theme, channel_colors: Option<[Rgba; 3]>) -> Rgba {
    match (series.color, channel_colors) {
        (SeriesColor::Danger, Some([red, ..])) => red,
        (SeriesColor::Success, Some([_, green, _])) => green,
        (SeriesColor::Warning, Some([.., blue])) => blue,
        (SeriesColor::Accent, _) => theme.colors.accent,
        (SeriesColor::Success, None) => theme.colors.success,
        (SeriesColor::Warning, None) => theme.colors.warning,
        (SeriesColor::Danger, None) => theme.colors.danger,
    }
}

/// Every series in one plot: quarter grid lines, then each series' bins as translucent bars.
fn overlay_plot(
    series: Vec<Series>,
    channel_colors: Option<[Rgba; 3]>,
    height: f32,
    theme: &Theme,
) -> gpui::Div {
    let line = border_role(theme);
    let peak = overlay_peak(&series);
    let translucent = series.len() > 1;
    let mut plot = div()
        .relative()
        .h(px(height))
        .w_full()
        .overflow_hidden()
        .border_b(px(theme.borders.hairline))
        .border_color(line);
    for quarter in 1..4 {
        plot = plot.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(quarter as f32 / 4.0))
                .w(px(theme.borders.hairline))
                .bg(line),
        );
    }
    for series in series {
        let color = series_color(&series, theme, channel_colors);
        let color = if translucent { Rgba { a: color.a * 0.55, ..color } } else { color };
        let mut bars = div().absolute().inset_0().flex().items_end();
        for value in series.values {
            let normalized = if peak > 0.0 { (safe_bin(value) / peak).min(1.0) } else { 0.0 };
            bars = bars.child(div().flex_1().h(relative(normalized)).bg(color));
        }
        plot = plot.child(bars);
    }
    plot
}

impl RenderOnce for Histogram {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let line = border_role(&theme);
        let mut panel = div()
            .id("mkit-histogram")
            .role(gpui::accesskit::Role::Image)
            .aria_label(self.label)
            .aria_description(self.summary)
            .w_full()
            .flex()
            .flex_col()
            .gap(px(theme.spacing.xsmall))
            .when(!self.bare, |panel| {
                panel
                    .p(px(theme.spacing.small))
                    .rounded(px(theme.radii.large))
                    .border(px(theme.borders.hairline))
                    .border_color(line)
                    .bg(theme.colors.background)
                    .shadow(vec![box_shadow(theme.shadows.small)])
            });

        if self.shadows_clipped || self.highlights_clipped {
            let indicator = |color: Rgba, label: &'static str| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme.spacing.xsmall))
                    .child(
                        div()
                            .flex_none()
                            .size(px(theme.spacing.small))
                            .rounded(px(theme.radii.pill))
                            .bg(color),
                    )
                    .child(
                        div()
                            .text_color(theme.colors.text)
                            .text_size(px(theme.typography.caption))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(label),
                    )
            };
            let mut status = div().flex().items_center().gap(px(theme.spacing.medium));
            if self.shadows_clipped {
                status = status.child(indicator(theme.colors.warning, "Shadows clipped"));
            }
            if self.highlights_clipped {
                status = status.child(indicator(theme.colors.danger, "Highlights clipped"));
            }
            panel = panel.child(status);
        }

        let chart_height = if self.series.len() > 1 {
            (self.height - theme.spacing.small * 2.0).max(1.0) / self.series.len() as f32
        } else {
            self.height
        };
        if self.series.is_empty() {
            panel = panel.child(div().h(px(self.height)).w_full());
        }
        if self.overlay && !self.series.is_empty() {
            return panel.child(overlay_plot(
                self.series,
                self.channel_colors,
                self.height,
                &theme,
            ));
        }
        let (bare, channel_colors) = (self.bare, self.channel_colors);
        for series in self.series {
            let color = series_color(&series, &theme, channel_colors);
            let max = series.values.iter().copied().map(safe_bin).fold(0.0_f32, f32::max);
            let mut bars = div()
                .h(px(chart_height))
                .w_full()
                .flex()
                .items_end()
                .gap(px(theme.borders.hairline))
                .border_b(px(theme.borders.hairline))
                .border_color(line)
                .when(series.values.is_empty(), |el| el.items_center());
            for value in series.values {
                let normalized = if max > 0.0 { safe_bin(value) / max } else { 0.0 };
                bars = bars.child(div().flex_1().h(relative(normalized)).bg(color));
            }
            let row = div()
                .flex()
                .items_center()
                .gap(px(theme.spacing.small))
                .when(!bare, |row| {
                    row.child(
                        div()
                            .min_w(px(theme.typography.caption * 6.5))
                            .text_size(px(theme.typography.caption))
                            .text_color(theme.colors.text_muted)
                            .child(series.label),
                    )
                })
                .child(bars);
            panel = panel.child(row);
        }
        panel
    }
}

// ---------------------------------------------------------------- interactive view

pub const KEY_CONTEXT: &str = "Histogram";
actions!(
    histogram,
    [NextRegion, PreviousRegion, NudgeUp, NudgeDown, NudgeUpLarge, NudgeDownLarge, ResetRegion]
);

pub fn default_key_bindings() -> [KeyBinding; 7] {
    [
        KeyBinding::new("right", NextRegion, Some(KEY_CONTEXT)),
        KeyBinding::new("left", PreviousRegion, Some(KEY_CONTEXT)),
        KeyBinding::new("up", NudgeUp, Some(KEY_CONTEXT)),
        KeyBinding::new("down", NudgeDown, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-up", NudgeUpLarge, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-down", NudgeDownLarge, Some(KEY_CONTEXT)),
        KeyBinding::new("r", ResetRegion, Some(KEY_CONTEXT)),
    ]
}

/// A named span of the value axis that the host edits something through, such as Shadows.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    pub id: String,
    pub label: String,
    /// Where it starts and ends, as fractions of the plot width.
    pub start: f32,
    pub end: f32,
    /// The value it stands for, as text, for the readout and assistive technology.
    pub value_text: String,
    tooltip: Option<String>,
}

impl Region {
    pub fn new(id: impl Into<String>, label: impl Into<String>, start: f32, end: f32) -> Self {
        let clamp = |v: f32| {
            if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
        };
        let (start, end) = (clamp(start), clamp(end));
        Self {
            id: id.into(),
            label: label.into(),
            start: start.min(end),
            end: start.max(end),
            value_text: String::new(),
            tooltip: None,
        }
    }

    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn value_text(mut self, text: impl Into<String>) -> Self {
        self.value_text = text.into();
        self
    }
}

/// Which end of the range a clipping indicator is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clip {
    Shadows,
    Highlights,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragPhase {
    Started,
    Moved,
    Ended,
}

/// The pointer entered a region (its id), or left the regions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegionHovered(pub Option<String>);

/// A drag on a region. `delta` is the horizontal travel since the press as a fraction of the
/// plot width, right positive; the host maps it to a change from the value at `Started`.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionDragged {
    pub id: String,
    pub phase: DragPhase,
    pub delta: f32,
}

/// The keyboard asked for the active region's value to go up or down by `steps`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegionNudged {
    pub id: String,
    pub steps: i32,
}

/// A double-click, or R, asked for this region's value to be reset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegionReset(pub String);

/// A clipping indicator was clicked. The host decides what that shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClippingToggled(pub Clip);

impl EventEmitter<RegionHovered> for InteractiveHistogram {}
impl EventEmitter<RegionDragged> for InteractiveHistogram {}
impl EventEmitter<RegionNudged> for InteractiveHistogram {}
impl EventEmitter<RegionReset> for InteractiveHistogram {}
impl EventEmitter<ClippingToggled> for InteractiveHistogram {}

/// A histogram that is also a control: its regions can be hovered, dragged and nudged, and its
/// clipping indicators clicked. It reports those as events and shows only what the host sets.
pub struct InteractiveHistogram {
    label: String,
    summary: String,
    series: Vec<Series>,
    channel_colors: Option<[Rgba; 3]>,
    clip_colors: Option<[Rgba; 2]>,
    clip_tooltips: Option<[String; 2]>,
    height: f32,
    regions: Vec<Region>,
    clipped: (bool, bool),
    clipping_shown: (bool, bool),
    caption: Option<String>,
    hovered: Option<usize>,
    active: usize,
    /// The region being dragged and the window x where the press landed.
    drag: Option<(usize, f32)>,
    plot_width: f32,
    focus: Option<FocusHandle>,
}

impl InteractiveHistogram {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            summary: String::new(),
            series: Vec::new(),
            channel_colors: None,
            clip_colors: None,
            clip_tooltips: None,
            height: 78.0,
            regions: Vec::new(),
            clipped: (false, false),
            clipping_shown: (false, false),
            caption: None,
            hovered: None,
            active: 0,
            drag: None,
            plot_width: 0.0,
            focus: None,
        }
    }

    /// Plot height in logical pixels (78 by default, as for [`Histogram`]).
    pub fn height(mut self, height: f32) -> Self {
        if height.is_finite() && height > 0.0 {
            self.height = height;
        }
        self
    }

    /// Data colours for the red, green and blue series.
    pub fn channel_colors(mut self, red: Rgba, green: Rgba, blue: Rgba) -> Self {
        self.channel_colors = Some([red, green, blue]);
        self
    }

    /// Data colours for the shadow and highlight clipping indicators.
    pub fn clip_colors(mut self, shadows: Rgba, highlights: Rgba) -> Self {
        self.clip_colors = Some([shadows, highlights]);
        self
    }

    pub fn clip_tooltips(mut self, shadows: String, highlights: String) -> Self {
        self.clip_tooltips = Some([shadows, highlights]);
        self
    }

    pub fn set_clip_tooltips(&mut self, tooltips: [String; 2], cx: &mut Context<Self>) {
        if self.clip_tooltips.as_ref() != Some(&tooltips) {
            self.clip_tooltips = Some(tooltips);
            cx.notify();
        }
    }

    pub fn set_clip_colors(&mut self, shadows: Rgba, highlights: Rgba, cx: &mut Context<Self>) {
        let colors = [shadows, highlights];
        if self.clip_colors != Some(colors) {
            self.clip_colors = Some(colors);
            cx.notify();
        }
    }

    pub fn set_summary(&mut self, summary: impl Into<String>, cx: &mut Context<Self>) {
        let summary = summary.into();
        if summary != self.summary {
            self.summary = summary;
            cx.notify();
        }
    }

    pub fn set_rgb(
        &mut self,
        red: impl Into<Vec<f32>>,
        green: impl Into<Vec<f32>>,
        blue: impl Into<Vec<f32>>,
        cx: &mut Context<Self>,
    ) {
        let series = Histogram::new("", "").rgb(red, green, blue).series;
        // Hosts may set the same data every frame.
        if series != self.series {
            self.series = series;
            cx.notify();
        }
    }

    pub fn set_luminance(&mut self, values: impl Into<Vec<f32>>, cx: &mut Context<Self>) {
        let series = Histogram::new("", "").luminance(values).series;
        if series != self.series {
            self.series = series;
            cx.notify();
        }
    }

    /// Replace the regions. The active region stays the same position where it can.
    pub fn set_regions(&mut self, regions: Vec<Region>, cx: &mut Context<Self>) {
        if regions == self.regions {
            return;
        }
        // A different set of regions ends whatever the pointer was doing with the old ones.
        let same_shape = regions.len() == self.regions.len()
            && regions.iter().zip(&self.regions).all(|(a, b)| a.id == b.id);
        if !same_shape {
            self.hovered = None;
            self.drag = None;
            self.active = self.active.min(regions.len().saturating_sub(1));
        }
        self.regions = regions;
        cx.notify();
    }

    /// Whether the shadows and the highlights are clipped.
    pub fn set_clipping(&mut self, shadows: bool, highlights: bool, cx: &mut Context<Self>) {
        if self.clipped != (shadows, highlights) {
            self.clipped = (shadows, highlights);
            cx.notify();
        }
    }

    /// Whether the host is showing its shadow and highlight clipping overlays.
    pub fn set_clipping_shown(&mut self, shadows: bool, highlights: bool, cx: &mut Context<Self>) {
        if self.clipping_shown != (shadows, highlights) {
            self.clipping_shown = (shadows, highlights);
            cx.notify();
        }
    }

    /// Text for the readout line when no region is hovered or keyboard-active.
    pub fn set_caption(&mut self, caption: Option<String>, cx: &mut Context<Self>) {
        if self.caption != caption {
            self.caption = caption;
            cx.notify();
        }
    }

    pub fn regions(&self) -> &[Region] {
        &self.regions
    }

    /// The region under the pointer, or being dragged.
    pub fn hovered_region(&self) -> Option<&Region> {
        self.drag.map(|(index, _)| index).or(self.hovered).and_then(|index| self.regions.get(index))
    }

    /// The region the keyboard acts on.
    pub fn active_region(&self) -> Option<&Region> {
        self.regions.get(self.active)
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    fn set_hovered(&mut self, index: usize, hovered: bool, cx: &mut Context<Self>) {
        // Leaving one region after entering the next mustn't clear the new one.
        let next = if hovered {
            Some(index)
        } else if self.hovered == Some(index) {
            None
        } else {
            return;
        };
        if self.hovered != next {
            self.hovered = next;
            if self.drag.is_none() {
                cx.emit(RegionHovered(
                    next.and_then(|i| self.regions.get(i)).map(|r| r.id.clone()),
                ));
            }
            cx.notify();
        }
    }

    fn region_down(&mut self, index: usize, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(region) = self.regions.get(index) else {
            return;
        };
        let id = region.id.clone();
        self.active = index;
        if event.click_count >= 2 {
            self.drag = None;
            cx.emit(RegionReset(id));
        } else {
            self.drag = Some((index, f32::from(event.position.x)));
            cx.emit(RegionDragged { id, phase: DragPhase::Started, delta: 0.0 });
        }
        cx.notify();
    }

    fn drag_delta(&self, x: Pixels) -> Option<(String, f32)> {
        let (index, origin) = self.drag?;
        let region = self.regions.get(index)?;
        let width = if self.plot_width > 0.0 { self.plot_width } else { 1.0 };
        Some((region.id.clone(), (f32::from(x) - origin) / width))
    }

    fn pointer_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.drag.is_none() {
            return;
        }
        // The button came up somewhere this view never saw.
        if event.pressed_button != Some(MouseButton::Left) {
            return self.end_drag(event.position.x, cx);
        }
        if let Some((id, delta)) = self.drag_delta(event.position.x) {
            cx.emit(RegionDragged { id, phase: DragPhase::Moved, delta });
        }
    }

    fn end_drag(&mut self, x: Pixels, cx: &mut Context<Self>) {
        if let Some((id, delta)) = self.drag_delta(x) {
            cx.emit(RegionDragged { id, phase: DragPhase::Ended, delta });
        }
        self.drag = None;
        cx.notify();
    }

    fn step_active(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.regions.is_empty() {
            return;
        }
        let next = if forward {
            (self.active + 1).min(self.regions.len() - 1)
        } else {
            self.active.saturating_sub(1)
        };
        if next != self.active {
            self.active = next;
            cx.notify();
        }
    }

    fn nudge(&mut self, steps: i32, cx: &mut Context<Self>) {
        if let Some(region) = self.regions.get(self.active) {
            cx.emit(RegionNudged { id: region.id.clone(), steps });
        }
    }

    fn next_region(&mut self, _: &NextRegion, _: &mut Window, cx: &mut Context<Self>) {
        self.step_active(true, cx);
    }
    fn previous_region(&mut self, _: &PreviousRegion, _: &mut Window, cx: &mut Context<Self>) {
        self.step_active(false, cx);
    }
    fn nudge_up(&mut self, _: &NudgeUp, _: &mut Window, cx: &mut Context<Self>) {
        self.nudge(1, cx);
    }
    fn nudge_down(&mut self, _: &NudgeDown, _: &mut Window, cx: &mut Context<Self>) {
        self.nudge(-1, cx);
    }
    fn nudge_up_large(&mut self, _: &NudgeUpLarge, _: &mut Window, cx: &mut Context<Self>) {
        self.nudge(10, cx);
    }
    fn nudge_down_large(&mut self, _: &NudgeDownLarge, _: &mut Window, cx: &mut Context<Self>) {
        self.nudge(-10, cx);
    }
    fn reset_region(&mut self, _: &ResetRegion, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(region) = self.regions.get(self.active) {
            cx.emit(RegionReset(region.id.clone()));
        }
    }
}

impl Focusable for InteractiveHistogram {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.focus.clone().unwrap_or_else(|| cx.focus_handle())
    }
}

impl Render for InteractiveHistogram {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let line = border_role(&theme);
        let interactive = !self.regions.is_empty();
        let focus =
            self.focus.get_or_insert_with(|| cx.focus_handle()).clone().tab_stop(interactive);
        let focused = interactive && focus.is_focused(window);
        let dragging = self.drag.map(|(index, _)| index);
        let entity = cx.entity();

        let mut chart = Histogram::new(self.label.clone(), self.summary.clone())
            .overlay(true)
            .bare(true)
            .height(self.height);
        chart.series = self.series.clone();
        chart.channel_colors = self.channel_colors;

        let regions = self.regions.iter().enumerate().map(|(index, region)| {
            let highlighted = dragging == Some(index) || (focused && self.active == index);
            let hovered = dragging.is_none() && self.hovered == Some(index);
            let id = region.id.clone();
            div()
                .id(("mkit-histogram-region", index))
                .debug_selector(move || format!("mkit-histogram-region-{id}"))
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(region.start))
                .w(relative(region.end - region.start))
                .cursor(CursorStyle::ResizeLeftRight)
                .role(gpui::accesskit::Role::Slider)
                .aria_label(region.label.clone())
                .aria_value(region.value_text.clone())
                .when_some(region.tooltip.clone(), |el, tip| {
                    #[cfg(feature = "tooltip")]
                    return crate::tooltip::Tooltip::attach(el, tip);
                    #[cfg(not(feature = "tooltip"))]
                    return el.aria_description(tip);
                })
                .when(hovered, |el| el.bg(Rgba { a: 0.06, ..theme.colors.text }))
                .when(highlighted, |el| el.bg(Rgba { a: 0.12, ..theme.colors.text }))
                .when(focused && self.active == index, |el| {
                    el.border(px(theme.borders.regular)).border_color(theme.colors.focus)
                })
                .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                    view.set_hovered(index, *hovered, cx)
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                        if let Some(focus) = &view.focus {
                            focus.focus(window, cx);
                        }
                        view.region_down(index, event, cx);
                    }),
                )
        });

        let clip_colors = self.clip_colors.unwrap_or([theme.colors.warning, theme.colors.danger]);
        let toggle = |clip: Clip, clipped: bool, shown: bool, color: Rgba| {
            let (name, selector, what) = match clip {
                Clip::Shadows => ("Show shadow clipping", "mkit-histogram-clip-shadows", "Shadows"),
                Clip::Highlights => {
                    ("Show highlight clipping", "mkit-histogram-clip-highlights", "Highlights")
                }
            };
            div()
                .id(selector)
                .debug_selector(move || selector.to_owned())
                .absolute()
                .top(px(theme.spacing.xsmall))
                .when(clip == Clip::Shadows, |el| el.left(px(theme.spacing.xsmall)))
                .when(clip == Clip::Highlights, |el| el.right(px(theme.spacing.xsmall)))
                .size(px(theme.spacing.large))
                .rounded(px(theme.radii.small))
                .cursor_pointer()
                .border(px(theme.borders.regular))
                .border_color(if shown { theme.colors.focus } else { line })
                .bg(if clipped { color } else { theme.colors.background })
                .role(gpui::accesskit::Role::Button)
                .aria_label(name)
                .aria_description(if clipped {
                    format!("{what} are clipped")
                } else {
                    format!("{what} are not clipped")
                })
                .aria_toggled(if shown {
                    gpui::accesskit::Toggled::True
                } else {
                    gpui::accesskit::Toggled::False
                })
                .when_some(
                    self.clip_tooltips
                        .as_ref()
                        .map(|tips| tips[usize::from(clip == Clip::Highlights)].clone()),
                    |el, tip| {
                        #[cfg(feature = "tooltip")]
                        return crate::tooltip::Tooltip::attach(el, tip);
                        #[cfg(not(feature = "tooltip"))]
                        return el.aria_description(tip);
                    },
                )
                // A press here mustn't start a drag on the region underneath.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ClippingToggled(clip))))
        };

        // The readout: the region under the pointer, else the keyboard's, else the caption.
        let shown_region =
            self.hovered_region().or_else(|| focused.then(|| self.active_region()).flatten());
        let readout = match shown_region {
            Some(region) => div()
                .flex()
                .justify_between()
                .gap(px(theme.spacing.small))
                .child(div().text_color(theme.colors.text).child(region.label.clone()))
                .child(div().text_color(theme.colors.text_muted).child(region.value_text.clone())),
            None => div()
                .text_color(theme.colors.text_muted)
                .child(self.caption.clone().unwrap_or_default()),
        };

        div()
            .id(("mkit-interactive-histogram", cx.entity().entity_id()))
            .key_context(KEY_CONTEXT)
            .when(interactive, |el| el.track_focus(&focus))
            .role(gpui::accesskit::Role::Group)
            .aria_label(self.label.clone())
            .aria_description(self.summary.clone())
            .on_action(cx.listener(Self::next_region))
            .on_action(cx.listener(Self::previous_region))
            .on_action(cx.listener(Self::nudge_up))
            .on_action(cx.listener(Self::nudge_down))
            .on_action(cx.listener(Self::nudge_up_large))
            .on_action(cx.listener(Self::nudge_down_large))
            .on_action(cx.listener(Self::reset_region))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(theme.spacing.xsmall))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(self.height))
                    .rounded(px(theme.radii.small))
                    .overflow_hidden()
                    .bg(theme.colors.background)
                    .child(chart)
                    .child(
                        div()
                            .id("mkit-histogram-plot")
                            .debug_selector(|| "mkit-histogram-plot".to_owned())
                            .absolute()
                            .inset_0()
                            .on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                                // Leaving the plot altogether clears whatever region was left lit.
                                if !hovered && view.hovered.is_some() && view.drag.is_none() {
                                    view.hovered = None;
                                    cx.emit(RegionHovered(None));
                                    cx.notify();
                                }
                            }))
                            .children(regions),
                    )
                    .child(toggle(
                        Clip::Shadows,
                        self.clipped.0,
                        self.clipping_shown.0,
                        clip_colors[0],
                    ))
                    .child(toggle(
                        Clip::Highlights,
                        self.clipped.1,
                        self.clipping_shown.1,
                        clip_colors[1],
                    ))
                    .child(
                        // The plot's width, and the rest of a drag wherever the pointer goes.
                        canvas(
                            |_, _, _| (),
                            move |bounds: Bounds<Pixels>, (), window, cx| {
                                entity.update(cx, |view, _| {
                                    view.plot_width = f32::from(bounds.size.width)
                                });
                                let moved = entity.clone();
                                window.on_mouse_event(
                                    move |event: &MouseMoveEvent, phase, _, cx| {
                                        if phase == DispatchPhase::Capture {
                                            moved.update(cx, |view, cx| {
                                                view.pointer_move(event, cx)
                                            });
                                        }
                                    },
                                );
                                let up = entity.clone();
                                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                                    if phase == DispatchPhase::Capture
                                        && event.button == MouseButton::Left
                                    {
                                        up.update(cx, |view, cx| {
                                            if view.drag.is_some() {
                                                view.end_drag(event.position.x, cx);
                                            }
                                        });
                                    }
                                });
                            },
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "mkit-histogram-readout".to_owned())
                    .h(px(theme.typography.caption * 1.4))
                    .text_size(px(theme.typography.caption))
                    .overflow_hidden()
                    .child(readout),
            )
    }
}

#[cfg(test)]
mod interactive_tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext};
    use std::{cell::RefCell, rc::Rc};

    fn regions() -> Vec<Region> {
        vec![
            Region::new("blacks", "Blacks", 0.0, 0.1),
            Region::new("shadows", "Shadows", 0.1, 0.3),
            Region::new("exposure", "Exposure", 0.3, 0.7),
            Region::new("highlights", "Highlights", 0.7, 0.9).value_text("−20"),
            Region::new("whites", "Whites", 0.9, 1.0),
        ]
    }

    #[test]
    fn overlay_scales_to_the_tallest_interior_bin() {
        let series = Histogram::new("", "")
            .rgb(vec![1.0, 0.2, 0.4, 0.9], vec![0.0, 0.5, 0.1, 0.0], vec![0.3; 4])
            .series;
        assert_eq!(overlay_peak(&series), 0.5);
        // Too short to have an interior: the tallest bin.
        let short = Histogram::new("", "").luminance(vec![0.2, 0.8]).series;
        assert_eq!(overlay_peak(&short), 0.8);
        assert_eq!(overlay_peak(&[]), 0.0);
        // Regions are kept in order and inside the plot.
        let region = Region::new("x", "X", 1.4, -0.2);
        assert_eq!((region.start, region.end), (0.0, 1.0));
    }

    #[gpui::test]
    fn dragging_a_region_reports_travel_as_a_fraction_of_the_plot(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        let (view, visual) = cx.add_window_view(|_, cx| {
            let mut view = InteractiveHistogram::new("Histogram");
            view.set_regions(regions(), cx);
            view.set_rgb(vec![0.2; 16], vec![0.4; 16], vec![0.1; 16], cx);
            view
        });
        let drags = Rc::new(RefCell::new(Vec::new()));
        let hovers = Rc::new(RefCell::new(Vec::new()));
        let resets = Rc::new(RefCell::new(Vec::new()));
        let (d, h, r) = (drags.clone(), hovers.clone(), resets.clone());
        let _subscriptions = visual.update(|_, cx| {
            [
                cx.subscribe(&view, move |_, e: &RegionDragged, _| d.borrow_mut().push(e.clone())),
                cx.subscribe(&view, move |_, e: &RegionHovered, _| {
                    h.borrow_mut().push(e.0.clone())
                }),
                cx.subscribe(&view, move |_, e: &RegionReset, _| r.borrow_mut().push(e.0.clone())),
            ]
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let plot = visual.debug_bounds("mkit-histogram-plot").unwrap();
        let region = visual.debug_bounds("mkit-histogram-region-highlights").unwrap();
        assert!((f32::from(region.size.width) / f32::from(plot.size.width) - 0.2).abs() < 0.01);
        let x_at = |fraction: f32| plot.origin.x + px(f32::from(plot.size.width) * fraction);
        let y = plot.center().y;

        // Hover, then press in Highlights and drag a quarter of the plot to the left, past
        // the region and out of the view.
        visual.simulate_mouse_move(point(x_at(0.8), y), None, Modifiers::default());
        assert_eq!(*hovers.borrow(), vec![Some("highlights".to_string())]);
        visual.simulate_mouse_down(point(x_at(0.8), y), MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_move(
            point(x_at(0.7), y),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        visual.simulate_mouse_move(
            point(x_at(0.55), y + px(400.0)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        assert!(view.read_with(visual, |view, _| view.is_dragging()));
        visual.simulate_mouse_up(
            point(x_at(0.55), y + px(400.0)),
            MouseButton::Left,
            Modifiers::default(),
        );
        let events = drags.borrow().clone();
        assert_eq!(
            events.iter().map(|e| e.phase).collect::<Vec<_>>(),
            [DragPhase::Started, DragPhase::Moved, DragPhase::Moved, DragPhase::Ended]
        );
        assert!(events.iter().all(|e| e.id == "highlights"));
        assert_eq!(events[0].delta, 0.0);
        assert!(
            (events[1].delta + 0.1).abs() < 0.005 && (events[3].delta + 0.25).abs() < 0.005,
            "{events:?}"
        );
        assert!(!view.read_with(visual, |view, _| view.is_dragging()));
        // The press made it the keyboard's region too.
        assert_eq!(
            view.read_with(visual, |view, _| view.active_region().unwrap().id.clone()),
            "highlights"
        );

        // A double-click asks for a reset and starts no drag.
        let before = drags.borrow().len();
        visual.simulate_event(MouseDownEvent {
            position: point(x_at(0.2), y),
            button: MouseButton::Left,
            click_count: 2,
            ..Default::default()
        });
        visual.simulate_mouse_up(point(x_at(0.2), y), MouseButton::Left, Modifiers::default());
        assert_eq!(*resets.borrow(), vec!["shadows".to_string()]);
        assert_eq!(drags.borrow().len(), before);
    }

    #[gpui::test]
    fn keys_move_between_regions_and_ask_for_nudges(cx: &mut TestAppContext) {
        cx.update(|cx| {
            mkit_core::theme::set_shadcn_light_theme(cx);
            cx.bind_keys(default_key_bindings());
        });
        let (view, visual) = cx.add_window_view(|_, cx| {
            let mut view = InteractiveHistogram::new("Histogram");
            view.set_regions(regions(), cx);
            view
        });
        let nudges = Rc::new(RefCell::new(Vec::new()));
        let resets = Rc::new(RefCell::new(Vec::new()));
        let (n, r) = (nudges.clone(), resets.clone());
        let _subscriptions = visual.update(|_, cx| {
            [
                cx.subscribe(&view, move |_, e: &RegionNudged, _| {
                    n.borrow_mut().push((e.id.clone(), e.steps))
                }),
                cx.subscribe(&view, move |_, e: &RegionReset, _| {
                    r.borrow_mut().push((e.0.clone(), 0))
                }),
            ]
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.update(|window, cx| view.focus_handle(cx).focus(window, cx));
        visual.simulate_keystrokes("left right right up shift-down r");
        assert_eq!(
            view.read_with(visual, |view, _| view.active_region().unwrap().id.clone()),
            "exposure"
        );
        assert_eq!(
            *nudges.borrow(),
            vec![("exposure".to_string(), 1), ("exposure".to_string(), -10)]
        );
        assert_eq!(*resets.borrow(), vec![("exposure".to_string(), 0)]);
        // The ends hold.
        visual.simulate_keystrokes("right right right right");
        assert_eq!(
            view.read_with(visual, |view, _| view.active_region().unwrap().id.clone()),
            "whites"
        );
    }

    #[gpui::test]
    fn clipping_toggles_report_clicks_and_start_no_drag(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        let (view, visual) = cx.add_window_view(|_, cx| {
            let mut view = InteractiveHistogram::new("Histogram");
            view.set_regions(regions(), cx);
            view.set_clipping(false, true, cx);
            view
        });
        let toggles = Rc::new(RefCell::new(Vec::new()));
        let drags = Rc::new(RefCell::new(0));
        let (t, d) = (toggles.clone(), drags.clone());
        let _subscriptions = visual.update(|_, cx| {
            [
                cx.subscribe(&view, move |_, e: &ClippingToggled, _| t.borrow_mut().push(e.0)),
                cx.subscribe(&view, move |_, _: &RegionDragged, _| *d.borrow_mut() += 1),
            ]
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        for selector in ["mkit-histogram-clip-highlights", "mkit-histogram-clip-shadows"] {
            let bounds = visual.debug_bounds(selector).unwrap();
            visual.simulate_click(bounds.center(), Modifiers::default());
        }
        assert_eq!(*toggles.borrow(), vec![Clip::Highlights, Clip::Shadows]);
        assert_eq!(*drags.borrow(), 0);
        // The view shows what the host says, not what was clicked.
        assert_eq!(view.read_with(visual, |view, _| view.clipping_shown), (false, false));
    }
}

#[cfg(test)]
mod tests {
    use super::safe_bin;

    #[test]
    fn bins_are_finite_and_clamped() {
        assert_eq!(safe_bin(f32::NAN), 0.0);
        assert_eq!(safe_bin(f32::INFINITY), 0.0);
        assert_eq!(safe_bin(-1.0), 0.0);
        assert_eq!(safe_bin(0.4), 0.4);
        assert_eq!(safe_bin(2.0), 1.0);
    }
}
