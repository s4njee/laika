//! Stateful normalized tone-curve editor with channel selection and point editing.
extern crate gpui_pre as gpui;

use gpui_pre::{
    App, Bounds, Context, DispatchPhase, EventEmitter, FocusHandle, Focusable, HitboxBehavior,
    Hsla, IntoElement, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PathBuilder, Pixels, Point, Render, Rgba, SharedString, Subscription, Window, actions, canvas,
    div, point, prelude::*, px, relative, size,
};
use mkit_core::{
    contrast::{composite, relative_luminance},
    theme::{ShadowToken, Theme},
};

/// Resolved plot, handle and option colours; see the spec's "Theme tokens used" table.
#[derive(Clone, Copy)]
struct Look {
    /// Graph card border and grid lines (the shadcn "border" role).
    line: Rgba,
    reference: Rgba,
    curve: Rgba,
    /// Filled area behind the grid (`set_backdrop`); opaque.
    backdrop: Rgba,
    handle_fill: Rgba,
    handle_border: Rgba,
    /// `shadows.small`, halved when disabled; transparent in high contrast.
    shadow: ShadowToken,
    ring: Rgba,
    group_fill: Rgba,
    group_border: Option<Rgba>,
    option_fill: Rgba,
    option_border: Rgba,
    option_text: Rgba,
    option_muted_text: Rgba,
}
/// Mix `foreground` into `base` by `weight`, like CSS `color-mix(in srgb, ...)`.
fn mix(foreground: Rgba, base: Rgba, weight: f32) -> Rgba {
    composite(Rgba { a: weight, ..foreground }, Rgba { a: 1.0, ..base })
}
/// A disabled editor renders at 50% opacity as one layer, like the web look's `opacity: .5`.
/// GPUI applies element opacity to each painted part separately, so each colour is composited
/// opaque over `background` and then mixed 50% with it instead.
fn dim(color: Rgba, background: Rgba) -> Rgba {
    if color.a == 0. { color } else { mix(composite(color, background), background, 0.5) }
}
/// Share of the muted text colour mixed into the background for the backdrop area.
const BACKDROP_WEIGHT: f32 = 0.25;
/// `curve_color` is the caller's curve colour (`set_curve_color`); `None` is the theme accent.
fn look(t: &Theme, disabled: bool, curve_color: Option<Rgba>) -> Look {
    let c = t.colors;
    let accent = curve_color.unwrap_or(c.accent);
    if t.name == "high-contrast" {
        let (line, curve, handle_border, option_text, option_muted_text) = if disabled {
            (c.disabled, c.disabled, c.disabled, c.disabled, c.disabled)
        } else {
            (c.border, accent, accent, c.accent_text, c.text_muted)
        };
        let reference = if disabled { c.disabled } else { c.text_muted };
        return Look {
            line,
            reference,
            curve,
            backdrop: mix(reference, c.background, BACKDROP_WEIGHT),
            handle_fill: c.background,
            handle_border,
            shadow: t.shadows.small,
            ring: c.focus,
            group_fill: c.background,
            group_border: Some(line),
            option_fill: if disabled { c.background } else { c.accent },
            option_border: if disabled { c.disabled } else { c.accent },
            option_text,
            option_muted_text,
        };
    }
    let dark = relative_luminance(c.background) < 0.5;
    let muted = mix(c.text, c.background, if dark { 0.12 } else { 0.04 });
    // Selected fills stay opaque: GPUI drop shadows are not clipped to the element's outside.
    let (option_fill, option_border) = if dark {
        let input = c.text.opacity(0.15);
        (composite(input, muted), input)
    } else {
        (c.background, c.background.opacity(0.))
    };
    let look = Look {
        line: if dark { mix(c.text, c.background, 0.1) } else { c.border },
        reference: c.text_muted,
        curve: accent,
        backdrop: mix(c.text_muted, c.background, BACKDROP_WEIGHT),
        handle_fill: c.background,
        handle_border: accent,
        shadow: t.shadows.small,
        ring: c.focus.opacity(0.5),
        group_fill: muted,
        group_border: None,
        option_fill,
        option_border,
        option_text: c.text,
        option_muted_text: c.text_muted,
    };
    if !disabled {
        return look;
    }
    let bg = c.background;
    Look {
        line: dim(look.line, bg),
        reference: dim(look.reference, bg),
        curve: dim(look.curve, bg),
        backdrop: dim(look.backdrop, bg),
        handle_fill: dim(look.handle_fill, bg),
        handle_border: dim(look.handle_border, bg),
        shadow: ShadowToken {
            color: look.shadow.color.opacity(look.shadow.color.a * 0.5),
            ..look.shadow
        },
        group_fill: dim(look.group_fill, bg),
        option_fill: dim(look.option_fill, bg),
        option_border: dim(look.option_border, bg),
        option_text: dim(look.option_text, bg),
        option_muted_text: dim(look.option_muted_text, bg),
        ..look
    }
}
fn box_shadow(shadow: ShadowToken) -> gpui_pre::BoxShadow {
    gpui_pre::BoxShadow {
        color: shadow.color.into(),
        offset: point(px(shadow.x), px(shadow.y)),
        blur_radius: px(shadow.blur),
        spread_radius: px(shadow.spread),
        inset: false,
    }
}
/// shadcn/ui focus ring width, drawn outside the graph card or a selected handle.
const FOCUS_RING_WIDTH: f32 = 3.0;
fn focus_ring(color: Rgba) -> gpui_pre::BoxShadow {
    gpui_pre::BoxShadow {
        color: color.into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(FOCUS_RING_WIDTH),
        inset: false,
    }
}

pub const KEY_CONTEXT: &str = "CurveEditor";
pub const MAX_POINTS: usize = 64;
const MIN_X_GAP: f64 = 0.001;

actions!(
    curve_editor,
    [
        NudgeLeft,
        NudgeRight,
        NudgeUp,
        NudgeDown,
        FineLeft,
        FineRight,
        FineUp,
        FineDown,
        DeletePoint,
        NextChannel,
        PreviousChannel,
        LinearMode,
        SmoothMode
    ]
);

