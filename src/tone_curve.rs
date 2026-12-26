//! The Tone curve panel (L17).
//!
//! - **Regions** is the parametric curve: four sliders (Highlights, Lights, Darks, Shadows), a
//!   curve that can be dragged up and down by the region under the pointer, and three handles
//!   under it that move where the regions meet.
//! - **RGB**, **R**, **G** and **B** are point curves: click to add a point, drag it, right-click
//!   to remove it. The Point curve menu sets the RGB curve to Linear, Medium contrast or Strong
//!   contrast.
//! - The **targeted adjustment tool** (⌥⇧⌘T) works on the photo: press on a tone and drag up or
//!   down. In Regions it moves that tone's region; in a point curve it adds a point there.
//! - The switch in the panel's header turns the whole curve off without losing it.
//!
//! One drag is one history step. The graph is mkit's `CurveEditor`; it only reports what the
//! pointer asks for, and the photo's settings stay the single source of what the curve is.

use crate::develop_help::{ControlHelp, ACTIVATE, CHOOSE};
use gpui_pre::{AppContext, Context, Entity, IntoElement, Pixels, Point, Subscription, div, prelude::*, px};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::curve_editor::{
    CurveChanged, CurveChannel, CurveEditor, CurvePoint, DragPhase, GraphDragged, Interpolation, PointDrag,
    SplitChanged,
};
use mkit::disclosure::DisclosurePanel;
use mkit::icon_button::{IconButton, Size as IconSize, Variant as IconVariant};
use mkit::segmented_control::{self, Item as Segment, SegmentedControl};
use mkit::select::{self, OptionItem, Select};
use mkit::switch::{self, Switch};
use mkit::tooltip::Tooltip;

use crate::shortcuts::Command;
use crate::app::Laika;
use crate::assets::Icon;
use crate::workspace::Section;
use crate::develop::{adjustment_header, labelled_row, panel_trigger, toggler};
use crate::imaging::curve::{
    Channel, DEFAULT_SPLITS, POINT_PRESETS, PointCurve, REGIONS, parametric_samples, region_reach, stage_input,
};
use crate::imaging::{Histogram, Param, Settings};
use crate::target::TargetTool;
use crate::ui::{self, MONO, icon, layout, palette, theme};

/// The panel's id among the Develop panels.
pub const PANEL: &str = "tone-curve";
const GRAPH_HEIGHT: f32 = 196.0;
/// Points the editor draws the curve through.
const SAMPLES: usize = 129;
/// How close (on the 0–255 scale) the targeted adjustment tool must land to pick up a point.
const GRAB: u8 = 6;
/// The targeted adjustment tool's travel: region units, and point-curve levels, per pixel.
const TARGET_REGION_STEP: f32 = 0.5;
const TARGET_POINT_STEP: f32 = 0.6;

const RED: u32 = 0xef4444;
const GREEN: u32 = 0x22c55e;
const BLUE: u32 = 0x3b82f6;

/// Which curve the panel shows and edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveView {
    Parametric,
    Point(Channel),
}

impl CurveView {
    const ALL: [CurveView; 5] = [
        CurveView::Parametric,
        CurveView::Point(Channel::Rgb),
        CurveView::Point(Channel::Red),
        CurveView::Point(Channel::Green),
        CurveView::Point(Channel::Blue),
    ];

