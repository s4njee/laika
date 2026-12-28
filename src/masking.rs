//! Masking (L26): local adjustments, made where a mask says.
//!
//! - **⇧W** (or the Masking tool under the histogram) opens the Masks panel. A mask is a list
//!   of components, each a **brush**, a **linear gradient** or a **radial gradient**, that
//!   **add** to it, **subtract** from it or **intersect** with it, and a set of local sliders
//!   that apply where the mask does.
//! - A gradient is drawn by dragging on the photo and adjusted by its handles; a brush is
//!   painted, with its size, feather, flow and density, an eraser, and auto mask, which
//!   keeps the paint to pixels like the one under the brush's centre.
//! - **O** shows where the selected mask applies, in a colour and strength of your choosing.
//! - Every change is a history step, and masks are part of the photo's settings: they follow
//!   it through undo, snapshots, virtual copies, the catalog and export.
//!
//! Masks live in the photo's own coordinates (see [`crate::imaging::masks`]), so they stay on
//! what they were drawn on when the photo is cropped, straightened or corrected. This file is
//! the tool: its state, the pointer on the photo, and the edits. `masks_panel.rs` draws it.

use std::sync::Arc;

use gpui_pre::{Bounds, Context, Pixels, Point, point, px};
use mkit::viewport::{PointerInput, PointerPhase, ViewTransform};

use crate::app::{Module, Laika};
use crate::imaging::geometry::{Crop, Warp};
use crate::imaging::detect::Detect;
use crate::imaging::masks::{Blend, Component, Dab, Local, Mask, MaskSet, Masks, Range, Shape, Stroke};
use crate::imaging::Show;

/// How near a handle the pointer has to be to take hold of it, in window pixels.
const REACH: f32 = 11.0;
/// A gradient dragged out by less than this (in window pixels) was a slip, not a gradient.
const SMALLEST: f32 = 6.0;
/// A new dab is laid once the brush has moved this share of its radius.
const SPACING: f32 = 0.25;

/// The colours a mask can be shown in.
pub const OVERLAYS: [(&str, &str, [u8; 3]); 4] =
    [("red", "Red", [255, 40, 40]), ("green", "Green", [40, 220, 90]), ("blue", "Blue", [60, 120, 255]), ("white", "White", [255, 255, 255])];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Brush,
    Linear,
    Radial,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Brush, Kind::Linear, Kind::Radial];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Brush => "Brush",
            Kind::Linear => "Linear gradient",
            Kind::Radial => "Radial gradient",
        }
    }

    /// The word on its button, where there is room for one.
    pub fn short(self) -> &'static str {
        match self {
            Kind::Brush => "Brush",
            Kind::Linear => "Linear",
            Kind::Radial => "Radial",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Kind::Brush => "brush",
            Kind::Linear => "linear",
            Kind::Radial => "radial",
        }
    }
}

/// A range of the photo's own values that a component can be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeKind {
    Luminance,
    Colour,
    Depth,
}

impl RangeKind {
    pub const ALL: [RangeKind; 3] = [RangeKind::Luminance, RangeKind::Colour, RangeKind::Depth];

    pub fn label(self) -> &'static str {
        match self {
            RangeKind::Luminance => "Luminance",
            RangeKind::Colour => "Colour",
            RangeKind::Depth => "Depth",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            RangeKind::Luminance => "luminance",
            RangeKind::Colour => "colour",
            RangeKind::Depth => "depth",
        }
    }
}

/// What the next press on the photo picks, for the components that start from one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// A box around an object, dragged out.
    Object,
    /// The colour a colour range is of, clicked.
    Colour,
}

/// Where a new component goes: a mask of its own, or the selected mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    NewMask,
    Selected(Blend),
}

impl Destination {
    pub const ALL: [Destination; 4] = [Destination::NewMask, Destination::Selected(Blend::Add), Destination::Selected(Blend::Subtract), Destination::Selected(Blend::Intersect)];

    pub fn id(self) -> &'static str {
        match self {
            Destination::NewMask => "new",
            Destination::Selected(Blend::Add) => "add",
            Destination::Selected(Blend::Subtract) => "subtract",
            Destination::Selected(Blend::Intersect) => "intersect",
        }
    }

    pub fn from_id(id: &str) -> Option<Destination> {
        Self::ALL.into_iter().find(|i| i.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Destination::NewMask => "New",
            Destination::Selected(Blend::Add) => "Add",
            Destination::Selected(Blend::Subtract) => "Subtract",
            Destination::Selected(Blend::Intersect) => "Intersect",
        }
    }
}

/// The brush as the panel sets it; each stroke takes a copy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    /// 1–100: see [`brush_radius`].
    pub size: f32,
    pub feather: f32,
    pub flow: f32,
    pub density: f32,
    pub auto: bool,
    pub erase: bool,
}

impl Default for Brush {
    fn default() -> Self {
        Brush { size: 30.0, feather: 60.0, flow: 70.0, density: 100.0, auto: false, erase: false }
    }
}

/// The brush's radius, as a share of the photo's width, for a Size of 1 to 100. The slider's
/// low end is fine work, so it runs as the square: 100 is a brush a quarter of the photo wide.
pub fn brush_radius(size: f32) -> f32 {
    let s = (size / 100.0).clamp(0.0, 1.0);
    0.002 + 0.123 * s * s
}

/// A handle on the selected component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    /// A linear gradient's full-strength end, its zero end, and the middle that moves both.
    From,
    To,
    Middle,
    /// A radial gradient's centre, the end of its first radius (which also turns it) and of
    /// its second.
    Centre,
    Along,
    Across,
}

/// What the pointer is doing on the photo while its button is down.
#[derive(Clone, Debug, PartialEq)]
enum Drag {
    /// A handle of component `component` of mask `mask`; `new` when the drag is drawing it.
    Handle { mask: usize, component: usize, handle: Handle, new: bool, start: Point<Pixels>, grabbed: [f32; 2], from: Shape },
    /// A brush stroke being painted into a component: where the last dab went.
    Paint { mask: usize, component: usize, last: [f32; 2] },
    /// A box being dragged out around an object: where it began and where the pointer is.
    Box { start: [f32; 2], at: [f32; 2] },
}