pub fn default_key_bindings() -> [KeyBinding; 13] {
    [
        KeyBinding::new("left", NudgeLeft, Some(KEY_CONTEXT)),
        KeyBinding::new("right", NudgeRight, Some(KEY_CONTEXT)),
        KeyBinding::new("up", NudgeUp, Some(KEY_CONTEXT)),
        KeyBinding::new("down", NudgeDown, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-left", FineLeft, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-right", FineRight, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-up", FineUp, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-down", FineDown, Some(KEY_CONTEXT)),
        KeyBinding::new("delete", DeletePoint, Some(KEY_CONTEXT)),
        KeyBinding::new("tab", NextChannel, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", PreviousChannel, Some(KEY_CONTEXT)),
        KeyBinding::new("l", LinearMode, Some(KEY_CONTEXT)),
        KeyBinding::new("s", SmoothMode, Some(KEY_CONTEXT)),
    ]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Interpolation {
    #[default]
    Linear,
    Smooth,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CurvePoint {
    pub x: f64,
    pub y: f64,
}

impl CurvePoint {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CurveChannel {
    pub name: String,
    pub points: Vec<CurvePoint>,
}

impl CurveChannel {
    pub fn new(name: impl Into<String>, points: Vec<CurvePoint>) -> Self {
        Self { name: name.into(), points: normalize_points(points) }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CurveChanged {
    pub channel: usize,
    pub points: Vec<CurvePoint>,
}
impl EventEmitter<CurveChanged> for CurveEditor {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelChanged(pub usize);
impl EventEmitter<ChannelChanged> for CurveEditor {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InterpolationChanged(pub Interpolation);
impl EventEmitter<InterpolationChanged> for CurveEditor {}

/// A proposed position for the region split at `index`. The editor never moves a split itself;
/// the owner applies the value with [`CurveEditor::set_splits`].
#[derive(Clone, Debug, PartialEq)]
pub struct SplitChanged {
    pub index: usize,
    pub value: f64,
}
impl EventEmitter<SplitChanged> for CurveEditor {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragPhase {
    Started,
    Moved,
    Ended,
}

/// Brackets a pointer drag of a point or a split handle: `Started` on the press (before that
/// press's `CurveChanged`, if it adds a point) and `Ended` on release. There is no `Moved`.
#[derive(Clone, Debug, PartialEq)]
pub struct PointDrag(pub DragPhase);
impl EventEmitter<PointDrag> for CurveEditor {}

/// A drag on the graph of a read-only editor. `x` is the normalized x where the press began and
/// `dy` the vertical travel since the press as a fraction of the graph height, up positive.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphDragged {
    pub phase: DragPhase,
    pub x: f64,
    pub dy: f64,
}
impl EventEmitter<GraphDragged> for CurveEditor {}

/// The pointer drag in progress.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    /// The selected point follows the pointer.
    Point,
    /// A split handle follows the pointer; `grab` is the pointer's x minus the split at the press.
    Split { index: usize, grab: f64 },
    /// Read-only graph drag from normalized `x`, pressed at window y `origin_y`; `dy` is the
    /// travel last reported.
    Graph { x: f64, origin_y: Pixels, dy: f64 },
}

pub struct CurveEditor {
    label: String,
    channels: Vec<CurveChannel>,
    active_channel: usize,
    interpolation: Interpolation,
    controlled: bool,
    disabled: bool,
    read_only: bool,
    free_endpoints: bool,
    toolbar: bool,
    height: Option<f32>,
    curve_color: Option<Rgba>,
    backdrop: Vec<f32>,
    samples: Option<Vec<f32>>,
    splits: Vec<f64>,
    split_focus: Vec<FocusHandle>,
    marker: Option<f64>,
    selected_point: Option<usize>,
    drag: Option<Drag>,
    bounds: Option<Bounds<Pixels>>,
    focus: Option<FocusHandle>,
    focus_subscription: Option<Subscription>,
}

impl CurveEditor {
    pub fn new(label: impl Into<String>, channels: Vec<CurveChannel>) -> Self {
        let mut channels = channels;
        if channels.is_empty() {
            channels.push(CurveChannel::new("Master", Vec::new()));
        }
        for channel in &mut channels {
            channel.points = normalize_points(std::mem::take(&mut channel.points));
        }
        Self {
            label: label.into(),
            channels,
            active_channel: 0,
            interpolation: Interpolation::Linear,
            controlled: false,
            disabled: false,
            read_only: false,
            free_endpoints: false,
            toolbar: true,
            height: None,
            curve_color: None,
            backdrop: Vec::new(),
            samples: None,
            splits: Vec::new(),
            split_focus: Vec::new(),
            marker: None,
            selected_point: None,
            drag: None,
            bounds: None,
            focus: None,
            focus_subscription: None,
        }
    }

    pub fn controlled(label: impl Into<String>, channels: Vec<CurveChannel>) -> Self {
        let mut editor = Self::new(label, channels);
        editor.controlled = true;
        editor
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn interpolation(mut self, mode: Interpolation) -> Self {
        self.interpolation = mode;
        self
    }
    /// Whether the channel tabs and the Linear/Smooth control render above the graph. `false`
    /// renders only the graph; channel and interpolation actions and setters still work.
    pub fn toolbar(mut self, show: bool) -> Self {
        self.toolbar = show;
        self
    }
    /// Graph height in logical pixels. The default is six `controls.large`.
    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }
    /// Make the first and last point ordinary points: they can be moved (not deleted), and
    /// [`Self::set_channel_points`] takes the full list including both ends. Points given to the
    /// constructor were normalized with `(0, 0)` and `(1, 1)` anchors and are left as they are.
    pub fn free_endpoints(mut self, free: bool) -> Self {
        self.free_endpoints = free;
        self
    }
    pub fn active_channel(&self) -> usize {
        self.active_channel
    }
    pub fn interpolation_mode(&self) -> Interpolation {
        self.interpolation
    }
    pub fn channels(&self) -> &[CurveChannel] {
        &self.channels
    }
    pub fn selected_point(&self) -> Option<usize> {
        self.selected_point
    }
    pub fn points(&self) -> &[CurvePoint] {
        &self.channels[self.active_channel].points
    }

    pub fn set_channel_points(
        &mut self,
        channel: usize,
        points: Vec<CurvePoint>,
        cx: &mut Context<Self>,
    ) {
        let free = self.free_endpoints;
        if let Some(target) = self.channels.get_mut(channel) {
            target.points = normalize_for(free, points);
            self.selected_point =
                self.selected_point.map(|i| i.min(target.points.len().saturating_sub(1)));
            cx.notify();
        }
    }
    pub fn select_channel(&mut self, channel: usize, cx: &mut Context<Self>) {
        if channel >= self.channels.len() || channel == self.active_channel {
            return;
        }
        self.active_channel = channel;
        self.selected_point = None;
        cx.notify();
        cx.emit(ChannelChanged(channel));
    }
    pub fn set_interpolation(&mut self, mode: Interpolation, cx: &mut Context<Self>) {
        if self.interpolation == mode {
            return;
        }
        self.interpolation = mode;
        cx.notify();
        cx.emit(InterpolationChanged(mode));
    }

    /// Stroke and handle colour of the curve; `None` is the theme accent.
    pub fn set_curve_color(&mut self, color: Option<Hsla>, cx: &mut Context<Self>) {
        self.curve_color = color.map(Rgba::from);
        cx.notify();
    }
    /// Heights in 0..1 at evenly spaced x from 0 to 1, painted as a filled, muted area behind the
    /// grid and curve. Empty paints nothing.
    pub fn set_backdrop(&mut self, values: Vec<f32>, cx: &mut Context<Self>) {
        self.backdrop = unit_series(values);
        cx.notify();
    }
    /// Paint the curve through these y values (0..1 at evenly spaced x from 0 to 1) instead of
    /// the editor's own interpolation. `None` or an empty list paints the editor's interpolation.
    pub fn set_samples(&mut self, samples: Option<Vec<f32>>, cx: &mut Context<Self>) {
        self.samples = samples.map(unit_series).filter(|samples| !samples.is_empty());
        cx.notify();
    }
    /// A read-only editor draws no point handles and cannot add, move or delete points, but is
    /// not dimmed and stays focusable. A left press in its graph emits [`GraphDragged`].
    pub fn set_read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        if self.read_only != read_only {
            self.read_only = read_only;
            self.drag = None;
            if read_only {
                self.selected_point = None;
            }
        }
        cx.notify();
    }
    /// Region boundaries in 0..1, ascending. Each is a hairline in the graph and a draggable
    /// handle on a strip beneath it. The editor only proposes moves through [`SplitChanged`].
    pub fn set_splits(&mut self, splits: Vec<f64>, cx: &mut Context<Self>) {
        self.splits = splits
            .into_iter()
            .map(|split| if split.is_finite() { split.clamp(0.0, 1.0) } else { 0.0 })
            .collect();
        if matches!(self.drag, Some(Drag::Split { index, .. }) if index >= self.splits.len()) {
            self.drag = None;
        }
        cx.notify();
    }
    /// A vertical hairline at `x` with a dot where it meets the painted curve.
    pub fn set_marker(&mut self, x: Option<f64>, cx: &mut Context<Self>) {
        self.marker = x.filter(|x| x.is_finite()).map(|x| x.clamp(0.0, 1.0));
        cx.notify();
    }
    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            self.drag = None;
            if let Some(focus) = self.focus.take() {
                self.focus = Some(focus.tab_stop(!disabled));
            }
        }
        cx.notify();
    }

    /// The painted curve's y at `x`: the host samples when set, else the editor's interpolation.
    fn curve_y(&self, x: f64) -> f64 {
        match &self.samples {
            Some(samples) => sample_series(samples, x),
            None => sample_curve(self.points(), self.interpolation, x),
        }
    }
    /// The range a point's x may take: between its neighbours with the minimum gap, or out to
    /// the graph edge for a free first or last point.
    fn x_range(points: &[CurvePoint], index: usize) -> (f64, f64) {
        let lower = if index == 0 { 0.0 } else { points[index - 1].x + MIN_X_GAP };
        let upper = if index + 1 >= points.len() { 1.0 } else { points[index + 1].x - MIN_X_GAP };
        (lower, upper)
    }
    /// Whether the point at `index` may be moved: interior points always, ends only when free.
    fn movable(&self, index: usize) -> bool {
        let len = self.points().len();
        index < len && (self.free_endpoints || (index > 0 && index + 1 < len))
    }
    /// The proposed position of split `index` at `value`: inside 0..1 and between its neighbours.
    fn split_proposal(&self, index: usize, value: f64) -> f64 {
        let lower = if index == 0 { 0.0 } else { self.splits[index - 1] + MIN_X_GAP };
        let upper = self.splits.get(index + 1).map_or(1.0, |next| next - MIN_X_GAP);
        value.max(lower).min(upper).clamp(0.0, 1.0)
    }
    fn nudge_split(&mut self, index: usize, delta: f64, cx: &mut Context<Self>) {
        if self.disabled || index >= self.splits.len() {
            return;
        }
        let value = self.split_proposal(index, self.splits[index] + delta);
        if value != self.splits[index] {
            cx.emit(SplitChanged { index, value });
        }
    }
    fn split_down(
        &mut self,
        index: usize,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled || index >= self.splits.len() {
            return;
        }
        let Some(bounds) = self.bounds else { return };
        let (x, _) = normalized(bounds, event.position);
        self.drag = Some(Drag::Split { index, grab: x - self.splits[index] });
        if let Some(focus) = self.split_focus.get(index) {
            window.focus(focus, cx);
        }
        cx.stop_propagation();
        cx.emit(PointDrag(DragPhase::Started));
        cx.notify();
    }
    /// End the drag in progress. `position` is where the button came up; without one (the
    /// release never reached this window) a graph drag ends at the travel it last reported.
    fn end_drag(&mut self, position: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Point | Drag::Split { .. }) => cx.emit(PointDrag(DragPhase::Ended)),
            Some(Drag::Graph { x, origin_y, dy }) => {
                let dy = match (position, self.bounds) {
                    (Some(position), Some(bounds)) => travel(bounds, origin_y, position.y),
                    _ => dy,
                };
                cx.emit(GraphDragged { phase: DragPhase::Ended, x, dy });
            }
            None => {}
        }
    }

    fn request_points(&mut self, points: Vec<CurvePoint>, cx: &mut Context<Self>) {
        if self.disabled || self.read_only {
            return;
        }
        let points = normalize_for(self.free_endpoints, points);
        if self.channels[self.active_channel].points == points {
            return;
        }
        if !self.controlled {
            self.channels[self.active_channel].points = points.clone();
            cx.notify();
        }
        cx.emit(CurveChanged { channel: self.active_channel, points });
    }
    fn set_mode(&mut self, mode: Interpolation, cx: &mut Context<Self>) {
        if self.disabled || self.interpolation == mode {
            return;
        }
        self.set_interpolation(mode, cx);
    }
    fn nudge(&mut self, dx: f64, dy: f64, cx: &mut Context<Self>) {
        let Some(index) = self.selected_point else { return };
        if self.disabled || self.read_only || !self.movable(index) {
            return;
        }
        let mut points = self.points().to_vec();
        let (lower, upper) = Self::x_range(&points, index);
        points[index].x = (points[index].x + dx).max(lower).min(upper);
        points[index].y = (points[index].y + dy).clamp(0.0, 1.0);
        self.request_points(points, cx);
    }
    fn delete_selected(&mut self, _: &DeletePoint, _: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.selected_point else { return };
        // The first and last point are never deleted, so a channel keeps at least two points.
        if self.disabled || self.read_only || index == 0 || index + 1 >= self.points().len() {
            return;
        }
        let mut points = self.points().to_vec();
        points.remove(index);
        self.selected_point = None;
        self.request_points(points, cx);
    }
    fn on_nudge_left(&mut self, _: &NudgeLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.nudge(-0.01, 0.0, cx);
    }
    fn on_nudge_right(&mut self, _: &NudgeRight, _: &mut Window, cx: &mut Context<Self>) {
        self.nudge(0.01, 0.0, cx);
    }
    fn on_nudge_up(&mut self, _: &NudgeUp, _: &mut Window, cx: &mut Context<Self>) {
        self.nudge(0.0, 0.01, cx);
    }
    fn on_nudge_down(&mut self, _: &NudgeDown, _: &mut Window, cx: &mut Context<Self>) {
        self.nudge(0.0, -0.01, cx);
    }
    fn on_fine_left(&mut self, _: &FineLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.nudge(-0.001, 0.0, cx);
    }
    fn on_fine_right(&mut self, _: &FineRight, _: &mut Window, cx: &mut Context<Self>) {
        self.nudge(0.001, 0.0, cx);
    }
    fn on_fine_up(&mut self, _: &FineUp, _: &mut Window, cx: &mut Context<Self>) {
        self.nudge(0.0, 0.001, cx);
    }
    fn on_fine_down(&mut self, _: &FineDown, _: &mut Window, cx: &mut Context<Self>) {
        self.nudge(0.0, -0.001, cx);
    }
    fn on_next_channel(&mut self, _: &NextChannel, _: &mut Window, cx: &mut Context<Self>) {
        if !self.disabled {
            self.select_channel((self.active_channel + 1) % self.channels.len(), cx);
        }
    }
    fn on_previous_channel(&mut self, _: &PreviousChannel, _: &mut Window, cx: &mut Context<Self>) {
        if !self.disabled {
            self.select_channel(
                (self.active_channel + self.channels.len() - 1) % self.channels.len(),
                cx,
            );
        }
    }
    fn on_linear(&mut self, _: &LinearMode, _: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(Interpolation::Linear, cx);
    }
    fn on_smooth(&mut self, _: &SmoothMode, _: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(Interpolation::Smooth, cx);
    }

    fn pointer_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled
            || (event.button != MouseButton::Left && event.button != MouseButton::Right)
        {
            return;
        }
        let Some(bounds) = self.bounds else { return };
        let (local_x, local_y) = normalized(bounds, event.position);
        if self.read_only {
            if event.button == MouseButton::Left {
                self.drag = Some(Drag::Graph { x: local_x, origin_y: event.position.y, dy: 0.0 });
                if let Some(focus) = self.focus.as_ref() {
                    window.focus(focus, cx);
                }
                cx.emit(GraphDragged { phase: DragPhase::Started, x: local_x, dy: 0.0 });
                cx.notify();
            }
            return;
        }
        let points = self.points().to_vec();
        let nearest = points
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                point_distance(**a, local_x, local_y)
                    .total_cmp(&point_distance(**b, local_x, local_y))
            })
            .map(|(i, p)| (i, point_distance(*p, local_x, local_y)));
        let hit_radius = 0.035_f64;
        if event.button == MouseButton::Right {
            if let Some((index, distance)) = nearest
                && distance <= hit_radius
                && index > 0
                && index + 1 < points.len()
            {
                let mut next = points.clone();
                next.remove(index);
                self.selected_point = None;
                self.request_points(next, cx);
            }
            return;
        }
        if let Some((index, distance)) = nearest
            && distance <= hit_radius
        {
            self.selected_point = Some(index);
            if self.movable(index) {
                self.drag = Some(Drag::Point);
                cx.emit(PointDrag(DragPhase::Started));
            }
        } else if points.len() < MAX_POINTS {
            let mut next = points.clone();
            let index = next.partition_point(|p| p.x < local_x);
            // With fixed anchors `index` is never past the last point, and a press at x = 0 has
            // no room before the first anchor. With free endpoints a press outside the first or
            // last point adds a new end, out to the graph edge.
            let lower = if index == 0 { 0.0 } else { next[index - 1].x + MIN_X_GAP };
            let upper = if index == next.len() { 1.0 } else { next[index].x - MIN_X_GAP };
            if lower > upper {
                return;
            }
            let x = local_x.clamp(lower, upper);
            next.insert(index, CurvePoint::new(x, local_y));
            self.selected_point = Some(index);
            self.drag = Some(Drag::Point);
            cx.emit(PointDrag(DragPhase::Started));
            self.request_points(next, cx);
        }
        if let Some(focus) = self.focus.as_ref() {
            window.focus(focus, cx);
        }
        cx.notify();
    }
    fn pointer_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        if !event.dragging() {
            // The button was released where no release event reached this window. The pointer
            // may have travelled anywhere since, so its position now says nothing.
            self.end_drag(None, cx);
            return;
        }
        let Some(bounds) = self.bounds else { return };
        let (x, y) = normalized(bounds, event.position);
        match drag {
            Drag::Point => {
                let Some(index) = self.selected_point else { return };
                if !self.movable(index) {
                    return;
                }
                let mut next = self.points().to_vec();
                let (lower, upper) = Self::x_range(&next, index);
                next[index].x = x.max(lower).min(upper);
                next[index].y = y;
                self.request_points(next, cx);
            }
            Drag::Split { index, grab } => {
                if index >= self.splits.len() {
                    return;
                }
                let value = self.split_proposal(index, x - grab);
                if value != self.splits[index] {
                    cx.emit(SplitChanged { index, value });
                }
            }
            Drag::Graph { x, origin_y, .. } => {
                let dy = travel(bounds, origin_y, event.position.y);
                self.drag = Some(Drag::Graph { x, origin_y, dy });
                cx.emit(GraphDragged { phase: DragPhase::Moved, x, dy });
            }
        }
    }
    fn pointer_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if event.button == MouseButton::Left {
            self.end_drag(Some(event.position), cx);
        }
    }
}