    pub fn id(self) -> &'static str {
        match self {
            CurveView::Parametric => "parametric",
            CurveView::Point(channel) => channel.key(),
        }
    }

    fn from_id(id: &str) -> Option<CurveView> {
        Self::ALL.into_iter().find(|v| v.id() == id)
    }

    fn segment(self) -> Segment {
        match self {
            CurveView::Parametric => crate::develop_help::segment(Segment::new(self.id(), "Regions"), "Regions", "Adjust tonal ranges with a parametric curve."),
            CurveView::Point(Channel::Rgb) => crate::develop_help::segment(Segment::new(self.id(), "RGB"), "RGB point curve", "Adjust the combined red, green, and blue channels."),
            CurveView::Point(Channel::Red) => crate::develop_help::segment(Segment::new(self.id(), "R"), "Red point curve", "Change the red channel independently."),
            CurveView::Point(Channel::Green) => crate::develop_help::segment(Segment::new(self.id(), "G"), "Green point curve", "Change the green channel independently."),
            CurveView::Point(Channel::Blue) => crate::develop_help::segment(Segment::new(self.id(), "B"), "Blue point curve", "Change the blue channel independently."),
        }
    }

    /// The point curve it edits, if it is one.
    fn channel(self) -> Option<Channel> {
        match self {
            CurveView::Parametric => None,
            CurveView::Point(channel) => Some(channel),
        }
    }
}

/// What a point-curve edit is called in the History panel.
fn point_label(channel: Channel) -> &'static str {
    match channel {
        Channel::Rgb => "Point curve",
        Channel::Red => "Red curve",
        Channel::Green => "Green curve",
        Channel::Blue => "Blue curve",
    }
}

fn point_value(channel: Channel, settings: &Settings) -> String {
    let curve = settings.curve.point(channel);
    match POINT_PRESETS.iter().find(|preset| channel == Channel::Rgb && preset.2 == *curve) {
        Some((_, name, _)) => name.to_string(),
        None if curve.is_linear() => "Linear".into(),
        None => format!("{} points", curve.points().len()),
    }
}

const SPLIT_LABELS: [&str; 3] = ["Shadow split", "Midtone split", "Highlight split"];

/// A drag in progress, in the graph or on the photo.
#[derive(Clone, Debug, PartialEq)]
pub enum CurveDrag {
    /// A point or a region split in the editor. `key` names the history step the drag writes;
    /// `refused` is set when the curve had no room for the point the press asked for.
    Editor { key: String, refused: bool },
    /// The parametric curve itself, or the photo in Regions: one region's amount.
    Region { param: Param, start: f32, origin: Option<Pixels> },
    /// The photo in a point curve: one point, moved up and down.
    Point { key: String, channel: Channel, index: usize, start: u8, origin: Pixels },
}

/// What the editor was last given, so a frame that changes nothing pushes nothing.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    view: CurveView,
    settings: Settings,
    backdrop: Vec<f32>,
    marker: Option<f32>,
}

pub struct ToneCurvePanel {
    pub editor: Entity<CurveEditor>,
    pub mode: Entity<SegmentedControl>,
    pub switch: Entity<Switch>,
    pub preset: Entity<Select>,
    pub view: CurveView,
    pub drag: Option<CurveDrag>,
    shown: Option<Shown>,
}

pub fn new_panel(cx: &mut Context<Laika>) -> (ToneCurvePanel, Vec<Subscription>) {
    let editor = cx.new(|_| {
        CurveEditor::controlled("Tone curve", vec![CurveChannel::new("Curve", Vec::new())])
            .toolbar(false)
            .height(GRAPH_HEIGHT)
            .free_endpoints(true)
            .interpolation(Interpolation::Smooth)
    });
    let mode = cx.new(|_| {
        SegmentedControl::controlled(
            "Curve",
            CurveView::ALL.into_iter().map(CurveView::segment).collect(),
            Some(CurveView::Parametric.id().into()),
        )
    });
    let switch = cx.new(|_| Switch::controlled("Tone curve on", true).label_hidden(true));
    let mut options: Vec<OptionItem> = POINT_PRESETS
        .iter()
        .map(|(id, _, _)| {
            OptionItem::new(*id, match *id {
                "medium" => "Medium contrast",
                "strong" => "Strong contrast",
                _ => "Linear",
            })
        })
        .collect();
    options.push(OptionItem::new("custom", "Custom"));
    let preset = cx.new(|_| Select::controlled("Point curve", options, Some("linear".into())));
    let subscriptions = vec![
        cx.subscribe(&editor, |this, _, e: &CurveChanged, cx| this.curve_changed(e, cx)),
        cx.subscribe(&editor, |this, _, e: &PointDrag, cx| this.curve_point_drag(e.0, cx)),
        cx.subscribe(&editor, |this, _, e: &SplitChanged, cx| this.curve_split_changed(e, cx)),
        cx.subscribe(&editor, |this, _, e: &GraphDragged, cx| this.curve_graph_dragged(e, cx)),
        cx.subscribe(&mode, |this, _, e: &segmented_control::ValueChanged, cx| {
            if let Some(view) = e.0.as_deref().and_then(CurveView::from_id) {
                this.set_curve_view(view, cx);
            }
        }),
        cx.subscribe(&switch, |this, _, e: &switch::ChangeRequested, cx| this.set_curve_enabled(e.0, cx)),
        cx.subscribe(&preset, |this, _, e: &select::ValueChanged, cx| {
            if let Some(id) = e.0.clone() {
                this.apply_point_preset(&id, cx);
            }
        }),
    ];
    let panel = ToneCurvePanel {
        editor,
        mode,
        switch,
        preset,
        view: CurveView::Parametric,
        drag: None,
        shown: None,
    };
    (panel, subscriptions)
}