/// The offset from `a` to `b` in widths of the photo (vertical ones too, so lengths compare).
fn offset(a: [f32; 2], b: [f32; 2], aspect: f32) -> (f32, f32) {
    (b[0] - a[0], (b[1] - a[1]) / aspect)
}

/// Where a radial gradient's two radius handles sit, as fractions of the photo.
pub fn radial_handles(centre: [f32; 2], radius: [f32; 2], angle: f32, aspect: f32) -> [[f32; 2]; 2] {
    let (sin, cos) = angle.to_radians().sin_cos();
    [
        [centre[0] + radius[0] * cos, centre[1] + radius[0] * sin * aspect],
        [centre[0] - radius[1] * sin, centre[1] + radius[1] * cos * aspect],
    ]
}

/// The handles of `shape` and where each is (fractions of the photo). A brush has none.
pub fn handles(shape: &Shape, aspect: f32) -> Vec<(Handle, [f32; 2])> {
    match *shape {
        Shape::Linear { from, to } => {
            vec![(Handle::From, from), (Handle::To, to), (Handle::Middle, [(from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0])]
        }
        Shape::Radial { centre, radius, angle, .. } => {
            let [along, across] = radial_handles(centre, radius, angle, aspect);
            vec![(Handle::Along, along), (Handle::Across, across), (Handle::Centre, centre)]
        }
        // A brush is painted, and what is found or ranged has no shape to pull at.
        _ => Vec::new(),
    }
}

/// `shape` (as it was when `handle` was taken hold of at `grabbed`) with the handle now at `at`.
pub fn dragged(shape: &Shape, handle: Handle, grabbed: [f32; 2], at: [f32; 2], aspect: f32) -> Shape {
    let moved = [at[0] - grabbed[0], at[1] - grabbed[1]];
    let shift = |p: [f32; 2]| [p[0] + moved[0], p[1] + moved[1]];
    match (shape.clone(), handle) {
        (Shape::Linear { to, .. }, Handle::From) => Shape::Linear { from: at, to },
        (Shape::Linear { from, .. }, Handle::To) => Shape::Linear { from, to: at },
        (Shape::Linear { from, to }, Handle::Middle) => Shape::Linear { from: shift(from), to: shift(to) },
        (Shape::Radial { centre, radius, angle, feather }, Handle::Centre) => Shape::Radial { centre: shift(centre), radius, angle, feather },
        // The first radius's handle sets its length and the way the ellipse is turned.
        (Shape::Radial { centre, radius, feather, .. }, Handle::Along) => {
            let (dx, dy) = offset(centre, at, aspect);
            let length = dx.hypot(dy).max(0.001);
            Shape::Radial { centre, radius: [length, radius[1]], angle: dy.atan2(dx).to_degrees(), feather }
        }
        (Shape::Radial { centre, radius, angle, feather }, Handle::Across) => {
            let (dx, dy) = offset(centre, at, aspect);
            Shape::Radial { centre, radius: [radius[0], dx.hypot(dy).max(0.001)], angle, feather }
        }
        (other, _) => other,
    }
}

/// A gradient as it is the moment the pointer goes down at `at`: nothing yet, to be dragged out.
fn seed(kind: Kind, at: [f32; 2]) -> (Shape, Handle) {
    match kind {
        Kind::Linear => (Shape::Linear { from: at, to: at }, Handle::To),
        Kind::Radial => (Shape::Radial { centre: at, radius: [0.001, 0.001], angle: 0.0, feather: 0.5 }, Handle::Along),
        Kind::Brush => (Shape::Brush { strokes: Vec::new() }, Handle::Centre),
    }
}

/// The name a new mask gets: "Mask 1", or the first number no mask has.
fn free_name(masks: &Masks) -> String {
    (1..).map(|n| format!("Mask {n}")).find(|name| !masks.masks.iter().any(|m| &m.name == name)).expect("a free name")
}

/// A value as the history lists it: "+0.50" for exposure, "+20" for the rest.
pub fn local_text(local: Local, value: f32) -> String {
    if local == Local::Exposure { format!("{value:+.2}") } else { format!("{value:+.0}") }
}

/// The loupe as the pointer sees it: window positions to places on the photo and back,
/// through the zoom, the crop, the straighten and whatever bends the photo.
#[derive(Clone)]
pub struct Space {
    bounds: Bounds<Pixels>,
    transform: ViewTransform,
    warp: Warp,
    crop: Crop,
}

impl Space {
    /// The place on the photo under a window position, as fractions of it.
    pub fn to_photo(&self, position: Point<Pixels>) -> [f32; 2] {
        let local = point(f32::from(position.x - self.bounds.origin.x), f32::from(position.y - self.bounds.origin.y));
        let world = self.transform.screen_to_world(local);
        let (w, h) = self.warp.size();
        let (x, y) = self.warp.to_photo_at(self.crop.left * w + world.x, self.crop.top * h + world.y, self.crop.angle);
        let (sw, sh) = self.warp.source_size();
        [x / sw, y / sh]
    }

    /// Where a place on the photo is in the loupe's world: pixels of the photo as shown.
    pub fn to_world(&self, at: [f32; 2]) -> Point<f32> {
        let (w, h) = self.warp.size();
        let (sw, sh) = self.warp.source_size();
        let (cx, cy) = self.warp.to_canvas(at[0] * sw, at[1] * sh, self.crop.angle);
        point(cx - self.crop.left * w, cy - self.crop.top * h)
    }

    /// Where a place on the photo is in the window.
    pub fn to_screen(&self, at: [f32; 2]) -> Point<Pixels> {
        let local = self.transform.world_to_screen(self.to_world(at));
        point(self.bounds.origin.x + px(local.x), self.bounds.origin.y + px(local.y))
    }

    /// The photo's width over its height.
    pub fn aspect(&self) -> f32 {
        let (w, h) = self.warp.source_size();
        w / h.max(1.0)
    }

    /// A length given in widths of the photo, in world pixels (before any bending).
    pub fn in_world(&self, widths: f32) -> f32 {
        widths * self.warp.source_size().0
    }
}

/// The masking tool's state. Its controls are in [`crate::masks_panel::MaskControls`].
pub struct Masking {
    pub on: bool,
    /// The mask the sliders belong to, and its component the handles belong to.
    pub mask: Option<usize>,
    pub component: Option<usize>,
    /// The mask's own row is the one selected in the list: Invert and Delete mean all of it.
    pub whole: bool,
    /// What a press on the photo will draw.
    pub pending: Option<Kind>,
    /// Or what it will pick: an object's box, a colour.
    pub picking: Option<Pick>,
    /// Where a new component goes.
    pub into: Destination,
    /// Show where the selected mask applies, in which of [`OVERLAYS`], and how strongly (0–100).
    pub overlay: bool,
    pub overlay_colour: usize,
    pub overlay_opacity: f32,
    pub brush: Brush,
    drag: Option<Drag>,
    /// Where the pointer is over the photo, for the brush's outline.
    pub pointer: Option<Point<Pixels>>,
    pub controls: crate::masks_panel::MaskControls,
}

impl Masking {
    pub fn new(controls: crate::masks_panel::MaskControls) -> Self {
        Masking {
            on: false,
            mask: None,
            component: None,
            whole: false,
            pending: None,
            picking: None,
            into: Destination::NewMask,
            overlay: true,
            overlay_colour: 0,
            overlay_opacity: 50.0,
            brush: Brush::default(),
            drag: None,
            pointer: None,
            controls,
        }
    }
}

impl Masking {
    /// The box being dragged out around an object, as two corners on the photo.
    pub fn box_being_drawn(&self) -> Option<([f32; 2], [f32; 2])> {
        match self.drag {
            Some(Drag::Box { start, at }) => Some((start, at)),
            _ => None,
        }
    }
}

impl Laika {
    /// The active photo's masks.
    pub fn masks(&self) -> Arc<Masks> {
        if self.has_photos() { self.photo().settings.masks.get() } else { Arc::default() }
    }

    /// The selected mask, if the photo (still) has it.
    pub fn selected_mask(&self) -> Option<usize> {
        self.masking.mask.filter(|&i| i < self.masks().masks.len())
    }

    /// The selected component of the selected mask.
    pub fn selected_component(&self) -> Option<(usize, usize)> {
        let mask = self.selected_mask()?;
        let component = self.masking.component.filter(|&c| c < self.masks().masks[mask].components.len())?;
        Some((mask, component))
    }

    /// ⇧W: open the Masks panel, or put it away.
    pub fn toggle_masking(&mut self, cx: &mut Context<Self>) {
        self.close_annotate(cx);
        if !self.has_photos() || self.photo().exif.video.is_some() {
            return;
        }
        if self.masking.on {
            return self.close_masking(cx);
        }
        // One tool has the photo at a time.
        self.close_retouch(cx);
        if self.crop_tool.is_some() {
            self.close_crop_tool(true, cx);
        }
        self.close_white_picker(cx);
        self.target = None;
        self.lens_panel.guided = false;
        self.set_module(Module::Develop, cx);
        self.masking.on = true;
        self.warm_detectors(cx);
        if self.selected_mask().is_none() {
            self.masking.mask = (!self.masks().masks.is_empty()).then_some(0);
            self.masking.component = self.masking.mask.map(|_| 0);
        }
        self.request_develop(cx);
        cx.notify();
    }

    pub fn close_masking(&mut self, cx: &mut Context<Self>) {
        if !self.masking.on {
            return;
        }
        self.finish_mask_drag(cx);
        self.masking.on = false;
        if matches!(self.target, Some(crate::target::TargetTool::PointColour(crate::point_colour_panel::ColourScope::Mask(_)))) {
            self.cancel_point_picker(cx);
        }
        self.masking.pending = None;
        self.masking.picking = None;
        self.masking.pointer = None;
        self.request_develop(cx);
        cx.notify();
    }

    /// What the loupe shows in place of the plain photo while the tool is on: the selected
    /// mask, tinted.
    pub fn mask_show(&self) -> Option<Show> {
        if matches!(self.target, Some(crate::target::TargetTool::PointColour(_))) {
            return None;
        }
        let mask = self.selected_mask().filter(|_| self.masking.on && self.masking.overlay && self.module == Module::Develop)?;
        let (_, _, colour) = OVERLAYS[self.masking.overlay_colour.min(OVERLAYS.len() - 1)];
        let opacity = (self.masking.overlay_opacity.clamp(0.0, 100.0) * 2.55).round() as u8;
        Some(Show::Overlay { mask: mask.min(255) as u8, colour, opacity })
    }

    /// O: show or hide where the selected mask applies.
    pub fn toggle_mask_overlay(&mut self, cx: &mut Context<Self>) {
        self.masking.overlay = !self.masking.overlay;
        self.request_develop(cx);
        cx.notify();
    }

    pub fn set_mask_overlay(&mut self, colour: usize, opacity: f32, cx: &mut Context<Self>) {
        self.masking.overlay_colour = colour.min(OVERLAYS.len() - 1);
        self.masking.overlay_opacity = opacity.clamp(0.0, 100.0);
        self.request_develop(cx);
        cx.notify();
    }

    /// Select a mask (and one of its components, or its first).
    pub fn select_mask(&mut self, mask: Option<usize>, component: Option<usize>, cx: &mut Context<Self>) {
        self.finish_mask_drag(cx);
        if self.masking.mask != mask
            && matches!(self.target, Some(crate::target::TargetTool::PointColour(crate::point_colour_panel::ColourScope::Mask(_))))
        {
            self.cancel_point_picker(cx);
        }
        self.masking.mask = mask;
        if let Some(index) = mask {
            self.sync_point_colours(crate::point_colour_panel::ColourScope::Mask(index), cx);
        }
        self.masking.component = mask.map(|_| component.unwrap_or(0));
        self.masking.pending = None;
        self.masking.picking = None;
        self.request_develop(cx);
        cx.notify();
    }

    // ---------------------------------------------------------------- edits

    /// Change the photo's masks as one history step.
    pub(crate) fn edit_masks(&mut self, key: impl Into<String>, value: impl Into<String>, cx: &mut Context<Self>, change: impl FnOnce(&mut Masks)) {
        if !self.has_photos() {
            return;
        }
        let mut masks = (*self.masks()).clone();
        change(&mut masks);
        let (key, value) = (key.into(), value.into());
        self.edit(cx, |photo| {
            photo.settings.masks = MaskSet::of(masks);
            photo.record(key, "Mask", value);
        });
    }

    /// Show the photo with `masks` without making a history step of it: a drag on its way.
    fn preview_masks(&mut self, masks: Masks, cx: &mut Context<Self>) {
        self.photo_mut().settings.masks = MaskSet::transient(masks);
        self.request_develop(cx);
        cx.notify();
    }

    /// A slider of the selected mask moved.
    pub fn set_mask_local(&mut self, local: Local, value: f32, cx: &mut Context<Self>) {
        let Some(mask) = self.selected_mask() else { return };
        let name = self.masks().masks[mask].name.clone();
        // Moves of one slider fold into one step, as a drag of a global slider does.
        self.edit_masks(format!("mask-{mask}-{}", local.id()), format!("{name}: {} {}", local.label(), local_text(local, value)), cx, |masks| {
            masks.masks[mask].adjust.set(local, value)
        });
    }

    /// Switch a mask on or off (its eye in the list).
    pub fn set_mask_on(&mut self, mask: usize, on: bool, cx: &mut Context<Self>) {
        let Some(name) = self.masks().masks.get(mask).map(|m| m.name.clone()) else { return };
        self.edit_masks(format!("mask-{mask}-on"), format!("{name} {}", if on { "on" } else { "off" }), cx, |masks| masks.masks[mask].on = on);
    }

    /// Turn the selected component inside out, or with none selected the whole mask.
    pub fn invert_selected_mask(&mut self, cx: &mut Context<Self>) {
        let Some(mask) = self.selected_mask() else { return };
        let component = self.selected_component().map(|(_, c)| c);
        let name = self.masks().masks[mask].name.clone();
        self.edit_masks(format!("mask-invert-{}", self.photo().history.len()), format!("Invert {name}"), cx, |masks| match component {
            Some(c) => masks.masks[mask].components[c].invert ^= true,
            None => masks.masks[mask].invert ^= true,
        });
    }

    /// Turn the whole selected mask inside out.
    pub fn invert_whole_mask(&mut self, cx: &mut Context<Self>) {
        let Some(mask) = self.selected_mask() else { return };
        let name = self.masks().masks[mask].name.clone();
        self.edit_masks(format!("mask-invert-{}", self.photo().history.len()), format!("Invert {name}"), cx, |masks| masks.masks[mask].invert ^= true);
    }

    /// A copy of the selected mask, after it, selected.
    pub fn duplicate_selected_mask(&mut self, cx: &mut Context<Self>) {
        let Some(mask) = self.selected_mask() else { return };
        let masks = self.masks();
        let mut copy = masks.masks[mask].clone();
        copy.preset = None;
        // A duplicate is a local adjustment mask; only the original controls transparency.
        for part in &mut copy.components {
            if let Shape::Detected { what, .. } = &mut part.shape && *what == Detect::CutoutSubject {
                *what = Detect::Subject;
            }
        }
        copy.name = format!("{} copy", copy.name);
        let name = copy.name.clone();
        self.edit_masks(format!("mask-duplicate-{}", self.photo().history.len()), format!("Duplicate as {name}"), cx, |masks| masks.masks.insert(mask + 1, copy));
        self.masking.mask = Some(mask + 1);
        self.masking.component = Some(0);
        self.masking.whole = true;
        cx.notify();
    }

    /// Delete the selected component; the mask goes with its last one. With the mask's own
    /// row selected (`whole`), the mask goes.
    pub fn delete_selected_mask(&mut self, whole: bool, cx: &mut Context<Self>) {
        let Some(mask) = self.selected_mask() else { return };
        let masks = self.masks();
        let name = masks.masks[mask].name.clone();
        let component = self.selected_component().map(|(_, c)| c).filter(|_| !whole && masks.masks[mask].components.len() > 1);
        let key = format!("mask-delete-{}", self.photo().history.len());
        match component {
            Some(c) => {
                let what = masks.masks[mask].components[c].shape.label().to_lowercase();
                self.edit_masks(key, format!("Delete {what} from {name}"), cx, |masks| {
                    masks.masks[mask].components.remove(c);
                });
                self.masking.component = Some(c.saturating_sub(1));
            }
            None => {
                self.edit_masks(key, format!("Delete {name}"), cx, |masks| {
                    masks.masks.remove(mask);
                });
                let left = self.masks().masks.len();
                self.masking.mask = (left > 0).then(|| mask.min(left - 1));
                self.masking.component = self.masking.mask.map(|_| 0);
            }
        }
        self.request_develop(cx);
        cx.notify();
    }

    /// How the selected component combines with those before it.
    pub fn set_component_blend(&mut self, blend: Blend, cx: &mut Context<Self>) {
        let Some((mask, component)) = self.selected_component() else { return };
        let name = self.masks().masks[mask].name.clone();
        self.edit_masks(format!("mask-{mask}-{component}-blend"), format!("{name}: {}", blend.label()), cx, |masks| {
            masks.masks[mask].components[component].blend = blend
        });
    }

    /// The selected radial gradient's feather, 0 to 100.
    pub fn set_radial_feather(&mut self, feather: f32, cx: &mut Context<Self>) {
        let Some((mask, component)) = self.selected_component() else { return };
        let name = self.masks().masks[mask].name.clone();
        self.edit_masks(format!("mask-{mask}-{component}-feather"), format!("{name}: Feather {feather:.0}"), cx, |masks| {
            if let Shape::Radial { feather: f, .. } = &mut masks.masks[mask].components[component].shape {
                *f = (feather / 100.0).clamp(0.0, 1.0);
            }
        });
    }

    /// A shape button in the panel: a brush is ready to paint with at once; a gradient waits
    /// for a drag on the photo.
    pub fn start_component(&mut self, kind: Kind, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        self.finish_mask_drag(cx);
        self.masking.picking = None;
        // Nothing selected to add to: it is a new mask whatever the switch says.
        let into = if self.selected_mask().is_none() { Destination::NewMask } else { self.masking.into };
        if kind != Kind::Brush {
            self.masking.pending = (self.masking.pending != Some(kind)).then_some(kind);
            if self.selected_mask().is_none() {
                self.masking.into = into;
            }
            return cx.notify();
        }
        self.masking.pending = None;
        let (shape, _) = seed(Kind::Brush, [0.5, 0.5]);
        self.add_component(shape, into, cx);
    }

    /// Where a new component goes as things stand: the selected mask, if there is one and
    /// the switch says so.
    fn destination(&self) -> Destination {
        if self.selected_mask().is_none() { Destination::NewMask } else { self.masking.into }
    }

    /// Find something in the photo and make a component of where it is. The component is
    /// there at once; its map follows when the search (in the background) comes back.
    pub fn find_in_photo(&mut self, what: Detect, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        self.finish_mask_drag(cx);
        (self.masking.pending, self.masking.picking) = (None, None);
        let stamp = self.source_stamp(self.selected);
        // Asking again for what wasn't found last time is asking again.
        self.finder.failed.remove(&(stamp.clone(), what.key()));
        let map = crate::imaging::masks::known_map(&stamp, &what.key());
        let into = self.destination();
        self.add_component(Shape::Detected { what, map, of: stamp }, into, cx);
        self.finder.look_again();
    }

    pub(crate) fn remove_background(&mut self, cx: &mut Context<Self>) {
        let what = Detect::CutoutSubject;
        if !self.has_photos() || self.photo().exif.video.is_some() || !crate::imaging::detect::supported(&what) {
            return;
        }
        self.set_module(Module::Develop, cx);
        if !self.masking.on {
            self.toggle_masking(cx);
        }
        self.finish_mask_drag(cx);
        self.masking.overlay = false;
        self.masking.pending = None;
        self.masking.picking = None;
        let stamp = self.source_stamp(self.selected);
        self.finder.failed.remove(&(stamp.clone(), what.key()));
        if let Some(index) = crate::imaging::cutout::mask_index(&self.masks()) {
            if !self.masks().masks[index].on {
                self.set_mask_on(index, true, cx);
            }
            self.select_mask(Some(index), None, cx);
            self.masking.into = Destination::Selected(Blend::Add);
        } else {
            let map = crate::imaging::masks::known_map(&stamp, &what.key());
            self.add_component(Shape::Detected { what, map, of: stamp }, Destination::NewMask, cx);
        }
        self.finder.look_again();
        self.ensure_found(self.selected, cx);
        self.request_develop(cx);
        cx.notify();
    }

    pub(crate) fn set_cutout_background(&mut self, background: crate::imaging::cutout::Background, cx: &mut Context<Self>) {
        if self.photo().settings.cutout_background != background {
            self.edit(cx, |photo| {
                photo.settings.cutout_background = background;
                photo.record("cutout-background", "Cutout background", "");
            });
        }
    }

    /// The Object button: the next drag on the photo is a box around the thing to find.
    pub fn start_object(&mut self, cx: &mut Context<Self>) {
        self.finish_mask_drag(cx);
        self.masking.pending = None;
        self.masking.picking = (self.masking.picking != Some(Pick::Object)).then_some(Pick::Object);
        cx.notify();
    }

    /// A range button: luminance is there at once, a colour waits for a click on the photo,
    /// and depth needs the photo's file to hold a depth map.
    pub fn start_range(&mut self, kind: RangeKind, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        self.finish_mask_drag(cx);
        (self.masking.pending, self.masking.picking) = (None, None);
        let into = self.destination();
        match kind {
            RangeKind::Luminance => {
                self.add_component(Shape::Range { range: Range::Luminance { low: 0.6, high: 1.0, feather: 0.15 }, map: None, of: String::new() }, into, cx);
            }
            RangeKind::Colour => {
                self.masking.picking = Some(Pick::Colour);
                cx.notify();
            }
            RangeKind::Depth => {
                let stamp = self.source_stamp(self.selected);
                let known = crate::imaging::masks::known_map(&stamp, crate::mask_finder::DEPTH);
                // The file says at once whether it has one: no component is made in vain.
                let map = known.or_else(|| {
                    let file = match &self.photo().origin {
                        crate::catalog::Origin::File { path } | crate::catalog::Origin::ApplePhotos { path, .. } => Some(path.clone()),
                        crate::catalog::Origin::Sample(_) => None,
                    };
                    let map = file.and_then(|file| (self.finder.depth)(&file))?;
                    let id = crate::imaging::masks::put_map(map);
                    crate::imaging::masks::learn_map(&stamp, crate::mask_finder::DEPTH, id);
                    Some(id)
                });
                match map {
                    Some(map) => {
                        let range = Range::Depth { near: 0.0, far: 0.4, feather: 0.1 };
                        self.add_component(Shape::Range { range, map: Some(map), of: stamp }, into, cx);
                    }
                    None => self.show_notice("This photo's file has no depth map. Portrait-mode photos from a phone do.", cx),
                }
            }
        }
    }

    /// Change the selected range component's numbers, as one step for a slider's whole drag.
    pub fn set_range(&mut self, what: &str, cx: &mut Context<Self>, change: impl FnOnce(&mut Range)) {
        let Some((mask, component)) = self.selected_component() else { return };
        let name = self.masks().masks[mask].name.clone();
        self.edit_masks(format!("mask-{mask}-{component}-range-{what}"), format!("{name}: range {what}"), cx, |masks| {
            if let Shape::Range { range, .. } = &mut masks.masks[mask].components[component].shape {
                change(range);
            }
        });
    }

    /// Put `shape` into the photo's masks as `into` says, as a history step, and select it.
    fn add_component(&mut self, shape: Shape, into: Destination, cx: &mut Context<Self>) -> (usize, usize) {
        let place = self.place_for(into);
        let label = shape.label().to_lowercase();
        let masks = self.masks();
        let value = match into {
            Destination::NewMask => format!("New {label}"),
            Destination::Selected(blend) => format!("{}: {} {label}", masks.masks[place.0].name, blend.label()),
        };
        self.edit_masks(format!("mask-new-{}", self.photo().history.len()), value, cx, |masks| insert(masks, shape, into, place));
        self.masking.mask = Some(place.0);
        self.masking.component = Some(place.1);
        self.masking.whole = false;
        self.masking.into = Destination::Selected(Blend::Add);
        cx.notify();
        place
    }

    /// The mask and component index a new component would get.
    fn place_for(&self, into: Destination) -> (usize, usize) {
        let masks = self.masks();
        match (into, self.selected_mask()) {
            (Destination::Selected(_), Some(mask)) => (mask, masks.masks[mask].components.len()),
            _ => (masks.masks.len(), 0),
        }
    }

    // ---------------------------------------------------------------- the pointer on the photo

    /// The loupe's geometry, when the photo on show is the one being edited.
    pub(crate) fn mask_space(&self, cx: &gpui_pre::App) -> Option<Space> {
        let bounds = self.loupe.bounds.get()?;
        let prepared = self.preview.prepared.as_ref().filter(|_| self.preview.photo == Some(self.selected))?;
        let transform = self.loupe.live_transform(bounds.size).unwrap_or_else(|| self.viewport.read(cx).transform());
        let settings = self.photo().settings;
        Some(Space { bounds, transform, warp: prepared.warp(&settings), crop: settings.crop })
    }

    /// The source's colour at a place on the photo, for auto mask.
    fn colour_at(&self, at: [f32; 2]) -> Option<[u8; 3]> {
        let prepared = self.preview.prepared.as_ref().filter(|_| self.preview.photo == Some(self.selected))?;
        let positive = prepared.positive(&self.photo().settings);
        let prepared = positive.as_deref().unwrap_or(prepared);
        let (w, h) = (prepared.width(), prepared.height());
        let light = crate::imaging::geometry::light_at(&prepared.source.rgb, (w, h), (at[0] * w as f32, at[1] * h as f32))?;
        Some(light.map(|c| c.round().clamp(0.0, 255.0) as u8))
    }

    fn dab(&self, at: [f32; 2]) -> Dab {
        Dab { x: at[0], y: at[1], like: if self.masking.brush.auto { self.colour_at(at) } else { None } }
    }

    /// The viewport says what the pointer is doing over the photo.
    pub(crate) fn mask_pointer(&mut self, e: &PointerInput, cx: &mut Context<Self>) {
        if !self.masking.on || self.loupe.show_before.get() {
            return;
        }
        let Some(bounds) = self.loupe.bounds.get() else { return };
        let position = point(bounds.origin.x + px(e.local.x), bounds.origin.y + px(e.local.y));
        match e.phase {
            PointerPhase::Pressed => self.mask_press(position, cx),
            PointerPhase::Moved | PointerPhase::Dragged => self.mask_move(position, cx),
            PointerPhase::Released => self.mask_release(Some(position), cx),
            PointerPhase::Left => self.mask_pointer_left(cx),
        }
    }

    pub(crate) fn mask_press(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(space) = self.mask_space(cx) else { return };
        let at = space.to_photo(position);
        let aspect = space.aspect();
        match self.masking.picking {
            // A colour range of the colour under the pointer.
            Some(Pick::Colour) => {
                self.masking.picking = None;
                if let Some(like) = self.colour_at(at) {
                    let into = self.destination();
                    self.add_component(Shape::Range { range: Range::Colour { like, tolerance: 0.25 }, map: None, of: String::new() }, into, cx);
                }
                return;
            }
            Some(Pick::Object) => {
                self.masking.drag = Some(Drag::Box { start: at, at });
                return cx.notify();
            }
            None => {}
        }
        // A gradient waiting to be drawn starts here.
        if let Some(kind) = self.masking.pending.take() {
            let into = if self.selected_mask().is_none() { Destination::NewMask } else { self.masking.into };
            let (shape, handle) = seed(kind, at);
            let (mask, component) = self.place_for(into);
            let mut masks = (*self.masks()).clone();
            insert(&mut masks, shape.clone(), into, (mask, component));
            self.masking.mask = Some(mask);
            self.masking.component = Some(component);
            self.masking.whole = false;
            self.masking.drag = Some(Drag::Handle { mask, component, handle, new: true, start: position, grabbed: at, from: shape });
            return self.preview_masks(masks, cx);
        }
        let Some((mask, component)) = self.selected_component() else { return };
        let masks = self.masks();
        let shape = masks.masks[mask].components[component].shape.clone();
        if matches!(shape, Shape::Brush { .. }) {
            // A stroke: the brush as it is set now, and its first dab.
            let brush = self.masking.brush;
            let stroke = Stroke {
                radius: brush_radius(brush.size),
                feather: brush.feather / 100.0,
                flow: brush.flow / 100.0,
                density: brush.density / 100.0,
                erase: brush.erase,
                dabs: vec![self.dab(at)],
            };
            let mut masks = (*masks).clone();
            if let Shape::Brush { strokes } = &mut masks.masks[mask].components[component].shape {
                strokes.push(Arc::new(stroke));
            }
            self.masking.drag = Some(Drag::Paint { mask, component, last: at });
            return self.preview_masks(masks, cx);
        }
        // A colour range picks its colour again from wherever is clicked.
        if let Shape::Range { range: Range::Colour { .. }, .. } = shape {
            if let Some(picked) = self.colour_at(at) {
                self.set_range("colour", cx, |range| {
                    if let Range::Colour { like, .. } = range {
                        *like = picked;
                    }
                });
            }
            return;
        }
        // A gradient: the handle within reach, nearest first.
        let near = handles(&shape, aspect)
            .into_iter()
            .map(|(handle, place)| {
                let on_screen = space.to_screen(place);
                (f32::from(on_screen.x - position.x).hypot(f32::from(on_screen.y - position.y)), handle, place)
            })
            .filter(|(distance, ..)| *distance <= REACH)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, handle, _)) = near {
            self.masking.drag = Some(Drag::Handle { mask, component, handle, new: false, start: position, grabbed: at, from: shape });
            cx.notify();
        }
    }

    pub(crate) fn mask_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.masking.pointer = Some(position);
        let Some(drag) = self.masking.drag.clone() else { return cx.notify() };
        let Some(space) = self.mask_space(cx) else { return };
        let at = space.to_photo(position);
        let aspect = space.aspect();
        let mut masks = (*self.masks()).clone();
        match drag {
            Drag::Handle { mask, component, handle, grabbed, from, new, .. } => {
                let Some(target) = masks.masks.get_mut(mask).and_then(|m| m.components.get_mut(component)) else { return };
                // An end follows the pointer itself; the rest move by as much as it has moved.
                let hold = match handle {
                    Handle::Middle | Handle::Centre => grabbed,
                    _ => at,
                };
                target.shape = dragged(&from, handle, hold, at, aspect);
                // A radial gradient is drawn as a circle; its handles make an ellipse of it after.
                if let (true, Shape::Radial { radius, angle, .. }) = (new, &mut target.shape) {
                    (radius[1], *angle) = (radius[0], 0.0);
                }
            }
            Drag::Box { start, .. } => {
                self.masking.drag = Some(Drag::Box { start, at });
                return cx.notify();
            }
            Drag::Paint { mask, component, last } => {
                let radius = brush_radius(self.masking.brush.size);
                let (dx, dy) = offset(last, at, aspect);
                let gap = dx.hypot(dy);
                let step = (radius * SPACING).max(0.0005);
                if gap < step {
                    return;
                }
                let Some(Shape::Brush { strokes }) = masks.masks.get_mut(mask).and_then(|m| m.components.get_mut(component)).map(|c| &mut c.shape) else { return };
                let Some(stroke) = strokes.last_mut() else { return };
                let mut grown = (**stroke).clone();
                // Dabs all along the way, so a fast move leaves a line and not a row of dots.
                let count = (gap / step).floor() as usize;
                let mut placed = last;
                for i in 1..=count {
                    let f = i as f32 * step / gap;
                    placed = [last[0] + (at[0] - last[0]) * f, last[1] + (at[1] - last[1]) * f];
                    grown.dabs.push(self.dab(placed));
                }
                *stroke = Arc::new(grown);
                self.masking.drag = Some(Drag::Paint { mask, component, last: placed });
            }
        }
        self.preview_masks(masks, cx);
    }

    /// The pointer left the photo.
    pub(crate) fn mask_pointer_left(&mut self, cx: &mut Context<Self>) {
        if self.masking.pointer.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn mask_release(&mut self, position: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let Some(drag) = self.masking.drag.take() else { return };
        let mut masks = (*self.masks()).clone();
        let key = format!("mask-drag-{}", self.photo().history.len());
        match drag {
            Drag::Handle { mask, component, new, start, from, .. } => {
                let Some(m) = masks.masks.get(mask) else { return };
                // A handle taken hold of and let go where it was changes nothing.
                if !new && m.components.get(component).is_some_and(|c| c.shape == from) {
                    self.photo_mut().settings.masks = MaskSet::of(masks);
                    return cx.notify();
                }
                let label = m.components.get(component).map_or("gradient", |c| c.shape.label()).to_lowercase();
                // A press without a drag draws nothing.
                let slipped = position.is_none_or(|end| f32::from(end.x - start.x).hypot(f32::from(end.y - start.y)) < SMALLEST);
                if new && slipped {
                    let alone = m.components.len() <= 1;
                    if alone {
                        masks.masks.remove(mask);
                    } else {
                        masks.masks[mask].components.remove(component);
                    }
                    // Nothing was made: back to the masks as they were, with no history step.
                    self.photo_mut().settings.masks = MaskSet::of(masks);
                    self.masking.mask = self.masking.mask.filter(|_| !alone);
                    self.masking.component = self.selected_mask().map(|_| component.saturating_sub(1));
                    self.request_develop(cx);
                    return cx.notify();
                }
                let name = m.name.clone();
                let value = if new { format!("New {label}") } else { format!("{name}: move {label}") };
                self.edit_masks(key, value, cx, |current| *current = masks);
                if new {
                    self.masking.into = Destination::Selected(Blend::Add);
                }
            }
            Drag::Box { start, at } => {
                self.masking.picking = None;
                let rect = [start[0].min(at[0]), start[1].min(at[1]), start[0].max(at[0]), start[1].max(at[1])].map(|v| v.clamp(0.0, 1.0));
                // A box with nothing in it asks for nothing.
                if rect[2] - rect[0] < 0.01 || rect[3] - rect[1] < 0.01 {
                    return cx.notify();
                }
                self.find_in_photo(Detect::Object { rect }, cx);
            }
            Drag::Paint { mask, .. } => {
                let name = masks.masks.get(mask).map(|m| m.name.clone()).unwrap_or_default();
                let what = if self.masking.brush.erase { "erase" } else { "brush stroke" };
                self.edit_masks(key, format!("{name}: {what}"), cx, |current| *current = masks);
            }
        }
    }

    /// A drag that never got its release (the tool closed, another mask was chosen) ends here.
    fn finish_mask_drag(&mut self, cx: &mut Context<Self>) {
        if self.masking.drag.is_some() {
            let at = self.masking.pointer;
            self.mask_release(at, cx);
        }
    }

    /// Keep the tool honest, every frame: off where it can't work, and its selection on
    /// masks the photo has (an undo, or another photo, may have taken them away).
    pub fn sync_masking(&mut self, cx: &mut Context<Self>) {
        if !self.masking.on {
            // Nothing of the tool is left on the photo.
            return self.sync_mask_marks(cx);
        }
        // Another tool has the photo, or there is no photo to mask.
        let another_target = self.target.is_some_and(|tool| !matches!(tool, crate::target::TargetTool::PointColour(_)));
        let blocked = !self.has_photos() || self.module != Module::Develop || self.crop_tool.is_some() || another_target || self.lens_panel.guided || self.picker.on;
        if blocked {
            self.masking.on = false;
            self.masking.pending = None;
            self.masking.picking = None;
            self.masking.drag = None;
            self.request_develop(cx);
            return self.sync_mask_marks(cx);
        }
        let count = self.masks().masks.len();
        if self.masking.mask.is_some_and(|m| m >= count) {
            self.masking.mask = count.checked_sub(1);
            self.masking.component = self.masking.mask.map(|_| 0);
            if matches!(self.target, Some(crate::target::TargetTool::PointColour(crate::point_colour_panel::ColourScope::Mask(_)))) {
                self.cancel_point_picker(cx);
            }
        }
        if let Some(mask) = self.masking.mask {
            let components = self.masks().masks[mask].components.len();
            if self.masking.component.is_some_and(|c| c >= components) {
                self.masking.component = components.checked_sub(1);
            }
        }
        self.sync_mask_controls(cx);
    }
}