/// `position` as normalized graph coordinates, y up, clamped to the graph.
fn normalized(bounds: Bounds<Pixels>, position: Point<Pixels>) -> (f64, f64) {
    let x = (f32::from(position.x - bounds.origin.x) / f32::from(bounds.size.width)).clamp(0.0, 1.0)
        as f64;
    let y = 1.0
        - (f32::from(position.y - bounds.origin.y) / f32::from(bounds.size.height)).clamp(0.0, 1.0)
            as f64;
    (x, y)
}
/// Vertical travel from `from` to `to` as a fraction of the graph height, up positive, unclamped.
fn travel(bounds: Bounds<Pixels>, from: Pixels, to: Pixels) -> f64 {
    let height = f32::from(bounds.size.height);
    if height <= 0.0 { 0.0 } else { (f32::from(from - to) / height) as f64 }
}

impl Focusable for CurveEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone().expect("curve editor focus initialized during render")
    }
}

impl Render for CurveEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self
            .focus
            .get_or_insert_with(|| {
                let focus = cx.focus_handle().tab_stop(!self.disabled);
                self.focus_subscription = Some(cx.on_focus(&focus, window, |_, _, _| {}));
                focus
            })
            .clone();
        let theme = *cx.global::<Theme>();
        let active = self.active_channel;
        let channel_points = self.points().to_vec();
        let interpolation = self.interpolation;
        let disabled = self.disabled;
        let read_only = self.read_only;
        let selected = self.selected_point;
        let entity = cx.entity();
        let look = look(&theme, disabled, self.curve_color);
        let backdrop = self.backdrop.clone();
        let samples = self.samples.clone();
        let splits = self.splits.clone();
        let marker = self.marker.map(|x| (x, self.curve_y(x)));
        self.split_focus.truncate(splits.len());
        while self.split_focus.len() < splits.len() {
            self.split_focus.push(cx.focus_handle().tab_stop(true));
        }
        let focus_visible =
            !disabled && focus.is_focused(window) && window.last_input_was_keyboard();
        let transparent = theme.colors.background.opacity(0.);
        let option_height = theme.controls.small;
        let group = || {
            div()
                .flex()
                .p(px(theme.spacing.xsmall))
                .rounded(px(theme.radii.large))
                .bg(look.group_fill)
                .when_some(look.group_border, |el, color| {
                    el.border(px(theme.borders.hairline)).border_color(color)
                })
        };
        let option = |id: SharedString, label: SharedString, selected: bool| {
            let selector = format!("mkit-{id}");
            div()
                .id(id)
                .debug_selector(move || selector)
                .h(px(option_height))
                .px(px(theme.spacing.small))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(theme.radii.medium))
                .border(px(theme.borders.hairline))
                .border_color(if selected { look.option_border } else { transparent })
                .when(selected, |el| el.bg(look.option_fill).shadow(vec![box_shadow(look.shadow)]))
                .text_size(px(theme.typography.body))
                .font_weight(gpui_pre::FontWeight::MEDIUM)
                .whitespace_nowrap()
                .text_color(if selected { look.option_text } else { look.option_muted_text })
                .role(gpui_pre::accesskit::Role::Button)
                .aria_label(label.clone())
                .aria_description(if selected { "Selected" } else { "Not selected" })
                .child(label)
        };
        let mut tabs = group();
        for (index, channel) in self.channels.iter().enumerate() {
            tabs = tabs.child(
                option(
                    SharedString::from(format!("curve-channel-{index}")),
                    SharedString::from(channel.name.clone()),
                    index == active,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(
                        move |this: &mut Self,
                              _: &MouseDownEvent,
                              _: &mut Window,
                              cx: &mut Context<Self>| {
                            if !this.disabled {
                                this.select_channel(index, cx);
                            }
                        },
                    ),
                ),
            );
        }
        let mut mode = group();
        for (label, value) in [("Linear", Interpolation::Linear), ("Smooth", Interpolation::Smooth)]
        {
            mode = mode.child(
                option(
                    SharedString::from(format!("curve-mode-{}", label.to_lowercase())),
                    SharedString::from(label),
                    value == interpolation,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(
                        move |this: &mut Self,
                              _: &MouseDownEvent,
                              _: &mut Window,
                              cx: &mut Context<Self>| {
                            this.set_mode(value, cx)
                        },
                    ),
                ),
            );
        }
        let graph_h = self.height.unwrap_or(theme.controls.large * 6.0);
        let graph_entity = entity.clone();
        let mut graph = div()
            .id("curve-editor-graph")
            .debug_selector(|| "mkit-curve-editor-graph".into())
            .relative()
            .w_full()
            .h(px(graph_h))
            .rounded(px(theme.radii.large))
            .border(px(theme.borders.hairline))
            .border_color(if focus_visible { theme.colors.focus } else { look.line })
            .bg(theme.colors.background)
            .shadow(if focus_visible {
                vec![focus_ring(look.ring)]
            } else {
                vec![box_shadow(look.shadow)]
            })
            .role(gpui_pre::accesskit::Role::Group)
            .aria_label(format!("{} curve graph", self.channels[active].name))
            .aria_description(if read_only {
                "Drag up or down in the graph to adjust the curve."
            } else {
                "Click to add a point; drag to move; right click or Delete to remove a point. Arrow keys nudge the selected point."
            })
            .when(disabled, |el| el.a11y_synthetic_children(|b| b.parent_node().set_disabled()));
        let curve_points = channel_points.clone();
        let split_lines = splits.clone();
        graph = graph.child(
            // The plot area inside the card border; `mkit-curve-graph` gives tests its bounds.
            div().debug_selector(|| "mkit-curve-graph".into()).absolute().inset_0().child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        graph_entity.update(cx, |editor, _| editor.bounds = Some(bounds));
                        let origin = bounds.origin;
                        let width = bounds.size.width;
                        let height = bounds.size.height;
                        let at = |x: f64, y: f64| {
                            point(origin.x + width * x as f32, origin.y + height * (1.0 - y) as f32)
                        };
                        let hairline = |x: f64, window: &mut Window| {
                            let mut line = PathBuilder::stroke(px(theme.borders.hairline));
                            line.move_to(at(x, 1.0));
                            line.line_to(at(x, 0.0));
                            if let Ok(path) = line.build() {
                                window.paint_path(path, look.reference);
                            }
                        };
                        if backdrop.len() > 1 {
                            let last = (backdrop.len() - 1) as f64;
                            let mut area = PathBuilder::fill();
                            area.move_to(at(0.0, 0.0));
                            for (i, value) in backdrop.iter().enumerate() {
                                area.line_to(at(i as f64 / last, *value as f64));
                            }
                            area.line_to(at(1.0, 0.0));
                            area.close();
                            if let Ok(path) = area.build() {
                                window.paint_path(path, look.backdrop);
                            }
                        }
                        for i in 1..4 {
                            let x = origin.x + width * (i as f32 / 4.0);
                            let y = origin.y + height * (i as f32 / 4.0);
                            let mut vertical = PathBuilder::stroke(px(theme.borders.hairline));
                            vertical.move_to(point(x, origin.y));
                            vertical.line_to(point(x, origin.y + height));
                            if let Ok(path) = vertical.build() {
                                window.paint_path(path, look.line);
                            }
                            let mut horizontal = PathBuilder::stroke(px(theme.borders.hairline));
                            horizontal.move_to(point(origin.x, y));
                            horizontal.line_to(point(origin.x + width, y));
                            if let Ok(path) = horizontal.build() {
                                window.paint_path(path, look.line);
                            }
                        }
                        for split in &split_lines {
                            hairline(*split, window);
                        }
                        let mut reference = PathBuilder::stroke(px(theme.borders.hairline));
                        reference.move_to(origin + point(px(0.0), height));
                        reference.line_to(origin + point(width, px(0.0)));
                        if let Ok(path) = reference.build() {
                            window.paint_path(path, look.reference);
                        }
                        let mut curve = PathBuilder::stroke(px(theme.borders.strong));
                        match &samples {
                            // The host owns the interpolation: join its samples as given.
                            Some(samples) => {
                                let last = (samples.len() - 1).max(1) as f64;
                                for (i, y) in samples.iter().enumerate() {
                                    let at = at(i as f64 / last, *y as f64);
                                    if i == 0 {
                                        curve.move_to(at);
                                    } else {
                                        curve.line_to(at);
                                    }
                                }
                            }
                            None => {
                                let samples = 96;
                                for i in 0..=samples {
                                    let t = i as f64 / samples as f64;
                                    let y = sample_curve(&curve_points, interpolation, t);
                                    let at = point(
                                        origin.x + width * t as f32,
                                        origin.y + height * (1.0 - y) as f32,
                                    );
                                    if i == 0 {
                                        curve.move_to(at);
                                    } else {
                                        curve.line_to(at);
                                    }
                                }
                            }
                        }
                        if let Ok(path) = curve.build() {
                            window.paint_path(path, look.curve);
                        }
                        if let Some((x, y)) = marker {
                            hairline(x, window);
                            let dot = px(theme.spacing.small);
                            window.paint_quad(
                                gpui_pre::fill(
                                    Bounds::centered_at(at(x, y), size(dot, dot)),
                                    look.curve,
                                )
                                .corner_radii(dot / 2.0),
                            );
                        }
                        let down = graph_entity.clone();
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                            // The hitbox test respects occlusion, so a press on a popup painted
                            // over the graph does not reach the editor.
                            if phase == DispatchPhase::Capture
                                && hitbox.is_hovered_at(event.position, window)
                            {
                                down.update(cx, |editor, cx| {
                                    editor.bounds = Some(bounds);
                                    editor.pointer_down(event, window, cx);
                                });
                            }
                        });
                        let moved = graph_entity.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                moved.update(cx, |editor, cx| editor.pointer_move(event, cx));
                            }
                        });
                        let up = graph_entity.clone();
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                up.update(cx, |editor, cx| editor.pointer_up(event, cx));
                            }
                        });
                    },
                )
                .size_full(),
            ),
        );
        // Handles paint above the grid and curve so the curve never shows through a handle.
        // GPUI keeps an element's corner radius when it spreads a ring shadow, which would square
        // off a round handle's ring, so the selected ring is its own circle behind the handle.
        let handle_size = theme.controls.xsmall * 0.5;
        let ring_size = handle_size + FOCUS_RING_WIDTH * 2.0;
        let handles = if read_only { &[][..] } else { &channel_points[..] };
        for (i, p) in handles.iter().enumerate() {
            let ringed = selected == Some(i) && !disabled;
            graph = graph.child(
                div()
                    .id(SharedString::from(format!("curve-point-{i}")))
                    .debug_selector(move || format!("mkit-curve-point-{i}"))
                    .absolute()
                    .left(relative(p.x as f32))
                    .top(relative((1.0 - p.y) as f32))
                    .ml(px(-ring_size / 2.0))
                    .mt(px(-ring_size / 2.0))
                    .size(px(ring_size))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(theme.radii.pill))
                    .when(ringed, |el| el.bg(look.ring))
                    .role(gpui_pre::accesskit::Role::Button)
                    .aria_label(format!(
                        "{} point {}, input {:.3}, output {:.3}",
                        self.channels[active].name, i, p.x, p.y
                    ))
                    .child(
                        div()
                            .size(px(handle_size))
                            .flex_none()
                            .rounded(px(theme.radii.pill))
                            .bg(look.handle_fill)
                            .border(px(theme.borders.hairline))
                            .border_color(look.handle_border)
                            .when(!ringed, |el| el.shadow(vec![box_shadow(look.shadow)])),
                    ),
            );
        }
        // Region split handles sit on a strip directly beneath the graph, inset by the card
        // border so each handle is centred under its hairline in the plot.
        let strip = (!splits.is_empty()).then(|| {
            let strip_h = theme.spacing.large;
            let mut strip =
                div().relative().flex_none().h(px(strip_h)).mx(px(theme.borders.hairline));
            for (i, value) in splits.iter().copied().enumerate() {
                let handle_focus = self.split_focus[i].clone();
                let focused = !disabled
                    && handle_focus.is_focused(window)
                    && window.last_input_was_keyboard();
                strip = strip.child(
                    div()
                        .id(SharedString::from(format!("curve-split-{i}")))
                        .debug_selector(move || format!("mkit-curve-split-{i}"))
                        .when(!disabled, |el| el.track_focus(&handle_focus))
                        .absolute()
                        .top_0()
                        .left(relative(value as f32))
                        .ml(px(-strip_h / 2.0))
                        .size(px(strip_h))
                        .flex()
                        .items_center()
                        .justify_center()
                        .role(gpui_pre::accesskit::Role::Slider)
                        .aria_label(format!("Region split {}", i + 1))
                        .aria_orientation(gpui_pre::accesskit::Orientation::Horizontal)
                        .aria_numeric_value(value)
                        .aria_min_numeric_value(0.0)
                        .aria_max_numeric_value(1.0)
                        .when(disabled, |el| {
                            el.a11y_synthetic_children(|b| b.parent_node().set_disabled())
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                this.split_down(i, event, window, cx)
                            }),
                        )
                        .on_action(cx.listener(move |this, _: &NudgeLeft, _, cx| {
                            this.nudge_split(i, -0.01, cx)
                        }))
                        .on_action(cx.listener(move |this, _: &NudgeRight, _, cx| {
                            this.nudge_split(i, 0.01, cx)
                        }))
                        .on_action(cx.listener(move |this, _: &FineLeft, _, cx| {
                            this.nudge_split(i, -0.001, cx)
                        }))
                        .on_action(cx.listener(move |this, _: &FineRight, _, cx| {
                            this.nudge_split(i, 0.001, cx)
                        }))
                        // Vertical nudges and Delete belong to the selected point; a focused
                        // split handle swallows them so they don't edit the curve.
                        .on_action(|_: &NudgeUp, _, _| {})
                        .on_action(|_: &NudgeDown, _, _| {})
                        .on_action(|_: &FineUp, _, _| {})
                        .on_action(|_: &FineDown, _, _| {})
                        .on_action(|_: &DeletePoint, _, _| {})
                        .child(
                            div()
                                .w(px(theme.spacing.small))
                                .h(px(theme.spacing.medium))
                                .flex_none()
                                .rounded(px(theme.radii.small))
                                .bg(look.reference)
                                .border(px(theme.borders.hairline))
                                .border_color(if focused {
                                    theme.colors.focus
                                } else {
                                    look.reference
                                })
                                .when(focused, |el| el.shadow(vec![focus_ring(look.ring)])),
                        ),
                );
            }
            strip
        });
        div()
            .id("curve-editor")
            .key_context(KEY_CONTEXT)
            .track_focus(&focus)
            .flex()
            .flex_col()
            .gap(px(theme.spacing.small))
            .role(gpui_pre::accesskit::Role::Group)
            .aria_label(self.label.clone())
            .aria_description("Select a channel, then use arrow keys to adjust the selected point. Press Delete to remove an interior point.")
            .when(disabled, |el| el.aria_description("Unavailable"))
            .on_action(cx.listener(Self::on_nudge_left))
            .on_action(cx.listener(Self::on_nudge_right))
            .on_action(cx.listener(Self::on_nudge_up))
            .on_action(cx.listener(Self::on_nudge_down))
            .on_action(cx.listener(Self::on_fine_left))
            .on_action(cx.listener(Self::on_fine_right))
            .on_action(cx.listener(Self::on_fine_up))
            .on_action(cx.listener(Self::on_fine_down))
            .on_action(cx.listener(Self::delete_selected))
            .on_action(cx.listener(Self::on_next_channel))
            .on_action(cx.listener(Self::on_previous_channel))
            .on_action(cx.listener(Self::on_linear))
            .on_action(cx.listener(Self::on_smooth))
            .when(self.toolbar, |el| {
                el.child(div().flex().items_center().justify_between().child(tabs).child(mode))
            })
            .map(|el| match strip {
                Some(strip) => el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(theme.spacing.xsmall))
                        .child(graph)
                        .child(strip),
                ),
                None => el.child(graph),
            })
    }
}