/// The histogram behind the curve: the three channels together, or the one being edited.
fn backdrop(histogram: &Histogram, view: CurveView) -> Vec<f32> {
    let [r, g, b] = crate::histogram::chart_values(histogram);
    match view {
        CurveView::Point(Channel::Red) => r,
        CurveView::Point(Channel::Green) => g,
        CurveView::Point(Channel::Blue) => b,
        _ => (0..r.len()).map(|i| (r[i] + g[i] + b[i]) / 3.0).collect(),
    }
}

impl Laika {
    /// Bring the graph, the switch and the preset menu in line with the photo. Called every
    /// frame; nothing is pushed unless something it shows has changed.
    pub fn sync_curve(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        let view = self.curve.view;
        let settings = self.photo().settings;
        let marker = self
            .pixel_readout
            .map(|rgb| stage_input(&settings, view.channel(), rgb.map(|v| v as f32 / 255.0)));
        let shown = Shown { view, settings, backdrop: backdrop(&self.preview.histogram, view), marker };
        if self.curve.shown.as_ref() == Some(&shown) {
            return;
        }
        let curve = settings.curve;
        let p = palette(cx);
        let color: gpui_pre::Hsla = match view {
            CurveView::Point(Channel::Red) => gpui_pre::rgb(RED),
            CurveView::Point(Channel::Green) => gpui_pre::rgb(GREEN),
            CurveView::Point(Channel::Blue) => gpui_pre::rgb(BLUE),
            _ => p.text,
        }
        .into();
        let (points, samples, splits) = match view {
            CurveView::Parametric => {
                let amounts = REGIONS.map(|p| settings.get(p));
                let samples = parametric_samples(amounts, curve.splits(), SAMPLES);
                (Vec::new(), samples, curve.splits().iter().map(|s| *s as f64 / 100.0).collect())
            }
            CurveView::Point(channel) => {
                let point = curve.point(channel);
                let points = point.to_unit().into_iter().map(|(x, y)| CurvePoint::new(x as f64, y as f64)).collect();
                (points, point.samples(SAMPLES), Vec::new())
            }
        };
        self.curve.editor.update(cx, |editor, cx| {
            editor.set_read_only(view == CurveView::Parametric, cx);
            if view != CurveView::Parametric {
                editor.set_channel_points(0, points, cx);
            }
            editor.set_samples(Some(samples), cx);
            editor.set_splits(splits, cx);
            editor.set_curve_color(Some(color), cx);
            editor.set_backdrop(shown.backdrop.clone(), cx);
            editor.set_marker(marker.map(f64::from), cx);
            editor.set_disabled(!curve.enabled, cx);
        });
        self.curve.switch.update(cx, |switch, cx| {
            if switch.is_checked() != curve.enabled {
                switch.set_checked(curve.enabled);
                cx.notify();
            }
        });
        let rgb = curve.point(Channel::Rgb);
        let preset = POINT_PRESETS.iter().find(|preset| preset.2 == *rgb).map_or("custom", |preset| preset.0);
        self.curve.preset.update(cx, |select, cx| select.set_value(Some(preset.into()), cx));
        self.curve.shown = Some(shown);
    }