/// Put `shape` into `masks` at `place`, as a mask of its own or as a component of one.
fn insert(masks: &mut Masks, shape: Shape, into: Destination, place: (usize, usize)) {
    match into {
        Destination::Selected(blend) if place.0 < masks.masks.len() => {
            let at = place.1.min(masks.masks[place.0].components.len());
            masks.masks[place.0].components.insert(at, Component { shape, blend, invert: false });
        }
        _ => {
            let name = free_name(masks);
            masks.masks.push(Mask { name, preset: None, on: true, invert: false, components: vec![Component { shape, blend: Blend::Add, invert: false }], adjust: Default::default() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4
    }

    #[test]
    fn a_radial_gradients_handles_follow_its_shape_and_set_it_back() {
        let aspect = 1.5;
        let shape = Shape::Radial { centre: [0.5, 0.5], radius: [0.2, 0.1], angle: 30.0, feather: 0.5 };
        let found = handles(&shape, aspect);
        let place = |handle: Handle| found.iter().find(|(h, _)| *h == handle).unwrap().1;
        // The first radius's handle is a fifth of the width from the centre, turned 30° towards
        // the bottom of the photo (the engine's convention), in widths on both axes.
        let along = place(Handle::Along);
        let (dx, dy) = offset([0.5, 0.5], along, aspect);
        assert!((dx.hypot(dy) - 0.2).abs() < 1e-5 && (dy.atan2(dx).to_degrees() - 30.0).abs() < 1e-3, "{dx} {dy}");
        let (dx, dy) = offset([0.5, 0.5], place(Handle::Across), aspect);
        assert!((dx.hypot(dy) - 0.1).abs() < 1e-5 && (dy.atan2(dx).to_degrees() - 120.0).abs() < 1e-3);

        // Dragging a handle to where it already is changes nothing…
        for handle in [Handle::Along, Handle::Across, Handle::Centre] {
            let Shape::Radial { centre, radius, angle, .. } = dragged(&shape, handle, place(handle), place(handle), aspect) else { panic!() };
            assert!(near(centre, [0.5, 0.5]) && near(radius, [0.2, 0.1]) && (angle - 30.0).abs() < 1e-3, "{handle:?}");
        }
        // …the first radius's handle turns and stretches it, the second only stretches, and
        // the centre carries the whole gradient.
        let Shape::Radial { radius, angle, .. } = dragged(&shape, Handle::Along, along, [0.5, 0.5 + 0.3 * aspect], aspect) else { panic!() };
        assert!(near(radius, [0.3, 0.1]) && (angle - 90.0).abs() < 1e-3);
        let Shape::Radial { radius, angle, .. } = dragged(&shape, Handle::Across, place(Handle::Across), [0.9, 0.5], aspect) else { panic!() };
        assert!(near(radius, [0.2, 0.4]) && angle == 30.0);
        let Shape::Radial { centre, radius, .. } = dragged(&shape, Handle::Centre, [0.52, 0.5], [0.62, 0.4], aspect) else { panic!() };
        assert!(near(centre, [0.6, 0.4]) && near(radius, [0.2, 0.1]));
    }

    #[test]
    fn a_linear_gradients_ends_move_alone_and_its_middle_moves_both() {
        let shape = Shape::Linear { from: [0.5, 0.2], to: [0.5, 0.6] };
        let found = handles(&shape, 1.5);
        assert!(found.iter().any(|(h, p)| *h == Handle::Middle && near(*p, [0.5, 0.4])));
        assert_eq!(dragged(&shape, Handle::To, [0.5, 0.6], [0.7, 0.9], 1.5), Shape::Linear { from: [0.5, 0.2], to: [0.7, 0.9] });
        assert_eq!(dragged(&shape, Handle::From, [0.5, 0.2], [0.1, 0.1], 1.5), Shape::Linear { from: [0.1, 0.1], to: [0.5, 0.6] });
        let Shape::Linear { from, to } = dragged(&shape, Handle::Middle, [0.5, 0.4], [0.6, 0.5], 1.5) else { panic!() };
        assert!(near(from, [0.6, 0.3]) && near(to, [0.6, 0.7]));
        // A brush has no handles, and a handle that isn't its own leaves a shape alone.
        assert!(handles(&Shape::Brush { strokes: Vec::new() }, 1.5).is_empty());
        assert_eq!(dragged(&shape, Handle::Centre, [0.0, 0.0], [0.5, 0.5], 1.5), shape);
    }

    #[test]
    fn new_components_go_where_they_are_sent() {
        let mut masks = Masks::default();
        let (linear, handle) = seed(Kind::Linear, [0.3, 0.3]);
        assert_eq!(handle, Handle::To, "a new linear gradient is dragged out by its far end");
        insert(&mut masks, linear, Destination::NewMask, (0, 0));
        // "Add" with no such mask makes one too.
        insert(&mut masks, seed(Kind::Radial, [0.5, 0.5]).0, Destination::Selected(Blend::Subtract), (5, 0));
        assert_eq!(masks.masks.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Mask 1", "Mask 2"]);
        assert!(masks.masks.iter().all(|m| m.on && !m.invert && m.adjust.is_zero() && m.components[0].blend == Blend::Add));
        insert(&mut masks, seed(Kind::Brush, [0.0, 0.0]).0, Destination::Selected(Blend::Subtract), (0, 1));
        assert_eq!(masks.masks[0].components.len(), 2);
        assert_eq!((masks.masks[0].components[1].shape.kind(), masks.masks[0].components[1].blend), ("brush", Blend::Subtract));
        // A name freed by a deleted mask is used again.
        masks.masks.remove(0);
        assert_eq!(free_name(&masks), "Mask 1");
    }

    #[test]
    fn the_brush_grows_gently_then_fast() {
        assert!(brush_radius(1.0) < 0.003 && brush_radius(1.0) > 0.0);
        assert!((brush_radius(100.0) - 0.125).abs() < 1e-6);
        assert!(brush_radius(50.0) < brush_radius(100.0) / 3.0, "half the slider is well under half the size");
        assert_eq!(brush_radius(500.0), brush_radius(100.0));
        assert_eq!((local_text(Local::Exposure, 0.5), local_text(Local::Contrast, -20.0)), ("+0.50".to_string(), "-20".to_string()));
        assert!(Destination::ALL.into_iter().all(|i| Destination::from_id(i.id()) == Some(i)));
    }
}