fn point_distance(point: CurvePoint, x: f64, y: f64) -> f64 {
    ((point.x - x).powi(2) + (point.y - y).powi(2)).sqrt()
}

pub fn normalize_points(mut points: Vec<CurvePoint>) -> Vec<CurvePoint> {
    points.retain(|p| p.x.is_finite() && p.y.is_finite());
    for p in &mut points {
        p.x = p.x.clamp(0.0, 1.0);
        p.y = p.y.clamp(0.0, 1.0);
    }
    points.sort_by(|a, b| a.x.total_cmp(&b.x));
    let mut normalized = vec![CurvePoint::new(0.0, 0.0)];
    for p in points {
        if p.x <= MIN_X_GAP || p.x >= 1.0 - MIN_X_GAP {
            continue;
        }
        if p.x - normalized.last().unwrap().x < MIN_X_GAP {
            continue;
        }
        normalized.push(p);
    }
    normalized.push(CurvePoint::new(1.0, 1.0));
    normalized.truncate(MAX_POINTS - 1);
    if normalized.last().is_some_and(|p| p.x < 1.0) {
        normalized.push(CurvePoint::new(1.0, 1.0));
    }
    normalized
}

/// Normalize a full point list for an editor with free endpoints: nonfinite points are dropped,
/// coordinates are clamped to 0..1, points are sorted by x, and a point closer than the minimum
/// x gap to the previous kept point is dropped. The first and last point are kept as given (x may
/// be exactly 0.0 and 1.0). Fewer than two valid points fall back to `(0, 0)`, `(1, 1)`.
pub fn normalize_free_points(mut points: Vec<CurvePoint>) -> Vec<CurvePoint> {
    points.retain(|p| p.x.is_finite() && p.y.is_finite());
    for p in &mut points {
        p.x = p.x.clamp(0.0, 1.0);
        p.y = p.y.clamp(0.0, 1.0);
    }
    points.sort_by(|a, b| a.x.total_cmp(&b.x));
    let mut normalized: Vec<CurvePoint> = Vec::with_capacity(points.len());
    for p in points {
        if normalized.last().is_some_and(|last| p.x - last.x < MIN_X_GAP) {
            continue;
        }
        normalized.push(p);
    }
    normalized.truncate(MAX_POINTS);
    if normalized.len() < 2 {
        return vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)];
    }
    normalized
}
fn normalize_for(free_endpoints: bool, points: Vec<CurvePoint>) -> Vec<CurvePoint> {
    if free_endpoints { normalize_free_points(points) } else { normalize_points(points) }
}