    pub fn set_curve_view(&mut self, view: CurveView, cx: &mut Context<Self>) {
        self.curve.view = view;
        self.curve.drag = None;
        self.curve.mode.update(cx, |mode, cx| mode.set_value(Some(view.id().into()), cx));
        cx.notify();
    }

    /// The header switch: the curve stays as set, and applies or doesn't.
    pub fn set_curve_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.edit(cx, |photo| {
            if photo.settings.curve.enabled != enabled {
                photo.settings.curve.enabled = enabled;
                photo.record("curve-switch", "Tone curve", if enabled { "On" } else { "Off" });
            }
        });
    }

    /// Linear, Medium contrast or Strong contrast for the RGB point curve.
    pub fn apply_point_preset(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(&(_, name, curve)) = POINT_PRESETS.iter().find(|preset| preset.0 == id) else {
            // "Custom" describes a curve; it isn't one to apply.
            self.curve.shown = None;
            cx.notify();
            return;
        };
        self.edit(cx, |photo| {
            if *photo.settings.curve.point(Channel::Rgb) != curve {
                *photo.settings.curve.point_mut(Channel::Rgb) = curve;
                let key = format!("curve-preset-{}", photo.history.len());
                photo.record(key, "Point curve", name);
            }
        });
    }

    /// Reset what the panel is showing: the regions and their splits, or one point curve.
    pub fn reset_curve_view(&mut self, cx: &mut Context<Self>) {
        let view = self.curve.view;
        self.edit(cx, |photo| {
            let before = photo.settings;
            let label = match view {
                CurveView::Parametric => {
                    for region in REGIONS {
                        photo.settings.set(region, 0.0);
                    }
                    photo.settings.curve.set_splits(DEFAULT_SPLITS);
                    "Parametric curve"
                }
                CurveView::Point(channel) => {
                    *photo.settings.curve.point_mut(channel) = PointCurve::LINEAR;
                    point_label(channel)
                }
            };
            if photo.settings != before {
                let key = format!("curve-reset-{}", photo.history.len());
                photo.record(key, label, "Reset");
            }
        });
    }

    /// A change made by dragging: applied and shown now, written when the drag ends. The editor
    /// gets the result straight away: its next pointer move builds on the points it holds.
    fn curve_edit(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut crate::catalog::Photo)) {
        f(self.photo_mut());
        self.sync_controls(cx);
        self.sync_curve(cx);
        self.request_develop(cx);
        cx.notify();
    }

    /// Put the photo's curve back in the editor, dropping a change it asked for.
    fn curve_refuse(&mut self, cx: &mut Context<Self>) {
        self.curve.shown = None;
        self.sync_curve(cx);
        cx.notify();
    }

    /// A point or split drag began or ended in the editor.
    fn curve_point_drag(&mut self, phase: DragPhase, cx: &mut Context<Self>) {
        match phase {
            DragPhase::Started => {
                let key = format!("curve-drag-{}", self.photo().history.len());
                self.curve.drag = Some(CurveDrag::Editor { key, refused: false });
            }
            DragPhase::Ended => {
                self.curve.drag = None;
                // Whatever the editor was left holding, show the photo's curve again.
                self.curve.shown = None;
                self.save_now(cx);
                cx.notify();
            }
            DragPhase::Moved => {}
        }
    }

    /// The editor asks for these points on the curve being shown.
    fn curve_changed(&mut self, e: &CurveChanged, cx: &mut Context<Self>) {
        let CurveView::Point(channel) = self.curve.view else { return };
        // The editor isn't told the photo's limit; once a press is refused, the rest of that
        // drag is too (it would otherwise move the point next to where the new one would be).
        if matches!(self.curve.drag, Some(CurveDrag::Editor { refused: true, .. })) {
            self.curve_refuse(cx);
            return;
        }
        let unit: Vec<(f32, f32)> = e.points.iter().map(|p| (p.x as f32, p.y as f32)).collect();
        let Some(curve) = PointCurve::from_unit(&unit) else {
            if let Some(CurveDrag::Editor { refused, .. }) = &mut self.curve.drag {
                *refused = true;
            }
            self.curve_refuse(cx);
            self.show_notice(format!("A point curve holds up to {} points", crate::imaging::curve::MAX_POINTS), cx);
            return;
        };
        if *self.photo().settings.curve.point(channel) == curve {
            // Too small a move to leave the 0–255 grid: the editor keeps the photo's points.
            self.curve_refuse(cx);
            return;
        }
        let key = match &self.curve.drag {
            Some(CurveDrag::Editor { key, .. }) => key.clone(),
            // A nudge or a removal from the keyboard, or a right-click.
            _ => format!("curve-keys-{}", channel.key()),
        };
        let dragging = self.curve.drag.is_some();
        self.curve_edit(cx, |photo| {
            *photo.settings.curve.point_mut(channel) = curve;
            let value = point_value(channel, &photo.settings);
            photo.record(key, point_label(channel), value);
        });
        if !dragging {
            self.save_now(cx);
        }
    }

    /// A region split handle was dragged or nudged to `value` (0–1).
    fn curve_split_changed(&mut self, e: &SplitChanged, cx: &mut Context<Self>) {
        let index = e.index;
        let Some(label) = SPLIT_LABELS.get(index) else { return };
        let before = self.photo().settings.curve.splits();
        let mut curve = self.photo().settings.curve;
        curve.set_split(index, e.value as f32 * 100.0);
        if curve.splits() == before {
            return;
        }
        let key = match &self.curve.drag {
            Some(CurveDrag::Editor { key, .. }) => key.clone(),
            _ => format!("curve-split-{index}"),
        };
        let dragging = self.curve.drag.is_some();
        self.curve_edit(cx, |photo| {
            photo.settings.curve = curve;
            photo.record(key, *label, format!("{:.0}", curve.splits()[index]));
        });
        if !dragging {
            self.save_now(cx);
        }
    }

    /// The parametric curve was dragged: the region under the press follows the pointer.
    pub(crate) fn curve_graph_dragged(&mut self, e: &GraphDragged, cx: &mut Context<Self>) {
        if self.curve.view != CurveView::Parametric {
            return;
        }
        if e.phase == DragPhase::Started {
            let settings = self.photo().settings;
            let param = settings.curve.region_at(e.x as f32);
            self.curve.drag = Some(CurveDrag::Region { param, start: settings.get(param), origin: None });
            return;
        }
        let Some(CurveDrag::Region { param, start, origin: None }) = self.curve.drag.clone() else { return };
        let reach = region_reach(self.photo().settings.curve.splits(), param);
        let value = (start + e.dy as f32 / reach * 100.0).round().clamp(-100.0, 100.0);
        if self.photo().settings.get(param) != value {
            self.curve_edit(cx, |photo| photo.set_param(param, value));
        }
        if e.phase == DragPhase::Ended {
            self.curve.drag = None;
            self.save_now(cx);
        }
    }

    // ---------------------------------------------------------------- targeted adjustment

    pub fn toggle_curve_target(&mut self, cx: &mut Context<Self>) {
        self.toggle_target(TargetTool::Curve, cx);
    }

    /// A press on the photo with the tool on: find the tone there and what it will move.
    pub(crate) fn curve_target_press(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.loupe_hover(Some(position), cx);
        let Some(rgb) = self.pixel_readout else { return };
        let settings = self.photo().settings;
        let out = rgb.map(|v| v as f32 / 255.0);
        self.curve.drag = match self.curve.view {
            CurveView::Parametric => {
                let param = settings.curve.region_at(stage_input(&settings, None, out));
                Some(CurveDrag::Region { param, start: settings.get(param), origin: Some(position.y) })
            }
            CurveView::Point(channel) => {
                let x = (stage_input(&settings, Some(channel), out) * 255.0).round().clamp(0.0, 255.0) as u8;
                let mut curve = *settings.curve.point(channel);
                let index = curve.point_near(x, GRAB).or_else(|| {
                    let y = (curve.eval(x as f32 / 255.0) * 255.0).round() as u8;
                    curve.insert(x, y)
                });
                let Some(index) = index else {
                    self.show_notice(format!("A point curve holds up to {} points", crate::imaging::curve::MAX_POINTS), cx);
                    return;
                };
                let key = format!("curve-drag-{}", self.photo().history.len());
                if curve != *settings.curve.point(channel) {
                    let key = key.clone();
                    self.curve_edit(cx, |photo| {
                        *photo.settings.curve.point_mut(channel) = curve;
                        let value = point_value(channel, &photo.settings);
                        photo.record(key, point_label(channel), value);
                    });
                }
                Some(CurveDrag::Point { key, channel, index, start: curve.points()[index].1, origin: position.y })
            }
        };
        cx.notify();
    }

    /// The pointer moved with the tool's button down: up brightens, down darkens.
    pub(crate) fn curve_target_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        match self.curve.drag.clone() {
            Some(CurveDrag::Region { param, start, origin: Some(origin) }) => {
                let travel = f32::from(origin - position.y);
                let value = (start + travel * TARGET_REGION_STEP).round().clamp(-100.0, 100.0);
                if self.photo().settings.get(param) != value {
                    self.curve_edit(cx, |photo| photo.set_param(param, value));
                }
            }
            Some(CurveDrag::Point { key, channel, index, start, origin }) => {
                let travel = f32::from(origin - position.y);
                let y = (start as f32 + travel * TARGET_POINT_STEP).round().clamp(0.0, 255.0) as u8;
                let mut curve = *self.photo().settings.curve.point(channel);
                let Some(&(x, _)) = curve.points().get(index) else { return };
                curve.move_point(index, x, y);
                if curve != *self.photo().settings.curve.point(channel) {
                    self.curve_edit(cx, |photo| {
                        *photo.settings.curve.point_mut(channel) = curve;
                        let value = point_value(channel, &photo.settings);
                        photo.record(key, point_label(channel), value);
                    });
                }
            }
            _ => {}
        }
    }

    pub(crate) fn curve_target_release(&mut self, cx: &mut Context<Self>) {
        if matches!(self.curve.drag, Some(CurveDrag::Region { origin: Some(_), .. } | CurveDrag::Point { .. })) {
            self.curve.drag = None;
            self.save_now(cx);
            cx.notify();
        }
    }

    // ---------------------------------------------------------------- the panel

    pub fn render_tone_curve(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let open = self.open_panels.contains(&PANEL);
        let view = self.curve.view;
        let target = self.target == Some(TargetTool::Curve);
        let trigger = panel_trigger(PANEL, "Tone curve", open, cx)
            .trailing(div().debug_selector(|| "tone-curve-switch".into()).child(self.curve.switch.clone().help("tip-tone-curve", "Tone curve", "Enable the saved tone curve for this photo.", ACTIVATE)))
            .on_toggle(toggler(cx, |app, cx| app.toggle_adjustment(Section::ToneCurve, cx)));
        let trigger = adjustment_header(Section::ToneCurve, trigger, cx);
        if !open {
            return div().border_b_1().border_color(p.border).child(trigger);
        }

        // Under the graph: the selected point, or how to use what's showing.
        let readout = match view {
            CurveView::Parametric => "Drag the curve or a split".to_string(),
            CurveView::Point(channel) => {
                let editor = self.curve.editor.read(cx);
                let curve = self.photo().settings.curve.point(channel);
                match editor.selected_point().and_then(|i| curve.points().get(i)) {
                    Some((x, y)) => format!("In {x}  Out {y}"),
                    None => "Click to add a point".to_string(),
                }
            }
        };
        let controls = match view {
            CurveView::Parametric => div()
                .flex()
                .flex_col()
                .gap(px(t.spacing.xsmall))
                .children(Param::CURVE.iter().map(|&param| self.slider_row(param, cx)).collect::<Vec<_>>()),
            CurveView::Point(_) => labelled_row("Point curve", cx)
                .child(div().flex_1().min_w(px(0.0)).child(self.curve.preset.clone().help("tip-curve-preset", "Curve preset", "Start with a preset curve shape.", CHOOSE))),
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .pb(px(t.spacing.small))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.small))
                    .child(div().flex_1().min_w(px(0.0)).child(self.curve.mode.clone().help("tip-curve-mode", "Curve mode", "Choose broad regions or a curve for the composite and individual channels.", CHOOSE)))
                    .child(
                        div().debug_selector(|| "curve-target-button".into()).child(
                            // The tooltip needs its own stable id: with a fresh one each frame the
                            // button inside is a new element each frame and drops real clicks.
                            Tooltip::new(
                                crate::develop_help::text("Targeted adjustment", "Drag directly on a tone in the photo to adjust its curve.", Command::ToggleCurveTarget.label(cx)),
                                IconButton::new("Targeted adjustment", icon(Icon::Target, layout::ICON, p.text))
                                    .id(ui::id("curve-target"))
                                    .variant(if target { IconVariant::Secondary } else { IconVariant::Ghost })
                                    .size(IconSize::Small)
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_curve_target(cx))),
                            )
                            .id(ui::id("curve-target-tip")),
                        ),
                    ),
            )
            .child(div().rounded(px(t.radii.small)).overflow_hidden().child(self.curve.editor.clone().help("tip-tone-curve-graph", "Tone curve graph", "Drag a region or a point to reshape tonal contrast.", "Arrow keys nudge a selected point · Delete removes it")))
            .child(
                div()
                    .h(px(t.controls.small))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(t.spacing.small))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .font_family(MONO)
                            .text_size(px(t.typography.caption))
                            .text_color(p.text_muted)
                            .child(readout),
                    )
                    .child(
                        Button::new("Reset")
                            .id(ui::id("curve-reset"))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| this.reset_curve_view(cx)))
                            .help("curve-reset-help", "Reset Tone curve", "Restore the default curve in the current mode.", ACTIVATE),
                    ),
            )
            .child(controls);
        div()
            .border_b_1()
            .border_color(p.border)
            .child(trigger)
            .child(DisclosurePanel::new("tone-curve-panel", "Tone curve").px(px(t.spacing.medium)).child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_have_stable_ids_and_history_names() {
        for view in CurveView::ALL {
            assert_eq!(CurveView::from_id(view.id()), Some(view));
        }
        assert_eq!(CurveView::from_id("nope"), None);
        let mut settings = Settings::default();
        assert_eq!(point_value(Channel::Rgb, &settings), "Linear");
        *settings.curve.point_mut(Channel::Rgb) = PointCurve::MEDIUM_CONTRAST;
        assert_eq!(point_value(Channel::Rgb, &settings), "Medium Contrast");
        settings.curve.point_mut(Channel::Red).insert(90, 110);
        assert_eq!((point_label(Channel::Red), point_value(Channel::Red, &settings)), ("Red curve", "3 points".into()));
    }

    /// The backdrop is the channel being edited, or all three together.
    #[test]
    fn the_backdrop_follows_the_view() {
        let mut histogram = Histogram::empty();
        histogram.r[10] = 90;
        histogram.b[40] = 30;
        let red = backdrop(&histogram, CurveView::Point(Channel::Red));
        let all = backdrop(&histogram, CurveView::Parametric);
        assert!(red[10] > 0.4 && red[40] == 0.0);
        assert!(all[10] > 0.1 && all[40] > 0.0 && all[10] < red[10]);
    }
}
