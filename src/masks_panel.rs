//! The Masks panel and what the masking tool draws on the photo (L26).
//!
//! The panel is in Develop's right column while the tool is on: how a new component joins
//! (a mask of its own, or added to, subtracted from or intersected with the selected mask),
//! the three shapes, the list of masks and their components (an mkit `LayerPanel`), the
//! selected component's own settings, the overlay, and the selected mask's local sliders.
//! The handles and the brush's outline are painted in the viewport's overlay layer.

use crate::shortcuts::Command;
use crate::develop_help::{ControlHelp, ACTIVATE, CHOOSE, SLIDER};
use gpui_pre::{Bounds, Context, Div, Entity, Hsla, MouseButton, MouseDownEvent, PathBuilder, Point, Subscription, Window, div, fill, point, prelude::*, px, size};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::checkbox::{self, Checkbox};
use mkit::layer_panel::{self, LayerKind, LayerNode, LayerPanel};
use mkit::precision_slider::{self, PrecisionSlider};
use mkit::segmented_control::{self, Item as Segment, SegmentedControl};
use mkit::select::{self, OptionItem, Select};
use mkit::viewport::OverlayFrame;

use crate::app::Laika;
use crate::imaging::detect::{Detect, Part};
use crate::imaging::masks::{Blend, Local, Masks, Range, Shape};
use crate::masking::{self, Destination, Kind, OVERLAYS, Pick, RangeKind, brush_radius, handles, local_text};
use crate::ui::{self, MONO, group_label, layout, palette, section_title, theme};

/// The brush's four sliders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrushPart {
    Size,
    Feather,
    Flow,
    Density,
}

impl BrushPart {
    const ALL: [BrushPart; 4] = [BrushPart::Size, BrushPart::Feather, BrushPart::Flow, BrushPart::Density];

    fn label(self) -> &'static str {
        match self {
            BrushPart::Size => "Size",
            BrushPart::Feather => "Feather",
            BrushPart::Flow => "Flow",
            BrushPart::Density => "Density",
        }
    }
}

pub struct MaskControls {
    pub list: Entity<LayerPanel>,
    /// What the list shows, to tell when it has to be told again.
    rows: Vec<LayerNode>,
    /// Masks whose components are folded away in the list, by their place.
    folded: Vec<usize>,
    pub into: Entity<SegmentedControl>,
    pub blend: Entity<SegmentedControl>,
    pub amount: Entity<PrecisionSlider>,
    pub locals: Vec<(Local, Entity<PrecisionSlider>)>,
    pub brush: Vec<(BrushPart, Entity<PrecisionSlider>)>,
    pub auto: Entity<Checkbox>,
    pub erase: Entity<Checkbox>,
    /// The selected radial gradient's feather.
    pub feather: Entity<PrecisionSlider>,
    /// People, and which part of them: choosing one finds it.
    pub people: Entity<Select>,
    /// The selected range's numbers, 0 to 100: from, to and smoothness (a colour range uses
    /// only the first, as its tolerance).
    pub range: Vec<Entity<PrecisionSlider>>,
    pub overlay: Entity<Checkbox>,
    pub overlay_colour: Entity<SegmentedControl>,
    pub overlay_opacity: Entity<PrecisionSlider>,
}

/// A list row's id: `m2` is the third mask, `m2c0` its first component.
fn row_id(mask: usize, component: Option<usize>) -> String {
    match component {
        Some(c) => format!("m{mask}c{c}"),
        None => format!("m{mask}"),
    }
}

fn parse_row(id: &str) -> Option<(usize, Option<usize>)> {
    let rest = id.strip_prefix('m')?;
    match rest.split_once('c') {
        Some((mask, component)) => Some((mask.parse().ok()?, Some(component.parse().ok()?))),
        None => Some((rest.parse().ok()?, None)),
    }
}

/// The list's rows for `masks`: a group for each mask, with its eye, and under it a row for
/// each component saying how it joins.
fn rows(masks: &Masks, folded: &[usize], looking: &dyn Fn(&Shape) -> bool) -> Vec<LayerNode> {
    masks
        .masks
        .iter()
        .enumerate()
        .map(|(m, mask)| {
            let components = mask
                .components
                .iter()
                .enumerate()
                .map(|(c, component)| {
                    let how = if component.invert { format!("{}, inverted", component.blend.label()) } else { component.blend.label().to_string() };
                    // What is still being found says so.
                    let how = if looking(&component.shape) { format!("{how} · looking…") } else { how };
                    LayerNode::layer(row_id(m, Some(c)), component.shape.label()).with_detail(how)
                })
                .collect();
            let name = if mask.invert { format!("{} (inverted)", mask.name) } else { mask.name.clone() };
            let mut group = LayerNode::group(row_id(m, None), name, components).with_visibility(mask.on);
            if let LayerKind::Group { expanded, .. } = &mut group.kind {
                *expanded = !folded.contains(&m);
            }
            group
        })
        .collect()
}