/// Heights for the backdrop or host samples: clamped to 0..1, nonfinite as 0, and a single value
/// repeated so it spans the graph as a flat line.
fn unit_series(mut values: Vec<f32>) -> Vec<f32> {
    for value in &mut values {
        *value = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
    }
    if values.len() == 1 {
        values.push(values[0]);
    }
    values
}
/// Linear interpolation of evenly spaced `values` (x from 0 to 1) at `x`.
fn sample_series(values: &[f32], x: f64) -> f64 {
    let Some(last) = values.len().checked_sub(1) else { return x.clamp(0.0, 1.0) };
    let position = x.clamp(0.0, 1.0) * last as f64;
    let index = (position.floor() as usize).min(last);
    let next = (index + 1).min(last);
    let t = position - index as f64;
    values[index] as f64 * (1.0 - t) + values[next] as f64 * t
}

/// Sample the curve at `x`. Outside the first and last point's x the result is that point's y,
/// so a curve with free endpoints is flat below its first point and above its last.
pub fn sample_curve(points: &[CurvePoint], mode: Interpolation, x: f64) -> f64 {
    if points.len() < 2 {
        return x.clamp(0.0, 1.0);
    }
    let x = x.clamp(0.0, 1.0);
    let index = points.partition_point(|p| p.x < x).saturating_sub(1).min(points.len() - 2);
    let a = points[index];
    let b = points[index + 1];
    let width = (b.x - a.x).max(MIN_X_GAP);
    let t = ((x - a.x) / width).clamp(0.0, 1.0);
    match mode {
        Interpolation::Linear => a.y + (b.y - a.y) * t,
        Interpolation::Smooth => {
            let before = if index == 0 { a } else { points[index - 1] };
            let after = if index + 2 >= points.len() { b } else { points[index + 2] };
            let slope = (b.y - a.y) / width;
            let m0 = if index == 0 {
                slope
            } else {
                monotone_tangent((a.y - before.y) / (a.x - before.x), slope)
            };
            let m1 = if index + 2 >= points.len() {
                slope
            } else {
                monotone_tangent(slope, (after.y - b.y) / (after.x - b.x))
            };
            let t2 = t * t;
            let t3 = t2 * t;
            ((2.0 * t3 - 3.0 * t2 + 1.0) * a.y
                + (t3 - 2.0 * t2 + t) * width * m0
                + (-2.0 * t3 + 3.0 * t2) * b.y
                + (t3 - t2) * width * m1)
                .clamp(a.y.min(b.y), a.y.max(b.y))
        }
    }
}
fn monotone_tangent(left: f64, right: f64) -> f64 {
    if left.signum() != right.signum() || left == 0.0 || right == 0.0 {
        0.0
    } else {
        2.0 * left * right / (left + right)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ChannelChanged, CurveChanged, CurveChannel, CurveEditor, CurvePoint, Interpolation,
        InterpolationChanged, default_key_bindings, normalize_points, sample_curve,
    };
    use super::{DragPhase, GraphDragged, PointDrag, SplitChanged, normalize_free_points};
    use gpui_pre::{
        Bounds, Context, Entity, IntoElement, Pixels, Point, Render, Subscription,
        VisualTestContext, Window, div, prelude::*,
    };
    use gpui_pre::{Focusable, Modifiers, MouseButton, TestAppContext, point, px};
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn normalized_points_are_sorted_bounded_and_keep_anchors() {
        let points = normalize_points(vec![
            CurvePoint::new(0.7, 2.0),
            CurvePoint::new(0.3, -1.0),
            CurvePoint::new(0.3, 0.5),
        ]);
        assert_eq!(points.first(), Some(&CurvePoint::new(0.0, 0.0)));
        assert_eq!(points.last(), Some(&CurvePoint::new(1.0, 1.0)));
        assert_eq!(points[1], CurvePoint::new(0.3, 0.0));
        assert_eq!(points[2], CurvePoint::new(0.7, 1.0));
    }

    #[test]
    fn interpolation_is_bounded_and_modes_differ_between_points() {
        let points = normalize_points(vec![CurvePoint::new(0.3, 0.9), CurvePoint::new(0.7, 0.4)]);
        let linear = sample_curve(&points, Interpolation::Linear, 0.15);
        let smooth = sample_curve(&points, Interpolation::Smooth, 0.15);
        assert!((0.0..=1.0).contains(&smooth));
        assert_ne!(linear, smooth);
    }

    #[gpui_pre::test]
    fn keyboard_nudge_delete_and_pointer_add_move_delete_work(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let channels = vec![
            CurveChannel::new("Master", vec![CurvePoint::new(0.5, 0.5)]),
            CurveChannel::new("Red", vec![]),
        ];
        let (editor, visual) = cx.add_window_view(|_, _| CurveEditor::new("Tone curve", channels));
        let changes = Rc::new(RefCell::new(Vec::new()));
        let change_log = changes.clone();
        let _sub = visual.update(|_, app| {
            app.subscribe(&editor, move |_, event: &CurveChanged, _| {
                change_log.borrow_mut().push(event.clone())
            })
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.update(|window, cx| editor.focus_handle(cx).focus(window, cx));
        editor.update(visual, |editor, _| editor.selected_point = Some(1));
        visual.simulate_keystrokes("right");
        assert!((editor.read_with(visual, |e, _| e.points()[1].x) - 0.51).abs() < 1e-9);
        assert_eq!(changes.borrow().len(), 1);
        visual.simulate_keystrokes("delete");
        assert_eq!(editor.read_with(visual, |e, _| e.points().len()), 2);

        let bounds = visual.debug_bounds("mkit-curve-editor-graph").unwrap();
        let new_point = point(
            bounds.origin.x + px(0.75 * f32::from(bounds.size.width)),
            bounds.origin.y + px(0.25 * f32::from(bounds.size.height)),
        );
        visual.simulate_mouse_down(new_point, MouseButton::Left, Modifiers::default());
        assert_eq!(editor.read_with(visual, |e, _| e.points().len()), 3);
        let within_graph = point(
            bounds.origin.x + px(0.85 * f32::from(bounds.size.width)),
            bounds.origin.y + px(0.3 * f32::from(bounds.size.height)),
        );
        visual.simulate_mouse_move(within_graph, Some(MouseButton::Left), Modifiers::default());
        let moved = point(
            bounds.origin.x + px(1.2 * f32::from(bounds.size.width)),
            bounds.origin.y + px(0.3 * f32::from(bounds.size.height)),
        );
        visual.simulate_mouse_move(moved, Some(MouseButton::Left), Modifiers::default());
        visual.simulate_mouse_up(moved, MouseButton::Left, Modifiers::default());
        let moved_point = editor.read_with(visual, |e, _| e.points()[1]);
        assert!(moved_point.x > 0.9);
        let near_moved_point = point(
            bounds.origin.x + px(moved_point.x as f32 * f32::from(bounds.size.width)),
            bounds.origin.y + px((1.0 - moved_point.y) as f32 * f32::from(bounds.size.height)),
        );
        visual.simulate_mouse_down(near_moved_point, MouseButton::Right, Modifiers::default());
        assert_eq!(editor.read_with(visual, |e, _| e.points().len()), 2);
        editor.update(visual, |e, cx| e.select_channel(1, cx));
        assert_eq!(editor.read_with(visual, |e, _| e.active_channel()), 1);
    }

    #[gpui_pre::test]
    fn controlled_keyboard_edits_wait_for_owner_and_emit_normalized_proposals(
        cx: &mut TestAppContext,
    ) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let channel = CurveChannel::new("Master", vec![CurvePoint::new(0.5, 0.5)]);
        let (editor, visual) =
            cx.add_window_view(|_, _| CurveEditor::controlled("Tone curve", vec![channel]));
        let changes = Rc::new(RefCell::new(Vec::new()));
        let change_log = changes.clone();
        let _subscription = visual.update(|_, app| {
            app.subscribe(&editor, move |_, event: &CurveChanged, _| {
                change_log.borrow_mut().push(event.clone());
            })
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.update(|window, cx| editor.focus_handle(cx).focus(window, cx));
        editor.update(visual, |editor, _| editor.selected_point = Some(1));
        let original = editor.read_with(visual, |editor, _| editor.points().to_vec());

        visual.simulate_keystrokes("right");
        assert_eq!(editor.read_with(visual, |editor, _| editor.points().to_vec()), original);
        let proposal = changes.borrow()[0].clone();
        assert_eq!(proposal.channel, 0);
        assert_eq!(proposal.points.len(), 3);
        assert!((proposal.points[1].x - 0.51).abs() < 1e-9);
        assert_eq!(proposal.points.first(), Some(&CurvePoint::new(0.0, 0.0)));
        assert_eq!(proposal.points.last(), Some(&CurvePoint::new(1.0, 1.0)));

        editor
            .update(visual, |editor, cx| editor.set_channel_points(0, proposal.points.clone(), cx));
        assert_eq!(editor.read_with(visual, |editor, _| editor.points().to_vec()), proposal.points);
        editor
            .update(visual, |editor, cx| editor.set_channel_points(0, proposal.points.clone(), cx));
        assert_eq!(changes.borrow().len(), 1, "owner echo must not emit a user change");

        visual.simulate_keystrokes("delete");
        assert_eq!(editor.read_with(visual, |editor, _| editor.points().len()), 3);
        assert_eq!(changes.borrow().len(), 2);
        assert_eq!(changes.borrow()[1].channel, 0);
        assert_eq!(
            changes.borrow()[1].points,
            vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)]
        );
    }

    #[gpui_pre::test]
    fn keyboard_channel_and_interpolation_actions_emit_only_on_changes(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let channels = vec![
            CurveChannel::new("Master", vec![]),
            CurveChannel::new("Red", vec![CurvePoint::new(0.4, 0.6)]),
        ];
        let (editor, visual) = cx.add_window_view(|_, _| CurveEditor::new("Tone curve", channels));
        let selected = Rc::new(RefCell::new(Vec::new()));
        let modes = Rc::new(RefCell::new(Vec::new()));
        let selected_log = selected.clone();
        let mode_log = modes.clone();
        let _subscriptions = visual.update(|_, app| {
            (
                app.subscribe(&editor, move |_, event: &ChannelChanged, _| {
                    selected_log.borrow_mut().push(event.0);
                }),
                app.subscribe(&editor, move |_, event: &InterpolationChanged, _| {
                    mode_log.borrow_mut().push(event.0);
                }),
            )
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.update(|window, cx| editor.focus_handle(cx).focus(window, cx));

        visual.simulate_keystrokes("tab s s shift-tab l l");
        assert_eq!(editor.read_with(visual, |editor, _| editor.active_channel()), 0);
        assert_eq!(
            editor.read_with(visual, |editor, _| editor.interpolation),
            Interpolation::Linear
        );
        assert_eq!(*selected.borrow(), vec![1, 0]);
        assert_eq!(*modes.borrow(), vec![Interpolation::Smooth, Interpolation::Linear]);
    }

    #[derive(Clone, Debug, PartialEq)]
    enum Logged {
        Curve(CurveChanged),
        Drag(DragPhase),
        Split(SplitChanged),
        Graph(GraphDragged),
    }
    type Log = Rc<RefCell<Vec<Logged>>>;

    /// Record every pointer-related event of `editor` in emission order.
    fn record(
        editor: &Entity<CurveEditor>,
        visual: &mut VisualTestContext,
    ) -> (Log, Vec<Subscription>) {
        let log = Log::default();
        let (curve, drag, split, graph) = (log.clone(), log.clone(), log.clone(), log.clone());
        let subscriptions = visual.update(|_, app| {
            vec![
                app.subscribe(editor, move |_, event: &CurveChanged, _| {
                    curve.borrow_mut().push(Logged::Curve(event.clone()))
                }),
                app.subscribe(editor, move |_, event: &PointDrag, _| {
                    drag.borrow_mut().push(Logged::Drag(event.0))
                }),
                app.subscribe(editor, move |_, event: &SplitChanged, _| {
                    split.borrow_mut().push(Logged::Split(event.clone()))
                }),
                app.subscribe(editor, move |_, event: &GraphDragged, _| {
                    graph.borrow_mut().push(Logged::Graph(event.clone()))
                }),
            ]
        });
        (log, subscriptions)
    }
    fn redraw(visual: &mut VisualTestContext) {
        visual.update(|window, cx| window.draw(cx).clear(cx));
    }
    /// The window position of normalized graph coordinates (y up) in the plot area.
    fn at(plot: Bounds<Pixels>, x: f32, y: f32) -> Point<Pixels> {
        point(
            plot.origin.x + px(x * f32::from(plot.size.width)),
            plot.origin.y + px((1.0 - y) * f32::from(plot.size.height)),
        )
    }
    fn one_channel(points: Vec<CurvePoint>) -> Vec<CurveChannel> {
        vec![CurveChannel::new("Master", points)]
    }
    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 2e-3
    }

    #[test]
    fn free_points_keep_their_ends_and_fall_back_below_two_points() {
        let points = normalize_free_points(vec![
            CurvePoint::new(1.0, 0.8),
            CurvePoint::new(0.0, 0.1),
            CurvePoint::new(0.5, 2.0),
            CurvePoint::new(0.5004, 0.3),
            CurvePoint::new(f64::NAN, 0.3),
        ]);
        assert_eq!(
            points,
            vec![CurvePoint::new(0.0, 0.1), CurvePoint::new(0.5, 1.0), CurvePoint::new(1.0, 0.8)]
        );
        let identity = vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)];
        assert_eq!(normalize_free_points(vec![CurvePoint::new(0.4, 0.4)]), identity);
        assert_eq!(normalize_free_points(Vec::new()), identity);
        // The editor's interpolation is flat outside the first and last point.
        let inset = vec![CurvePoint::new(0.2, 0.3), CurvePoint::new(0.8, 0.9)];
        for mode in [Interpolation::Linear, Interpolation::Smooth] {
            assert!(close(sample_curve(&inset, mode, 0.0), 0.3));
            assert!(close(sample_curve(&inset, mode, 1.0), 0.9));
        }
    }

    #[gpui_pre::test]
    fn free_endpoints_move_but_cannot_be_deleted(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let (editor, visual) = cx.add_window_view(|_, _| {
            CurveEditor::new("Tone curve", one_channel(vec![])).free_endpoints(true)
        });
        redraw(visual);
        let given =
            vec![CurvePoint::new(0.1, 0.2), CurvePoint::new(0.5, 0.5), CurvePoint::new(0.9, 0.8)];
        editor.update(visual, |editor, cx| editor.set_channel_points(0, given.clone(), cx));
        assert_eq!(editor.read_with(visual, |e, _| e.points().to_vec()), given, "ends kept");
        let exact = vec![CurvePoint::new(0.0, 0.3), CurvePoint::new(1.0, 0.7)];
        editor.update(visual, |editor, cx| editor.set_channel_points(0, exact.clone(), cx));
        assert_eq!(editor.read_with(visual, |e, _| e.points().to_vec()), exact, "x may be 0 and 1");
        editor.update(visual, |editor, cx| {
            editor.set_channel_points(0, vec![CurvePoint::new(0.4, 0.4)], cx)
        });
        assert_eq!(
            editor.read_with(visual, |e, _| e.points().to_vec()),
            vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)],
            "fewer than two points falls back to the identity"
        );
        editor.update(visual, |editor, cx| editor.set_channel_points(0, given.clone(), cx));
        redraw(visual);
        let plot = visual.debug_bounds("mkit-curve-graph").unwrap();
        let left = |visual: &mut VisualTestContext, x, y| {
            visual.simulate_mouse_move(
                at(plot, x, y),
                Some(MouseButton::Left),
                Modifiers::default(),
            )
        };

        // Drag the first point: y is free, x runs from the graph edge to just before the next.
        visual.simulate_mouse_down(at(plot, 0.1, 0.2), MouseButton::Left, Modifiers::default());
        assert_eq!(editor.read_with(visual, |e, _| e.selected_point()), Some(0));
        left(visual, 0.05, 0.4);
        let first = editor.read_with(visual, |e, _| e.points()[0]);
        assert!(close(first.x, 0.05) && close(first.y, 0.4), "first point moved: {first:?}");
        left(visual, -0.2, 0.4);
        assert_eq!(editor.read_with(visual, |e, _| e.points()[0].x), 0.0);
        left(visual, 0.7, 0.4);
        assert!(close(editor.read_with(visual, |e, _| e.points()[0].x), 0.499));
        visual.simulate_mouse_up(at(plot, 0.7, 0.4), MouseButton::Left, Modifiers::default());
        assert_eq!(editor.read_with(visual, |e, _| e.points().len()), 3);

        // Neither Delete nor a right click removes an end.
        visual.simulate_keystrokes("delete");
        assert_eq!(editor.read_with(visual, |e, _| e.points().len()), 3);
        let first = editor.read_with(visual, |e, _| e.points()[0]);
        visual.simulate_mouse_down(
            at(plot, first.x as f32, first.y as f32),
            MouseButton::Right,
            Modifiers::default(),
        );
        assert_eq!(editor.read_with(visual, |e, _| e.points().len()), 3);

        // The last point drags out to x = 1 and nudges back from the keyboard.
        visual.simulate_mouse_down(at(plot, 0.9, 0.8), MouseButton::Left, Modifiers::default());
        assert_eq!(editor.read_with(visual, |e, _| e.selected_point()), Some(2));
        left(visual, 1.3, 0.6);
        visual.simulate_mouse_up(at(plot, 1.3, 0.6), MouseButton::Left, Modifiers::default());
        let last = editor.read_with(visual, |e, _| e.points()[2]);
        assert!(last.x == 1.0 && close(last.y, 0.6), "last point moved: {last:?}");
        visual.simulate_keystrokes("left delete");
        let points = editor.read_with(visual, |e, _| e.points().to_vec());
        assert_eq!(points.len(), 3);
        assert!(close(points[2].x, 0.99));

        // A press outside the first point adds a new first point.
        visual.simulate_click(at(plot, 0.02, 0.9), Modifiers::default());
        let points = editor.read_with(visual, |e, _| e.points().to_vec());
        assert_eq!(points.len(), 4);
        assert!(close(points[0].x, 0.02) && close(points[0].y, 0.9));
    }

    #[gpui_pre::test]
    fn read_only_press_and_drag_emits_graph_dragged_and_never_curve_changed(
        cx: &mut TestAppContext,
    ) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let (editor, visual) = cx.add_window_view(|_, _| {
            CurveEditor::new("Tone curve", one_channel(vec![CurvePoint::new(0.5, 0.5)]))
        });
        let (log, _subscriptions) = record(&editor, visual);
        redraw(visual);
        assert!(visual.debug_bounds("mkit-curve-point-1").is_some());
        editor.update(visual, |editor, cx| editor.set_read_only(true, cx));
        redraw(visual);
        assert!(visual.debug_bounds("mkit-curve-point-0").is_none(), "no handles when read-only");
        let original = editor.read_with(visual, |e, _| e.points().to_vec());
        let plot = visual.debug_bounds("mkit-curve-graph").unwrap();

        visual.simulate_mouse_down(at(plot, 0.4, 0.5), MouseButton::Left, Modifiers::default());
        assert!(visual.update(|window, cx| editor.focus_handle(cx).is_focused(window)));
        visual.simulate_mouse_move(
            at(plot, 0.9, 0.7),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        // The drag continues above the graph; dy is not clamped.
        visual.simulate_mouse_move(
            at(plot, 0.4, 1.25),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        visual.simulate_mouse_up(at(plot, 0.4, 0.2), MouseButton::Left, Modifiers::default());
        // Right clicks, keyboard nudges and deletes do nothing.
        visual.simulate_mouse_down(at(plot, 0.5, 0.5), MouseButton::Right, Modifiers::default());
        editor.update(visual, |editor, _| editor.selected_point = Some(1));
        visual.simulate_keystrokes("right up delete");
        // A release that never reaches the window: the next move with no button held ends the
        // drag at the travel it last reported, not where the pointer has wandered to.
        visual.simulate_mouse_down(at(plot, 0.4, 0.5), MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_move(
            at(plot, 0.4, 0.6),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        visual.simulate_mouse_move(at(plot, 0.1, 0.05), None, Modifiers::default());

        let log = log.borrow();
        let graph: Vec<_> = log
            .iter()
            .map(|event| match event {
                Logged::Graph(event) => event.clone(),
                other => panic!("unexpected event in read-only mode: {other:?}"),
            })
            .collect();
        assert_eq!(
            graph.iter().map(|event| event.phase).collect::<Vec<_>>(),
            vec![
                DragPhase::Started,
                DragPhase::Moved,
                DragPhase::Moved,
                DragPhase::Ended,
                DragPhase::Started,
                DragPhase::Moved,
                DragPhase::Ended
            ]
        );
        assert!(graph.iter().all(|event| close(event.x, 0.4)), "x is where the press began");
        assert_eq!(graph[0].dy, 0.0);
        assert!(close(graph[1].dy, 0.2), "{:?}", graph[1]);
        assert!(close(graph[2].dy, 0.75), "{:?}", graph[2]);
        assert!(close(graph[3].dy, -0.3), "{:?}", graph[3]);
        assert!(close(graph[5].dy, 0.1) && close(graph[6].dy, 0.1), "{:?}", &graph[5..]);
        assert_eq!(editor.read_with(visual, |e, _| e.points().to_vec()), original);
    }

    #[gpui_pre::test]
    fn split_handle_drag_is_bracketed_proposes_and_does_not_mutate(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let (editor, visual) = cx.add_window_view(|_, _| {
            CurveEditor::new("Tone curve", one_channel(vec![CurvePoint::new(0.5, 0.5)]))
        });
        let (log, _subscriptions) = record(&editor, visual);
        redraw(visual);
        assert!(visual.debug_bounds("mkit-curve-split-0").is_none(), "no strip without splits");
        let splits = vec![0.25, 0.5, 0.75];
        editor.update(visual, |editor, cx| editor.set_splits(splits.clone(), cx));
        redraw(visual);
        let plot = visual.debug_bounds("mkit-curve-graph").unwrap();
        let card = visual.debug_bounds("mkit-curve-editor-graph").unwrap();
        let handle = visual.debug_bounds("mkit-curve-split-1").unwrap();
        assert!(
            (f32::from(handle.center().x) - f32::from(at(plot, 0.5, 0.0).x)).abs() < 0.51,
            "the handle is centred under its hairline"
        );
        assert!(
            handle.origin.y >= card.origin.y + card.size.height,
            "the strip is below the graph"
        );

        let y = handle.center().y;
        let x_at = |x: f32| point(at(plot, x, 0.0).x, y);
        visual.simulate_mouse_down(handle.center(), MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_move(x_at(0.6), Some(MouseButton::Left), Modifiers::default());
        // A proposal never crosses the neighbouring split.
        visual.simulate_mouse_move(x_at(0.95), Some(MouseButton::Left), Modifiers::default());
        visual.simulate_mouse_up(x_at(0.95), MouseButton::Left, Modifiers::default());
        {
            let log = log.borrow();
            assert_eq!(log.len(), 4, "{log:?}");
            assert_eq!(log[0], Logged::Drag(DragPhase::Started));
            let Logged::Split(first) = &log[1] else { panic!("{:?}", log[1]) };
            assert!(first.index == 1 && close(first.value, 0.6), "{first:?}");
            let Logged::Split(second) = &log[2] else { panic!("{:?}", log[2]) };
            assert!(second.index == 1 && close(second.value, 0.749), "{second:?}");
            assert_eq!(log[3], Logged::Drag(DragPhase::Ended));
        }
        assert_eq!(editor.read_with(visual, |e, _| e.splits.clone()), splits, "host-owned");

        // The pressed handle has focus: Left/Right propose ±0.01; Up and Delete are swallowed.
        log.borrow_mut().clear();
        editor.update(visual, |editor, _| editor.selected_point = Some(1));
        visual.simulate_keystrokes("right left up delete");
        assert_eq!(
            *log.borrow(),
            vec![
                Logged::Split(SplitChanged { index: 1, value: 0.51 }),
                Logged::Split(SplitChanged { index: 1, value: 0.49 }),
            ]
        );
        assert_eq!(editor.read_with(visual, |e, _| e.points().len()), 3);
        assert_eq!(editor.read_with(visual, |e, _| e.splits.clone()), splits);

        // Split handles keep working on a read-only editor and stop on a disabled one.
        log.borrow_mut().clear();
        editor.update(visual, |editor, cx| editor.set_read_only(true, cx));
        redraw(visual);
        visual.simulate_mouse_down(handle.center(), MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_move(x_at(0.4), Some(MouseButton::Left), Modifiers::default());
        visual.simulate_mouse_up(x_at(0.4), MouseButton::Left, Modifiers::default());
        assert_eq!(log.borrow().len(), 3, "{:?}", log.borrow());
        log.borrow_mut().clear();
        editor.update(visual, |editor, cx| editor.set_disabled(true, cx));
        redraw(visual);
        visual.simulate_mouse_down(handle.center(), MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_move(x_at(0.4), Some(MouseButton::Left), Modifiers::default());
        visual.simulate_mouse_up(x_at(0.4), MouseButton::Left, Modifiers::default());
        assert!(log.borrow().is_empty(), "{:?}", log.borrow());
    }

    #[gpui_pre::test]
    fn point_drag_starts_before_the_first_curve_change_and_ends_on_release(
        cx: &mut TestAppContext,
    ) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let (editor, visual) =
            cx.add_window_view(|_, _| CurveEditor::new("Tone curve", one_channel(vec![])));
        let (log, _subscriptions) = record(&editor, visual);
        redraw(visual);
        let plot = visual.debug_bounds("mkit-curve-graph").unwrap();
        let phases = |log: &Log| {
            log.borrow()
                .iter()
                .map(|event| match event {
                    Logged::Curve(_) => "curve",
                    Logged::Drag(DragPhase::Started) => "started",
                    Logged::Drag(DragPhase::Ended) => "ended",
                    other => panic!("unexpected event: {other:?}"),
                })
                .collect::<Vec<_>>()
        };

        // The press that adds a point starts the drag before proposing the new points.
        visual.simulate_mouse_down(at(plot, 0.4, 0.6), MouseButton::Left, Modifiers::default());
        assert_eq!(phases(&log), vec!["started", "curve"]);
        visual.simulate_mouse_move(
            at(plot, 0.5, 0.7),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        assert_eq!(phases(&log), vec!["started", "curve", "curve"]);
        visual.simulate_mouse_up(at(plot, 0.5, 0.7), MouseButton::Left, Modifiers::default());
        assert_eq!(phases(&log), vec!["started", "curve", "curve", "ended"]);

        // Pressing an existing point starts a drag without a change; release ends it.
        log.borrow_mut().clear();
        visual.simulate_click(at(plot, 0.5, 0.7), Modifiers::default());
        assert_eq!(phases(&log), vec!["started", "ended"]);
        assert_eq!(editor.read_with(visual, |e, _| e.points().len()), 3);

        // Keyboard nudges and deletes emit no drag events.
        log.borrow_mut().clear();
        visual.simulate_keystrokes("right delete");
        assert_eq!(phases(&log), vec!["curve", "curve"]);

        // A fixed anchor is selected but not dragged.
        log.borrow_mut().clear();
        visual.simulate_click(at(plot, 0.01, 0.01), Modifiers::default());
        assert_eq!(editor.read_with(visual, |e, _| e.selected_point()), Some(0));
        assert!(log.borrow().is_empty());

        // A move with no button held ends a drag whose release was missed.
        visual.simulate_mouse_down(at(plot, 0.3, 0.3), MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_move(at(plot, 0.3, 0.4), None, Modifiers::default());
        assert_eq!(phases(&log), vec!["started", "curve", "ended"]);
    }

    #[gpui_pre::test]
    fn toolbar_false_renders_only_the_graph_and_keeps_keyboard_actions(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let channels =
            || vec![CurveChannel::new("Master", vec![]), CurveChannel::new("Red", vec![])];
        let (_, visual) = cx.add_window_view(|_, _| CurveEditor::new("Tone curve", channels()));
        redraw(visual);
        let large = visual.update(|_, cx| cx.global::<mkit_core::theme::Theme>().controls.large);
        assert!(visual.debug_bounds("mkit-curve-channel-0").is_some());
        assert!(visual.debug_bounds("mkit-curve-channel-1").is_some());
        assert!(visual.debug_bounds("mkit-curve-mode-linear").is_some());
        assert!(visual.debug_bounds("mkit-curve-mode-smooth").is_some());
        let card = visual.debug_bounds("mkit-curve-editor-graph").unwrap();
        assert_eq!(card.size.height, px(large * 6.0), "default graph height");

        let (editor, visual) = cx.add_window_view(|_, _| {
            CurveEditor::new("Tone curve", channels()).toolbar(false).height(120.0)
        });
        redraw(visual);
        for selector in [
            "mkit-curve-channel-0",
            "mkit-curve-channel-1",
            "mkit-curve-mode-linear",
            "mkit-curve-mode-smooth",
        ] {
            assert!(visual.debug_bounds(selector).is_none(), "{selector} is not rendered");
        }
        let card = visual.debug_bounds("mkit-curve-editor-graph").unwrap();
        assert_eq!(card.size.height, px(120.0));
        assert!(visual.debug_bounds("mkit-curve-graph").is_some());
        visual.update(|window, cx| editor.focus_handle(cx).focus(window, cx));
        visual.simulate_keystrokes("tab s");
        assert_eq!(editor.read_with(visual, |e, _| e.active_channel()), 1);
        assert_eq!(editor.read_with(visual, |e, _| e.interpolation_mode()), Interpolation::Smooth);
    }

    #[gpui_pre::test]
    fn decoration_setters_paint_and_emit_nothing_and_disabled_is_settable(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        let (editor, visual) = cx.add_window_view(|_, _| {
            CurveEditor::new("Tone curve", one_channel(vec![CurvePoint::new(0.5, 0.25)]))
        });
        let (log, _subscriptions) = record(&editor, visual);
        redraw(visual);
        editor.update(visual, |editor, cx| {
            editor.set_curve_color(Some(gpui_pre::red()), cx);
            editor.set_backdrop(vec![0.1, 0.8, f32::NAN, 2.0, 0.2], cx);
            editor.set_samples(Some(vec![0.0, 0.5, 1.0]), cx);
            editor.set_marker(Some(0.25), cx);
            editor.set_splits(vec![0.25, 0.5, 0.75], cx);
        });
        redraw(visual);
        editor.read_with(visual, |editor, _| {
            assert_eq!(editor.backdrop, vec![0.1, 0.8, 0.0, 1.0, 0.2]);
            // The marker dot follows the painted curve: host samples when set, else the points.
            assert!(close(editor.curve_y(0.25), 0.25));
        });
        editor.update(visual, |editor, cx| {
            editor.set_samples(Some(vec![0.4]), cx);
            assert!(close(editor.curve_y(0.9), 0.4), "one sample is a flat line");
            editor.set_samples(None, cx);
            assert!(close(editor.curve_y(0.25), 0.125));
            editor.set_backdrop(Vec::new(), cx);
            editor.set_curve_color(None, cx);
            editor.set_marker(None, cx);
            editor.set_splits(Vec::new(), cx);
        });
        redraw(visual);

        let plot = visual.debug_bounds("mkit-curve-graph").unwrap();
        editor.update(visual, |editor, cx| editor.set_disabled(true, cx));
        redraw(visual);
        visual.simulate_click(at(plot, 0.2, 0.8), Modifiers::default());
        assert_eq!(editor.read_with(visual, |e, _| e.points().len()), 3);
        assert!(log.borrow().is_empty(), "setters and a disabled press emit nothing");
        editor.update(visual, |editor, cx| editor.set_disabled(false, cx));
        redraw(visual);
        visual.simulate_click(at(plot, 0.2, 0.8), Modifiers::default());
        assert_eq!(editor.read_with(visual, |e, _| e.points().len()), 4);
    }

    struct Covered {
        editor: Entity<CurveEditor>,
        covered: bool,
    }
    impl Render for Covered {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .size_full()
                .child(self.editor.clone())
                .when(self.covered, |el| el.child(div().id("popup").absolute().inset_0().occlude()))
        }
    }

    #[gpui_pre::test]
    fn a_press_on_something_painted_over_the_graph_does_not_reach_the_editor(
        cx: &mut TestAppContext,
    ) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        let (host, visual) = cx.add_window_view(|_, cx| Covered {
            editor: cx.new(|_| CurveEditor::new("Tone curve", one_channel(vec![]))),
            covered: true,
        });
        let editor = host.read_with(visual, |host, _| host.editor.clone());
        redraw(visual);
        let plot = visual.debug_bounds("mkit-curve-graph").unwrap();
        visual.simulate_click(at(plot, 0.5, 0.8), Modifiers::default());
        assert_eq!(editor.read_with(visual, |e, _| e.points().len()), 2, "the popup took it");
        host.update(visual, |host, cx| {
            host.covered = false;
            cx.notify();
        });
        redraw(visual);
        visual.simulate_click(at(plot, 0.5, 0.8), Modifiers::default());
        assert_eq!(editor.read_with(visual, |e, _| e.points().len()), 3);
    }
}