pub fn new_controls(cx: &mut Context<Laika>) -> (MaskControls, Vec<Subscription>) {
    let list = cx.new(|_| LayerPanel::controlled("Masks", Vec::new(), None).lockable(false).guidance(crate::develop_help::SUPPORTED));
    let into = cx.new(|_| {
        SegmentedControl::controlled("New component goes", Destination::ALL.iter().map(|d| Segment::new(d.id(), d.label())).collect(), Some("new".into()))
    });
    let blend =
        cx.new(|_| SegmentedControl::controlled("Component combines by", Blend::ALL.iter().map(|b| Segment::new(b.id(), b.label())).collect(), Some("add".into())));
    let amount = cx.new(|_| PrecisionSlider::controlled("Mask amount", 100.0, 0.0, 200.0, 1.0).reset_value(100.0));
    let locals: Vec<(Local, Entity<PrecisionSlider>)> = Local::ALL
        .iter()
        .map(|&local| {
            let (min, max, step) = local.range();
            let slider = cx.new(|_| {
                let slider = PrecisionSlider::controlled(format!("Mask {}", local.label().to_lowercase()), 0.0, min as f64, max as f64, step as f64)
                    .reset_value(0.0)
                    .bipolar(min < 0.0);
                match local {
                    Local::Temp => slider.track_gradient(gpui_pre::rgb(0x4f7fd6), gpui_pre::rgb(0xd9c34a)),
                    Local::Tint => slider.track_gradient(gpui_pre::rgb(0x5fb85f), gpui_pre::rgb(0xc95fc0)),
                    _ => slider,
                }
            });
            (local, slider)
        })
        .collect();
    let start = masking::Brush::default();
    let brush: Vec<(BrushPart, Entity<PrecisionSlider>)> = BrushPart::ALL
        .iter()
        .map(|&part| {
            let (value, min) = match part {
                BrushPart::Size => (start.size, 1.0),
                BrushPart::Feather => (start.feather, 0.0),
                BrushPart::Flow => (start.flow, 1.0),
                BrushPart::Density => (start.density, 1.0),
            };
            (part, cx.new(|_| PrecisionSlider::controlled(format!("Brush {}", part.label().to_lowercase()), value as f64, min, 100.0, 1.0)))
        })
        .collect();
    let auto = cx.new(|_| Checkbox::controlled("Auto mask", false));
    let erase = cx.new(|_| Checkbox::controlled("Erase", false));
    let feather = cx.new(|_| PrecisionSlider::controlled("Gradient feather", 50.0, 0.0, 100.0, 1.0));
    let people = cx.new(|_| Select::controlled("People", Part::ALL.iter().map(|part| OptionItem::new(part.id(), part.label())).collect(), None));
    let range: Vec<Entity<PrecisionSlider>> =
        ["Range from", "Range to", "Range smoothness"].iter().map(|name| cx.new(|_| PrecisionSlider::controlled(*name, 0.0, 0.0, 100.0, 1.0))).collect();
    let overlay = cx.new(|_| Checkbox::controlled("Show overlay", true));
    let overlay_colour =
        cx.new(|_| SegmentedControl::controlled("Overlay colour", OVERLAYS.iter().map(|(id, label, _)| Segment::new(*id, *label)).collect(), Some(OVERLAYS[0].0.into())));
    let overlay_opacity = cx.new(|_| PrecisionSlider::controlled("Overlay opacity", 50.0, 0.0, 100.0, 1.0));

    let mut subscriptions = vec![
        cx.subscribe(&list, |this, _, e: &layer_panel::ActiveChanged, cx| {
            if let Some((mask, component)) = e.0.as_deref().and_then(parse_row) {
                this.masking.whole = component.is_none();
                this.select_mask(Some(mask), component, cx);
            }
        }),
        cx.subscribe(&list, |this, _, e: &layer_panel::VisibilityChanged, cx| {
            if let Some((mask, None)) = parse_row(&e.id) {
                this.set_mask_on(mask, e.visible, cx);
            }
        }),
        cx.subscribe(&list, |this, _, e: &layer_panel::GroupExpandedChanged, cx| {
            if let Some((mask, None)) = parse_row(&e.id) {
                let folded = &mut this.masking.controls.folded;
                folded.retain(|m| *m != mask);
                if !e.expanded {
                    folded.push(mask);
                }
                cx.notify();
            }
        }),
        cx.subscribe(&list, |this, _, e: &layer_panel::ReorderRequested, cx| this.reorder_mask_row(&e.id, e.index, cx)),
        cx.subscribe(&into, |this, _, e: &segmented_control::ValueChanged, cx| {
            if let Some(into) = e.0.as_deref().and_then(Destination::from_id) {
                this.masking.into = into;
                cx.notify();
            }
        }),
        cx.subscribe(&blend, |this, _, e: &segmented_control::ValueChanged, cx| {
            if let Some(blend) = e.0.as_deref().and_then(Blend::from_id) {
                this.set_component_blend(blend, cx);
            }
        }),
        cx.subscribe(&auto, |this, _, e: &checkbox::ChangeRequested, cx| {
            this.masking.brush.auto = e.0;
            cx.notify();
        }),
        cx.subscribe(&erase, |this, _, e: &checkbox::ChangeRequested, cx| {
            this.masking.brush.erase = e.0;
            cx.notify();
        }),
        cx.subscribe(&feather, |this, _, e: &precision_slider::ChangeRequested, cx| this.set_radial_feather(e.0 as f32, cx)),
        cx.subscribe(&people, |this, _, e: &select::ValueChanged, cx| {
            if let Some(part) = e.0.as_deref().and_then(Part::from_id) {
                this.find_in_photo(Detect::Person(part), cx);
            }
        }),
        cx.subscribe(&overlay, |this, _, e: &checkbox::ChangeRequested, cx| {
            if this.masking.overlay != e.0 {
                this.toggle_mask_overlay(cx);
            }
        }),
        cx.subscribe(&overlay_colour, |this, _, e: &segmented_control::ValueChanged, cx| {
            if let Some(colour) = e.0.as_deref().and_then(|id| OVERLAYS.iter().position(|(o, ..)| *o == id)) {
                let opacity = this.masking.overlay_opacity;
                this.set_mask_overlay(colour, opacity, cx);
            }
        }),
        cx.subscribe(&overlay_opacity, |this, _, e: &precision_slider::ChangeRequested, cx| {
            let colour = this.masking.overlay_colour;
            this.set_mask_overlay(colour, e.0 as f32, cx);
        }),
    ];
    subscriptions.push(cx.subscribe(&amount, |this, _, e: &precision_slider::ChangeRequested, cx| {
        let Some(mask) = this.selected_mask() else { return };
        this.edit_masks(format!("mask-{mask}-amount"), format!("Amount {:.0}%", e.0), cx, |masks| {
            masks.masks[mask].adjust.set_amount(e.0 as f32);
        });
    }));
    for (local, slider) in &locals {
        let local = *local;
        subscriptions.push(cx.subscribe(slider, move |this, _, e: &precision_slider::ChangeRequested, cx| this.set_mask_local(local, e.0 as f32, cx)));
    }
    for (index, slider) in range.iter().enumerate() {
        subscriptions.push(cx.subscribe(slider, move |this, _, e: &precision_slider::ChangeRequested, cx| this.set_range_slider(index, e.0 as f32 / 100.0, cx)));
    }
    for (part, slider) in &brush {
        let part = *part;
        subscriptions.push(cx.subscribe(slider, move |this, _, e: &precision_slider::ChangeRequested, cx| {
            let value = e.0 as f32;
            let brush = &mut this.masking.brush;
            match part {
                BrushPart::Size => brush.size = value,
                BrushPart::Feather => brush.feather = value,
                BrushPart::Flow => brush.flow = value,
                BrushPart::Density => brush.density = value,
            }
            cx.notify();
        }));
    }
    let controls =
        MaskControls { list, rows: Vec::new(), folded: Vec::new(), into, blend, amount, locals, brush, auto, erase, feather, people, range, overlay, overlay_colour, overlay_opacity };
    (controls, subscriptions)
}

/// A range's numbers as its three sliders show them, each 0 to 1: from, to, smoothness.
fn range_numbers(range: &Range) -> [f32; 3] {
    match *range {
        Range::Luminance { low, high, feather } => [low, high, feather],
        Range::Colour { tolerance, .. } => [tolerance, 0.0, 0.0],
        Range::Depth { near, far, feather } => [near, far, feather],
    }
}

/// What the tool draws over the photo, in the loupe's world coordinates (pixels of the photo
/// as shown), so it stays put through a pan or a zoom without being worked out again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    /// The selected gradient's outline, and its softer inner lines.
    pub lines: Vec<Vec<Point<f32>>>,
    pub faint: Vec<Vec<Point<f32>>>,
    pub handles: Vec<Point<f32>>,
    /// The brush: its radius in world pixels, its feather (0–1), and whether it erases.
    pub brush: Option<(f32, f32, bool)>,
}

/// Paint the tool's marks in the viewport's overlay layer.
pub fn paint_marks(marks: &Marks, frame: &OverlayFrame, window: &mut Window, cx: &mut gpui_pre::App) {
    let t = theme(cx);
    let (line, shade): (Hsla, Hsla) = (t.colors.focus.into(), gpui_pre::hsla(0.0, 0.0, 0.0, 0.55));
    let place = |at: Point<f32>| {
        let local = frame.transform.world_to_screen(at);
        point(frame.bounds.origin.x + px(local.x), frame.bounds.origin.y + px(local.y))
    };
    let stroke = |points: &[Point<gpui_pre::Pixels>], width: f32, colour: Hsla, window: &mut Window| {
        let Some((first, rest)) = points.split_first() else { return };
        let mut path = PathBuilder::stroke(px(width));
        path.move_to(*first);
        for at in rest {
            path.line_to(*at);
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, colour);
        }
    };
    window.with_content_mask(Some(gpui_pre::ContentMask { bounds: frame.bounds }), |window| {
        for (lines, width, alpha) in [(&marks.faint, 1.0, 0.55), (&marks.lines, 1.5, 1.0)] {
            for points in lines {
                let on_screen: Vec<_> = points.iter().map(|at| place(*at)).collect();
                stroke(&on_screen, width + 2.0, shade.opacity(alpha), window);
                stroke(&on_screen, width, line.opacity(alpha), window);
            }
        }
        for at in &marks.handles {
            let at = place(*at);
            let square = |half: f32| Bounds::new(point(at.x - px(half), at.y - px(half)), size(px(half * 2.0), px(half * 2.0)));
            window.paint_quad(fill(square(5.5), shade));
            window.paint_quad(fill(square(4.0), line));
        }
        // The brush's outline follows the pointer: its edge, and inside it where the feather begins.
        if let (Some((radius, feather, erase)), Some(pointer)) = (marks.brush, frame.pointer) {
            let centre = point(frame.bounds.origin.x + px(pointer.x), frame.bounds.origin.y + px(pointer.y));
            let on_screen = radius * frame.transform.scale;
            let circle = |r: f32| -> Vec<Point<gpui_pre::Pixels>> {
                (0..=48)
                    .map(|i| {
                        let a = i as f32 / 48.0 * std::f32::consts::TAU;
                        point(centre.x + px(r * a.cos()), centre.y + px(r * a.sin()))
                    })
                    .collect()
            };
            let colour = if erase { gpui_pre::hsla(0.0, 0.0, 1.0, 1.0) } else { line };
            stroke(&circle(on_screen), 3.0, shade, window);
            stroke(&circle(on_screen), 1.2, colour, window);
            if feather > 0.02 && on_screen * (1.0 - feather) > 2.0 {
                stroke(&circle(on_screen * (1.0 - feather)), 1.0, colour.opacity(0.6), window);
            }
        }
    });
}

impl Laika {
    /// What to draw over the photo for the selection as it stands.
    fn mask_marks(&self, cx: &gpui_pre::App) -> Option<Marks> {
        if !self.masking.on || self.loupe.show_before.get() {
            return None;
        }
        let space = self.mask_space(cx)?;
        let aspect = space.aspect();
        let mut marks = Marks::default();
        let masks = self.masks();
        let outline = |rect: [f32; 4]| -> Vec<Point<f32>> {
            [[rect[0], rect[1]], [rect[2], rect[1]], [rect[2], rect[3]], [rect[0], rect[3]], [rect[0], rect[1]]].iter().map(|at| space.to_world(*at)).collect()
        };
        // The box being dragged around an object.
        if let Some((start, at)) = self.masking.box_being_drawn() {
            marks.lines.push(outline([start[0], start[1], at[0], at[1]]));
        }
        if let Some((mask, component)) = self.selected_component() {
            let shape = &masks.masks[mask].components[component].shape;
            marks.handles = handles(shape, aspect).into_iter().map(|(_, at)| space.to_world(at)).collect();
            match *shape {
                Shape::Linear { from, to } => {
                    // Three lines across the gradient: full strength, the middle, and nothing.
                    let (dx, dy) = (to[0] - from[0], (to[1] - from[1]) / aspect);
                    let length = dx.hypot(dy);
                    if length > 1e-5 {
                        let (px_, py_) = (-dy / length, dx / length);
                        let across = |at: [f32; 2]| -> Vec<Point<f32>> {
                            [-3.0f32, 3.0].iter().map(|k| space.to_world([at[0] + px_ * k, at[1] + py_ * k * aspect])).collect()
                        };
                        marks.lines.push(across(from));
                        marks.lines.push(across(to));
                        marks.faint.push(across([(from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0]));
                    }
                }
                Shape::Radial { centre, radius, angle, feather } => {
                    let (sin, cos) = angle.to_radians().sin_cos();
                    let ellipse = |scale: f32| -> Vec<Point<f32>> {
                        (0..=72)
                            .map(|i| {
                                let a = i as f32 / 72.0 * std::f32::consts::TAU;
                                let (u, v) = (radius[0] * scale * a.cos(), radius[1] * scale * a.sin());
                                space.to_world([centre[0] + u * cos - v * sin, centre[1] + (u * sin + v * cos) * aspect])
                            })
                            .collect()
                    };
                    marks.lines.push(ellipse(1.0));
                    if feather > 0.02 && feather < 0.98 {
                        marks.faint.push(ellipse(1.0 - feather));
                    }
                }
                Shape::Brush { .. } => {
                    let brush = self.masking.brush;
                    marks.brush = Some((space.in_world(brush_radius(brush.size)), brush.feather / 100.0, brush.erase));
                }
                // The box an object was asked for in.
                Shape::Detected { what: Detect::Object { rect }, .. } => marks.faint.push(outline(rect)),
                Shape::Detected { .. } | Shape::Range { .. } => {}
            }
        }
        Some(marks)
    }

    /// Bring the panel's controls and the marks on the photo in line with the photo and the
    /// selection. Called every frame while the tool is on.
    pub(crate) fn sync_mask_controls(&mut self, cx: &mut Context<Self>) {
        let masks = self.masks();
        let looking = |shape: &Shape| self.found_state(shape).is_some_and(|state| state == "Looking…");
        let rows = rows(&masks, &self.masking.controls.folded, &looking);
        if rows != self.masking.controls.rows {
            self.masking.controls.rows = rows.clone();
            self.masking.controls.list.update(cx, |list, cx| list.set_layers(rows, cx));
        }
        let active = self.selected_mask().map(|mask| {
            let component = self.selected_component().map(|(_, c)| c).filter(|_| !self.masking.whole);
            row_id(mask, component)
        });
        if self.masking.controls.list.read(cx).active() != active.as_deref() {
            self.masking.controls.list.update(cx, |list, cx| list.set_active(active, cx));
        }
        // Adding to a mask needs a mask.
        let into = if self.selected_mask().is_none() { Destination::NewMask } else { self.masking.into };
        self.masking.into = into;
        let set_segment = |control: &Entity<SegmentedControl>, id: &str, cx: &mut Context<Self>| {
            if control.read(cx).value() != Some(id) {
                control.update(cx, |control, cx| control.set_value(Some(id.into()), cx));
            }
        };
        let set_slider = |slider: &Entity<PrecisionSlider>, value: f32, cx: &mut Context<Self>| {
            if slider.read(cx).value() != value as f64 {
                slider.update(cx, |slider, cx| slider.set_value(value as f64, cx));
            }
        };
        let set_check = |check: &Entity<Checkbox>, on: bool, cx: &mut Context<Self>| {
            if check.read(cx).is_checked() != on {
                check.update(cx, |check, cx| check.set_checked(on, cx));
            }
        };
        let controls = &self.masking.controls;
        set_segment(&controls.into, into.id(), cx);
        if let Some((mask, component)) = self.selected_component() {
            let component = &masks.masks[mask].components[component];
            set_segment(&controls.blend, component.blend.id(), cx);
            if let Shape::Radial { feather, .. } = component.shape {
                set_slider(&controls.feather, (feather * 100.0).round(), cx);
            }
            if let Shape::Range { range, .. } = &component.shape {
                for (slider, value) in controls.range.iter().zip(range_numbers(range)) {
                    set_slider(slider, (value * 100.0).round(), cx);
                }
            }
        }
        let adjust = self.selected_mask().map(|mask| masks.masks[mask].adjust).unwrap_or_default();
        set_slider(&controls.amount, f32::from(adjust.amount()), cx);
        for (local, slider) in &controls.locals {
            set_slider(slider, adjust.get(*local), cx);
        }
        let brush = self.masking.brush;
        for (part, slider) in &controls.brush {
            let value = match part {
                BrushPart::Size => brush.size,
                BrushPart::Feather => brush.feather,
                BrushPart::Flow => brush.flow,
                BrushPart::Density => brush.density,
            };
            set_slider(slider, value, cx);
        }
        set_check(&controls.auto, brush.auto, cx);
        set_check(&controls.erase, brush.erase, cx);
        set_check(&controls.overlay, self.masking.overlay, cx);
        set_segment(&controls.overlay_colour, OVERLAYS[self.masking.overlay_colour.min(OVERLAYS.len() - 1)].0, cx);
        set_slider(&controls.overlay_opacity, self.masking.overlay_opacity, cx);
        if let Some(index) = self.selected_mask() {
            self.sync_point_colours(crate::point_colour_panel::ColourScope::Mask(index), cx);
        }
        self.sync_mask_marks(cx);
    }

    /// The marks on the photo, kept current (also when the tool has just been put away).
    pub(crate) fn sync_mask_marks(&mut self, cx: &mut Context<Self>) {
        let marks = self.mask_marks(cx);
        if *self.loupe.marks.borrow() != marks {
            *self.loupe.marks.borrow_mut() = marks;
            self.viewport.update(cx, |_, cx| cx.notify());
        }
    }

    /// A row dragged (or moved with ⌥↑/⌥↓) in the list: a mask among the masks, or a
    /// component within its mask, where the order decides how they combine.
    fn reorder_mask_row(&mut self, id: &str, index: usize, cx: &mut Context<Self>) {
        let Some((mask, component)) = parse_row(id) else { return };
        let masks = self.masks();
        let Some(name) = masks.masks.get(mask).map(|m| m.name.clone()) else { return };
        let key = format!("mask-order-{}", self.photo().history.len());
        match component {
            Some(c) if c < masks.masks[mask].components.len() => {
                let to = index.min(masks.masks[mask].components.len() - 1);
                self.edit_masks(key, format!("{name}: reorder"), cx, |masks| {
                    let moved = masks.masks[mask].components.remove(c);
                    masks.masks[mask].components.insert(to, moved);
                });
                self.masking.component = Some(to);
            }
            None => {
                let to = index.min(masks.masks.len() - 1);
                self.edit_masks(key, format!("Move {name}"), cx, |masks| {
                    let moved = masks.masks.remove(mask);
                    masks.masks.insert(to, moved);
                });
                self.masking.mask = Some(to);
            }
            _ => {}
        }
        cx.notify();
    }

    /// One of the selected range's three sliders moved (`value` is 0 to 1).
    fn set_range_slider(&mut self, index: usize, value: f32, cx: &mut Context<Self>) {
        let what = ["from", "to", "smoothness"][index.min(2)];
        self.set_range(what, cx, |range| match (range, index) {
            // The two ends never cross.
            (Range::Luminance { low, high, .. }, 0) => *low = value.min(*high),
            (Range::Luminance { low, high, .. }, 1) => *high = value.max(*low),
            (Range::Luminance { feather, .. }, _) => *feather = value,
            (Range::Colour { tolerance, .. }, _) => *tolerance = value,
            (Range::Depth { near, far, .. }, 0) => *near = value.min(*far),
            (Range::Depth { near, far, .. }, 1) => *far = value.max(*near),
            (Range::Depth { feather, .. }, _) => *feather = value,
        });
    }

    /// Put the selected mask's sliders back to nothing.
    pub fn reset_mask_adjustments(&mut self, cx: &mut Context<Self>) {
        let Some(mask) = self.selected_mask() else { return };
        let name = self.masks().masks[mask].name.clone();
        self.edit_masks(format!("mask-reset-{}", self.photo().history.len()), format!("{name}: reset"), cx, |masks| masks.masks[mask].adjust = Default::default());
    }

    /// A slider with its label and value, as the Basic panel lays them out.
    fn mask_slider_row(&self, label: &'static str, slider: Entity<PrecisionSlider>, value: String, quiet: bool, reset: Option<Local>, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        let slider = self.develop_slider(slider, cx);
        let description = match label {
            "Size" => "Change the brush diameter.",
            "Feather" => "Soften the boundary of the brush or gradient.",
            "Flow" => "Change how fast paint builds up as you brush.",
            "Density" => "Limit the strength that brush strokes can reach.",
            "From" => "Set the low end of the selected range.",
            "To" => "Set the high end of the selected range.",
            "Smooth" => "Soften the falloff at the ends of the selected range.",
            "Tolerance" => "Select colors farther away from the sampled color.",
            "Opacity" => "Change how strongly the overlay covers the photo.",
            "Exposure" => "Brighten or darken the masked area.",
            "Contrast" => "Change tonal contrast inside the mask.",
            "Highlights" => "Change the brightest details inside the mask.",
            "Shadows" => "Change the darkest details inside the mask.",
            "Whites" => "Set the brightest tones inside the mask.",
            "Blacks" => "Set the darkest tones inside the mask.",
            "Temp" => "Warm or cool the masked area.",
            "Tint" => "Tint the masked area toward green or magenta.",
            "Texture" => "Change the fine texture inside the mask.",
            "Amount" => "Change the strength of all adjustments in this mask.",
            "Clarity" => "Change midtone edge contrast inside the mask.",
            "Dehaze" => "Change the haze inside the mask.",
            "Saturation" => "Change the strength of colors inside the mask.",
            "Sharpness" => "Change fine edge definition inside the mask.",
            "Noise" => "Change noise reduction inside the mask.",
            _ => "Adjust this part of the mask.",
        };
        div()
            .h(px(t.controls.small))
            .flex()
            .items_center()
            .gap(px(t.spacing.small))
            .child(
                div().w(ui::scaled(layout::LABEL, cx)).flex_none().whitespace_nowrap().text_color(p.text_muted).child(label).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        if let (2, Some(local)) = (e.click_count, reset)
                            && this.prefs.value(&crate::settings::SLIDER_DOUBLE_RESET)
                        {
                            this.set_mask_local(local, 0.0, cx);
                        }
                    }),
                ),
            )
            .child(div().flex_1().min_w(px(0.0)).child(slider.help(&format!("mask-slider-{}-help", label.to_lowercase()), label, description, SLIDER)))
            .child(
                div()
                    .w(ui::scaled(layout::VALUE_WIDTH, cx))
                    .h(px(20.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .px(px(5.0))
                    .rounded(px(t.radii.small))
                    .bg(p.background)
                    .font_family(MONO)
                    .text_size(px(t.typography.caption))
                    .text_color(if quiet { p.text_muted } else { p.text })
                    .child(value),
            )
    }

    /// The Masks panel, in the right column while the tool is on.
    pub fn render_mask_panel(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.masking.on || !self.has_photos() {
            return None;
        }
        let p = palette(cx);
        let t = theme(cx);
        let masks = self.masks();
        let mask = self.selected_mask();
        let selected = self.selected_component();
        let shape = selected.map(|(m, c)| masks.masks[m].components[c].shape.clone());
        let pending = self.masking.pending;
        let button = |label: &'static str, key: &'static str| Button::new(label).id(ui::id(key)).variant(ButtonVariant::Secondary).size(ButtonSize::Small);
        let shapes = Kind::ALL.map(|kind| {
            let active = pending == Some(kind);
            div().debug_selector(move || format!("mask-new-{}", kind.id())).flex_1().flex().flex_col().child(
                {
                    let description = match kind {
                        Kind::Brush => "Paint the affected area by hand.",
                        Kind::Linear => "Fade the adjustment across a straight line.",
                        Kind::Radial => "Fade the adjustment around an oval.",
                    };
                    Button::new(kind.short())
                    .aria_label(kind.label())
                    .id(ui::id(&format!("mask-new-{}", kind.id())))
                    .variant(if active { ButtonVariant::Default } else { ButtonVariant::Secondary })
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(move |this, _, _, cx| this.start_component(kind, cx)))
                    .help(&format!("mask-shape-{}-help", kind.id()), kind.label(), description, ACTIVATE)
                },
            )
        });
        let picking = self.masking.picking;
        let hint = match (pending, picking, &shape) {
            (Some(Kind::Linear), ..) => "Drag on the photo: from where the effect is full to where it ends.",
            (Some(Kind::Radial), ..) => "Drag on the photo from the centre outwards.",
            (_, Some(Pick::Object), _) => "Drag a box on the photo around the thing to select.",
            (_, Some(Pick::Colour), _) => "Click the colour on the photo.",
            (_, _, Some(Shape::Brush { .. })) => "Paint on the photo. The wheel still zooms.",
            (_, _, Some(Shape::Range { range: Range::Colour { .. }, .. })) => "Click the photo to pick another colour.",
            (_, _, Some(Shape::Linear { .. } | Shape::Radial { .. })) => "Drag the handles on the photo to move or reshape it.",
            (_, _, Some(_)) => "",
            _ => "Choose what the mask is made of.",
        };
        let small = |label: &'static str, key: String, active: bool| {
            Button::new(label).id(ui::id(&key)).variant(if active { ButtonVariant::Default } else { ButtonVariant::Secondary }).size(ButtonSize::Small)
        };
        let cell = |key: String, button| div().debug_selector(move || key.clone()).flex_1().flex().flex_col().child(button);
        // (Where the system finds nothing in photos, only what Laika finds itself is offered.)
        let finds = [(Detect::Subject, "Subject"), (Detect::Sky, "Sky"), (Detect::Background, "Background")]
            .into_iter()
            .filter(|(what, _)| crate::host::FINDS_IN_PHOTOS || *what == Detect::Sky)
            .map(|(what, label)| {
                let key = format!("mask-find-{}", what.key());
                let description = match what {
                    Detect::Subject => "Find the main subject in the photo.",
                    Detect::Sky => "Find the sky in the photo.",
                    _ => "Find the area behind the main subject.",
                };
                cell(key.clone(), small(label, key.clone(), false)
                    .on_click(cx.listener(move |this, _, _, cx| this.find_in_photo(what, cx)))
                    .help(&format!("{key}-help"), label, description, ACTIVATE))
            })
            .collect::<Vec<_>>();
        let object = cell(
            "mask-find-object".into(),
            small("Object", "mask-find-object".into(), picking == Some(Pick::Object))
                .on_click(cx.listener(|this, _, _, cx| this.start_object(cx)))
                .help("mask-object-help", "Object", "Find the object inside a box you draw on the photo.", ACTIVATE),
        );
        let people = self.masking.controls.people.clone();
        let ranges = RangeKind::ALL
            .into_iter()
            .filter(|kind| crate::host::FINDS_IN_PHOTOS || *kind != RangeKind::Depth)
            .map(|kind| {
                let key = format!("mask-range-{}", kind.id());
                let active = kind == RangeKind::Colour && picking == Some(Pick::Colour);
                let description = match kind {
                    RangeKind::Luminance => "Select pixels in a range of brightness values.",
                    RangeKind::Colour => "Select colors close to a color you sample.",
                    RangeKind::Depth => "Select pixels in a range of distances.",
                };
                cell(key.clone(), small(kind.label(), key.clone(), active)
                    .on_click(cx.listener(move |this, _, _, cx| this.start_range(kind, cx)))
                    .help(&format!("{key}-help"), kind.label(), description, ACTIVATE))
            })
            .collect::<Vec<_>>();
        let found_state = shape.as_ref().and_then(|shape| self.found_state(shape));
        let range_rows: Vec<Div> = match &shape {
            Some(Shape::Range { range, .. }) => {
                let labels: &[&'static str] = match range {
                    Range::Luminance { .. } => &["From", "To", "Smooth"],
                    Range::Colour { .. } => &["Tolerance"],
                    Range::Depth { .. } => &["Near", "Far", "Smooth"],
                };
                let numbers = range_numbers(range);
                labels
                    .iter()
                    .enumerate()
                    .map(|(i, label)| {
                        let slider = self.masking.controls.range[i].clone();
                        self.mask_slider_row(label, slider, format!("{:.0}", numbers[i] * 100.0), false, None, cx)
                    })
                    .collect()
            }
            _ => Vec::new(),
        };
        let swatch = match &shape {
            Some(Shape::Range { range: Range::Colour { like, .. }, .. }) => Some(gpui_pre::rgb(u32::from(like[0]) << 16 | u32::from(like[1]) << 8 | u32::from(like[2]))),
            _ => None,
        };
        let controls = &self.masking.controls;
        let (into, blend, list, feather) = (controls.into.clone(), controls.blend.clone(), controls.list.clone(), controls.feather.clone());
        let (auto, erase, overlay, overlay_colour, overlay_opacity) =
            (controls.auto.clone(), controls.erase.clone(), controls.overlay.clone(), controls.overlay_colour.clone(), controls.overlay_opacity.clone());
        let brush_rows: Vec<Div> = controls
            .brush
            .clone()
            .into_iter()
            .map(|(part, slider)| {
                let value = slider.read(cx).value();
                self.mask_slider_row(part.label(), slider, format!("{value:.0}"), false, None, cx)
            })
            .collect();
        let adjust = mask.map(|m| masks.masks[m].adjust).unwrap_or_default();
        let amount_row = self.mask_slider_row(
            "Amount", controls.amount.clone(), format!("{}%", adjust.amount()), adjust.amount() == 100, None, cx,
        );
        let local_rows: Vec<Div> = self
            .masking
            .controls
            .locals
            .clone()
            .into_iter()
            .map(|(local, slider)| {
                let value = adjust.get(local);
                self.mask_slider_row(local.label(), slider, local_text(local, value), value == 0.0, Some(local), cx)
            })
            .collect();
        let feather_row = matches!(shape, Some(Shape::Radial { .. })).then(|| {
            let value = feather.read(cx).value();
            self.mask_slider_row("Feather", feather, format!("{value:.0}"), false, None, cx)
        });
        let point_colours = mask.filter(|_| !self.photo().settings.bw)
            .map(|index| self.render_point_colours(crate::point_colour_panel::ColourScope::Mask(index), cx));
        let cutout = self.render_cutout_controls(cx);
        let opacity_value = self.masking.overlay_opacity;
        let opacity_row = self.mask_slider_row("Opacity", overlay_opacity, format!("{opacity_value:.0}"), false, None, cx);
        let section = || div().flex().flex_col().gap(px(t.spacing.small));
        Some(
            div()
                .debug_selector(|| "mask-panel".into())
                .flex()
                .flex_col()
                .gap(px(t.spacing.medium))
                .p(px(t.spacing.medium))
                .border_b_1()
                .border_color(p.border)
                .child(section_title("Masks", cx).child(div().flex().items_center().child(crate::develop_help::panel_help("masking", "Masking", cx)).child(
                    div().debug_selector(|| "mask-done".into()).child(
                        Button::new("Done").id(ui::id("mask-done")).variant(ButtonVariant::Ghost).size(ButtonSize::Small).on_click(cx.listener(|this, _, _, cx| this.close_masking(cx)))
                            .help("mask-done-help", "Done masking", "Close the masking tool and keep its adjustments.", "Escape"),
                    ),
                )))
                .children(cutout)
                .child(
                    section()
                        .child(div().debug_selector(|| "mask-into".into()).child(into.help("tip-mask-destination", "Mask destination", "Choose whether to create a new mask or add a component to the current one.", CHOOSE)))
                        .child(div().flex().gap(px(t.spacing.small)).children(shapes))
                        .child(group_label("Select", cx))
                        .child(div().flex().gap(px(t.spacing.small)).children(finds))
                        .child(
                            div()
                                .flex()
                                .gap(px(t.spacing.small))
                                .child(object)
                                .when(crate::host::FINDS_IN_PHOTOS, |row| {
                                    row.child(div().debug_selector(|| "mask-find-people".into()).flex_1().min_w(px(0.0)).child(people.help("tip-select-people", "Select People", "Choose a person or part of a person for the mask.", CHOOSE)))
                                }),
                        )
                        .child(group_label("Range", cx))
                        .child(div().flex().gap(px(t.spacing.small)).children(ranges))
                        .when(!hint.is_empty(), |e| e.child(div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(hint))),
                )
                .when(!masks.masks.is_empty(), |e| {
                    e.child(
                        section()
                            .child(div().debug_selector(|| "mask-list".into()).child(list.help("tip-masks-and-components", "Masks and components", "Choose which mask or component you want to work on.", CHOOSE)))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(t.spacing.small))
                                    .child(div().debug_selector(|| "mask-invert".into()).flex_1().flex().flex_col().child(
                                        button("Invert", "mask-invert").disabled(mask.is_none()).on_click(cx.listener(|this, _, _, cx| {
                                            if this.masking.whole { this.invert_whole_mask(cx) } else { this.invert_selected_mask(cx) }
                                        })).help("mask-invert-help", "Invert", "Swap covered and uncovered areas.", ACTIVATE),
                                    ))
                                    .child(div().debug_selector(|| "mask-duplicate".into()).flex_1().flex().flex_col().child(
                                        button("Duplicate", "mask-duplicate").disabled(mask.is_none()).on_click(cx.listener(|this, _, _, cx| this.duplicate_selected_mask(cx)))
                                            .help("mask-duplicate-help", "Duplicate", "Copy the selected mask.", ACTIVATE),
                                    ))
                                    .child(div().debug_selector(|| "mask-delete".into()).flex_1().flex().flex_col().child(
                                        button("Delete", "mask-delete").disabled(mask.is_none()).on_click(cx.listener(|this, _, _, cx| {
                                            let whole = this.masking.whole;
                                            this.delete_selected_mask(whole, cx)
                                        })).help("mask-delete-help", "Delete", "Remove the selected mask or component.", ACTIVATE),
                                    )),
                            ),
                    )
                })
                .when_some(shape.clone(), |e, shape| {
                    e.child(
                        section()
                            .child(group_label(shape.label(), cx))
                            .child(div().debug_selector(|| "mask-blend".into()).child(blend.help("tip-component-blend", "Component blend", "Add, subtract, or intersect this component with the mask.", CHOOSE)))
                            .when(matches!(shape, Shape::Brush { .. }), |e| {
                                e.children(brush_rows).child(
                                    div()
                                        .flex()
                                        .gap(px(t.spacing.large))
                                        .child(div().debug_selector(|| "mask-auto".into()).child(auto.help("tip-auto-mask", "Auto Mask", "Keep brush strokes near colors and tones under the brush.", ACTIVATE)))
                                        .child(div().debug_selector(|| "mask-erase".into()).child(erase.help("tip-erase-brush", "Erase brush", "Remove covered areas from the brush component.", ACTIVATE))),
                                )
                            })
                            .children(feather_row)
                            .when_some(swatch, |e, colour| {
                                e.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(t.spacing.small))
                                        .child(div().w(ui::scaled(layout::LABEL, cx)).flex_none().text_color(p.text_muted).child("Colour"))
                                        .child(div().debug_selector(|| "mask-range-swatch".into()).w(px(28.0)).h(px(16.0)).rounded(px(t.radii.small)).border_1().border_color(p.border).bg(colour)),
                                )
                            })
                            .children(range_rows)
                            .when_some(found_state, |e, state| {
                                e.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(t.spacing.small))
                                        .child(div().debug_selector(|| "mask-found-state".into()).flex_1().min_w(px(0.0)).text_size(px(t.typography.caption)).text_color(p.text_muted).child(state))
                                        .child(div().debug_selector(|| "mask-find-again".into()).child(
                                            Button::new("Find again")
                                                .id(ui::id("mask-find-again"))
                                                .variant(ButtonVariant::Ghost)
                                                .size(ButtonSize::Small)
                                                .on_click(cx.listener(|this, _, _, cx| this.find_again(cx)))
                                                .help("mask-find-again-help", "Find again", "Run the detector again for this component.", ACTIVATE),
                                        )),
                                )
                            }),
                    )
                })
                .child(
                    section()
                        .child(div().debug_selector(|| "mask-overlay".into()).child(overlay.help("tip-mask-overlay", "Mask overlay", "Show where the mask applies on the photo.", Command::CycleCropGuides.label(cx))))
                        .child(div().debug_selector(|| "mask-overlay-colour".into()).child(overlay_colour.help("tip-overlay-color", "Overlay color", "Choose the display color for the mask overlay.", CHOOSE)))
                        .child(opacity_row),
                )
                .when(mask.is_some(), |e| {
                    e.child(
                        section()
                            .child(
                                div().flex().items_center().justify_between().child(group_label("Adjust where the mask applies", cx)).child(
                                    div().debug_selector(|| "mask-reset".into()).child(
                                        Button::new("Reset")
                                            .id(ui::id("mask-reset"))
                                            .variant(ButtonVariant::Ghost)
                                            .size(ButtonSize::Small)
                                            .disabled(adjust.is_zero())
                                            .on_click(cx.listener(|this, _, _, cx| this.reset_mask_adjustments(cx)))
                                            .help("mask-reset-help", "Reset local adjustments", "Restore the selected mask’s adjustment values.", ACTIVATE),
                                    ),
                                ),
                            )
                            .child(amount_row)
                            .children(point_colours)
                            .children(local_rows),
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::masks::{Component, Mask};

    #[test]
    fn the_list_names_masks_and_how_their_components_join() {
        let component = |shape: Shape, blend: Blend, invert: bool| Component { shape, blend, invert };
        let masks = Masks {
            masks: vec![
                Mask {
                    preset: None,
                    name: "Sky".into(),
                    on: true,
                    invert: false,
                    components: vec![
                        component(Shape::Linear { from: [0.5, 0.1], to: [0.5, 0.5] }, Blend::Add, false),
                        component(Shape::Brush { strokes: Vec::new() }, Blend::Subtract, true),
                    ],
                    adjust: Default::default(),
                },
                Mask {
                    preset: None,
                    name: "Face".into(),
                    on: false,
                    invert: true,
                    components: vec![component(Shape::Radial { centre: [0.5, 0.5], radius: [0.1, 0.1], angle: 0.0, feather: 0.5 }, Blend::Add, false)],
                    adjust: Default::default(),
                },
            ],
        };
        let listed = rows(&masks, &[1], &|_| false);
        assert_eq!(listed.iter().map(|row| (row.id.as_str(), row.label.as_str())).collect::<Vec<_>>(), [("m0", "Sky"), ("m1", "Face (inverted)")]);
        let LayerKind::Group { expanded, children, .. } = &listed[0].kind else { panic!("a mask is a group") };
        assert!(*expanded);
        assert_eq!(children.iter().map(|row| (row.id.as_str(), row.label.as_str())).collect::<Vec<_>>(), [("m0c0", "Linear gradient"), ("m0c1", "Brush")]);
        let LayerKind::Group { expanded, .. } = &listed[1].kind else { panic!() };
        assert!(!*expanded, "a folded mask stays folded");
        // Ids read back as places.
        assert_eq!((parse_row("m0"), parse_row("m12c3"), parse_row("x"), parse_row("mc")), (Some((0, None)), Some((12, Some(3))), None, None));
        assert_eq!(row_id(2, Some(1)), "m2c1");
    }
}
