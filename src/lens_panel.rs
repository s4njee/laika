//! The Lens corrections and Transform panels (L21).
//!
//! **Lens corrections**
//! - *Enable profile corrections* undoes the distortion and vignetting of the photo's lens,
//!   from its profile in the Lensfun database. The lens is the one the photo's EXIF names;
//!   the box under it picks another. Distortion and Vignetting say how much of the profile's
//!   correction to apply (100 is all of it).
//! - *Remove chromatic aberration* brings red and blue back over green towards the corners,
//!   from the profile when it has the measurements and from the photo itself when it hasn't.
//! - *Manual* Distortion and Vignetting (with its Midpoint) work on any photo.
//! - *Defringe* takes the colour out of purple and green edges; each has an amount and the
//!   range of hues it takes.
//!
//! **Transform**
//! - *Upright* corrects perspective from the photo: Level, Vertical (level, and verticals made
//!   vertical), Full (horizontals too), Auto (whichever of those the photo clearly supports,
//!   kept moderate), or Guided: draw two to four lines on the photo along things that should
//!   be vertical or horizontal.
//! - The sliders work by hand, on top of Upright.
//! - *Constrain crop* keeps the crop on the part of the canvas the photo still covers.
//!
//! Each panel's header switch turns its work off without losing it.

use crate::develop_help::{ControlHelp, ACTIVATE, CHOOSE};
use std::borrow::Cow;

use gpui_pre::{
    AppContext, Bounds, Context, CursorStyle, Div, Entity, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PathBuilder, Pixels, Point, Subscription, Task, canvas, div, fill, point, prelude::*, px, size,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::checkbox::{self, Checkbox};
use mkit::combobox::{self, Combobox};
use mkit::disclosure::DisclosurePanel;
use mkit::segmented_control::{self, Item as Segment, SegmentedControl};
use mkit::slider::{self, Slider};
use mkit::switch::{self, Switch};

use crate::app::{Module, Laika};
use crate::catalog::Photo;
use crate::workspace::Section;
use crate::develop::{adjustment_header, panel_trigger, toggler};
use crate::imaging::geometry::{self, Warp};
use crate::imaging::lens::{self, GREEN_HUE, LensSettings, MAX_GUIDES, PURPLE_HUE, TransformSettings, UprightMode};
use crate::imaging::perspective::{self, Rectify};
use crate::imaging::{Crop, Param};
use crate::ui::{self, MONO, group_label, layout, palette, theme};

/// The panels' ids among the Develop panels.
pub const LENS_PANEL: &str = "lens";
pub const TRANSFORM_PANEL: &str = "transform";
/// The lens box's entry for "the lens the photo names".
const FROM_EXIF: &str = "exif";
/// How near the pointer must be to a guide's end to take hold of it, in points.
const GUIDE_REACH: f32 = 10.0;
/// A guide shorter than this on screen is a slip, not a line.
const GUIDE_MIN: f32 = 14.0;

/// Upright's choices as the panel lays them out.
const UPRIGHT_ROWS: [[UprightMode; 3]; 2] =
    [[UprightMode::Off, UprightMode::Auto, UprightMode::Guided], [UprightMode::Level, UprightMode::Vertical, UprightMode::Full]];

/// A guide being drawn or moved: which one, and which of its ends follows the pointer.
#[derive(Clone, Copy, Debug)]
pub struct GuideDrag {
    index: usize,
    end: usize,
    /// It is a new line, to be dropped again if it comes to nothing.
    new: bool,
}

pub struct LensPanel {
    pub switch: Entity<Switch>,
    pub profile: Entity<Checkbox>,
    pub remove_ca: Entity<Checkbox>,
    pub lens: Entity<Combobox>,
    pub purple_hue: Entity<Slider>,
    pub green_hue: Entity<Slider>,
    pub transform_switch: Entity<Switch>,
    pub constrain: Entity<Checkbox>,
    /// Upright's six choices, three to a row.
    pub upright: [Entity<SegmentedControl>; 2],
    /// Guided Upright's tool is on: drags on the photo draw and move its lines.
    pub guided: bool,
    pub guide_drag: Option<GuideDrag>,
    /// Upright is working out a correction from the photo.
    pub analysing: Option<UprightMode>,
    upright_task: Option<Task<()>>,
    /// The lens box has the database's lenses in it.
    lenses_listed: bool,
}

pub fn new_panel(cx: &mut Context<Laika>) -> (LensPanel, Vec<Subscription>) {
    let switch = cx.new(|_| Switch::controlled("Lens corrections on", true).label_hidden(true));
    let transform_switch = cx.new(|_| Switch::controlled("Transform on", true).label_hidden(true));
    let profile = cx.new(|_| Checkbox::controlled("Enable profile corrections", false));
    let remove_ca = cx.new(|_| Checkbox::controlled("Remove chromatic aberration", false));
    let constrain = cx.new(|_| Checkbox::controlled("Constrain crop", false));
    let lens = cx.new(|_| {
        Combobox::controlled("Lens profile", vec![combobox::OptionItem::new(FROM_EXIF, "The lens the photo names")], Some(FROM_EXIF.into()))
    });
    let purple_hue = cx.new(|_| Slider::controlled("Purple hue", vec![PURPLE_HUE.0 as f64, PURPLE_HUE.1 as f64], 0.0, 100.0, 1.0));
    let green_hue = cx.new(|_| Slider::controlled("Green hue", vec![GREEN_HUE.0 as f64, GREEN_HUE.1 as f64], 0.0, 100.0, 1.0));
    let upright = UPRIGHT_ROWS.map(|row| {
        let items = row.iter().map(|mode| {
            let description = match mode {
                UprightMode::Off => "Turn off automatic perspective correction.",
                UprightMode::Auto => "Balance level and perspective corrections automatically.",
                UprightMode::Guided => "Correct perspective using the lines you draw on the photo.",
                UprightMode::Level => "Straighten the photo along its horizon.",
                UprightMode::Vertical => "Correct the perspective of vertical lines.",
                UprightMode::Full => "Correct the horizon and perspective in both directions.",
            };
            crate::develop_help::segment(Segment::new(mode.id(), mode.label()), mode.label(), description)
        }).collect();
        cx.new(|_| SegmentedControl::controlled("Upright", items, row.contains(&UprightMode::Off).then(|| UprightMode::Off.id().into())))
    });
    let hue = |slider: &Entity<Slider>, purple: bool, cx: &mut Context<Laika>| {
        cx.subscribe(slider, move |this, slider, e: &slider::ChangeRequested, cx| {
            let ends = (e.0.first().copied().unwrap_or(0.0) as f32, e.0.get(1).copied().unwrap_or(100.0) as f32);
            slider.update(cx, |s, cx| s.set_value(e.0.clone(), cx));
            this.set_defringe_hues(purple, ends, cx);
        })
    };
    let mut subscriptions = vec![
        cx.subscribe(&switch, |this, _, e: &switch::ChangeRequested, cx| this.set_lens_on(e.0, cx)),
        cx.subscribe(&transform_switch, |this, _, e: &switch::ChangeRequested, cx| this.set_transform_on(e.0, cx)),
        cx.subscribe(&profile, |this, _, e: &checkbox::ChangeRequested, cx| this.set_lens_profile(e.0, cx)),
        cx.subscribe(&remove_ca, |this, _, e: &checkbox::ChangeRequested, cx| this.set_remove_ca(e.0, cx)),
        cx.subscribe(&constrain, |this, _, e: &checkbox::ChangeRequested, cx| this.set_constrain_crop(e.0, cx)),
        cx.subscribe(&lens, |this, _, e: &combobox::OptionSelected, cx| {
            let id = if e.0 == FROM_EXIF { 0 } else { e.0.parse().unwrap_or(0) };
            this.choose_lens(id, cx);
        }),
        hue(&purple_hue, true, cx),
        hue(&green_hue, false, cx),
    ];
    for row in &upright {
        subscriptions.push(cx.subscribe(row, |this, _, e: &segmented_control::ValueChanged, cx| {
            // A press on the mode that's on reads as no value: for Guided that puts its tool away.
            let mode = e.0.as_deref().and_then(UprightMode::from_id).unwrap_or(this.photo().settings.transform.upright);
            this.set_upright(mode, cx);
        }));
    }
    let panel = LensPanel {
        switch,
        profile,
        remove_ca,
        lens,
        purple_hue,
        green_hue,
        transform_switch,
        constrain,
        upright,
        guided: false,
        guide_drag: None,
        analysing: None,
        upright_task: None,
        lenses_listed: false,
    };
    (panel, subscriptions)
}

/// `luma` as the lens corrections leave it: what Upright should look at, since it works on
/// the photo after them.
fn corrected_luma<'a>(luma: &'a [f32], w: usize, h: usize, warp: &Warp) -> Cow<'a, [f32]> {
    if warp.is_plain() { Cow::Borrowed(luma) } else { Cow::Owned(geometry::bend(luma, w, h, warp)) }
}

/// Where the loupe's pixels sit on the canvas, for the Guided tool: a pane position to the
/// coordinates the guides are kept in, and back.
struct GuideSpace {
    bounds: Bounds<Pixels>,
    transform: mkit::viewport::ViewTransform,
    warp: Warp,
    crop: Crop,
}

impl GuideSpace {
    fn to_guide(&self, position: Point<Pixels>) -> (f32, f32) {
        let local = point(f32::from(position.x - self.bounds.origin.x), f32::from(position.y - self.bounds.origin.y));
        let world = self.transform.screen_to_world(local);
        let (w, h) = self.warp.size();
        self.warp.canvas_to_guide(self.crop.left * w + world.x, self.crop.top * h + world.y, self.crop.angle)
    }

    fn to_screen(&self, gx: f32, gy: f32) -> Point<Pixels> {
        let (w, h) = self.warp.size();
        let (cx, cy) = self.warp.guide_to_canvas(gx, gy, self.crop.angle);
        let local = self.transform.world_to_screen(point(cx - self.crop.left * w, cy - self.crop.top * h));
        point(self.bounds.origin.x + px(local.x), self.bounds.origin.y + px(local.y))
    }
}

impl Laika {
    // ---------------------------------------------------------------- edits

    /// Change the photo's lens corrections or transform, keeping a constrained crop on what
    /// they leave of the canvas.
    pub(crate) fn edit_geometry(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Photo)) {
        let before = self.crop_warp();
        f(self.photo_mut());
        self.refit_crop(&before);
        self.save_now(cx);
        self.sync_controls(cx);
        self.request_develop(cx);
        cx.notify();
    }

    /// After a change to the geometry: with Constrain Crop on, a crop that was as large as the
    /// canvas allowed stays as large as it now allows, and any other shrinks only as far as it
    /// has to. `before` is the canvas as it was.
    pub(crate) fn refit_crop(&mut self, before: &Warp) {
        let settings = self.photo().settings;
        if !settings.transform.constrain {
            return;
        }
        let after = self.crop_warp();
        let (w, h) = after.size();
        let crop = settings.crop;
        let largest_before = Crop::largest(crop.aspect(w, h), crop.angle, before);
        let was_largest = (crop.width() - largest_before.width()).abs() < 0.003 && (crop.height() - largest_before.height()).abs() < 0.003;
        let fitted = if was_largest { Crop::largest(crop.aspect(w, h), crop.angle, &after) } else { crop.fit(&after) };
        self.photo_mut().settings.crop = fitted;
    }

    pub fn set_lens_on(&mut self, on: bool, cx: &mut Context<Self>) {
        self.edit_geometry(cx, |photo| {
            if photo.settings.lens.on != on {
                photo.settings.lens.on = on;
                photo.record("lens-switch", "Lens corrections", if on { "On" } else { "Off" });
            }
        });
    }

    pub fn set_transform_on(&mut self, on: bool, cx: &mut Context<Self>) {
        self.edit_geometry(cx, |photo| {
            if photo.settings.transform.on != on {
                photo.settings.transform.on = on;
                photo.record("transform-switch", "Transform", if on { "On" } else { "Off" });
            }
        });
    }

    pub fn set_lens_profile(&mut self, on: bool, cx: &mut Context<Self>) {
        self.edit_geometry(cx, |photo| {
            if photo.settings.lens.profile != on {
                photo.settings.lens.profile = on;
                photo.record("lens-profile", "Profile corrections", if on { "On" } else { "Off" });
            }
        });
    }

    pub fn set_remove_ca(&mut self, on: bool, cx: &mut Context<Self>) {
        self.edit_geometry(cx, |photo| {
            if photo.settings.lens.remove_ca != on {
                photo.settings.lens.remove_ca = on;
                photo.record("lens-ca", "Remove chromatic aberration", if on { "On" } else { "Off" });
            }
        });
    }

    /// Use this lens's profile (an id in the database), or with 0 the lens the photo names.
    pub fn choose_lens(&mut self, id: u32, cx: &mut Context<Self>) {
        let name = lens::database()
            .and_then(|database| database.lens_by_id(id))
            .filter(|_| id != 0)
            .map_or_else(|| "From the photo".to_string(), |lens| format!("{} {}", lens.maker, lens.model));
        self.edit_geometry(cx, |photo| {
            if photo.settings.lens.lens != id {
                photo.settings.lens.lens = id;
                photo.record(format!("lens-choice-{}", photo.history.len()), "Lens profile", name);
            }
        });
    }

    fn set_defringe_hues(&mut self, purple: bool, ends: (f32, f32), cx: &mut Context<Self>) {
        let ends = (ends.0.min(ends.1), ends.0.max(ends.1));
        let photo = self.photo_mut();
        let (key, label) = if purple {
            photo.settings.lens.purple_hue = ends;
            ("defringe-purple-hue", "Defringe purple hue")
        } else {
            photo.settings.lens.green_hue = ends;
            ("defringe-green-hue", "Defringe green hue")
        };
        photo.record(key, label, format!("{:.0}–{:.0}", ends.0, ends.1));
        self.request_develop(cx);
        cx.notify();
    }

    pub fn set_constrain_crop(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.photo().settings.transform.constrain == on {
            return;
        }
        self.photo_mut().settings.transform.constrain = on;
        if on {
            // Turned on, it takes hold at once.
            let warp = self.crop_warp();
            let photo = self.photo_mut();
            photo.settings.crop = photo.settings.crop.fit(&warp);
        }
        self.photo_mut().record("constrain-crop", "Constrain crop", if on { "On" } else { "Off" });
        self.save_now(cx);
        self.sync_controls(cx);
        self.request_develop(cx);
        cx.notify();
    }

    pub fn reset_lens(&mut self, cx: &mut Context<Self>) {
        self.edit_geometry(cx, |photo| {
            let rest = LensSettings { on: photo.settings.lens.on, ..LensSettings::default() };
            if photo.settings.lens == rest && Param::LENS.iter().all(|&p| photo.settings.get(p) == p.default_value()) {
                return;
            }
            photo.settings.lens = rest;
            for param in Param::LENS {
                photo.settings.set(param, param.default_value());
            }
            photo.record(format!("lens-reset-{}", photo.history.len()), "Lens corrections", "Reset");
        });
    }

    pub fn reset_transform(&mut self, cx: &mut Context<Self>) {
        self.lens_panel.guided = false;
        self.lens_panel.guide_drag = None;
        self.edit_geometry(cx, |photo| {
            let rest = TransformSettings { on: photo.settings.transform.on, ..TransformSettings::default() };
            if photo.settings.transform == rest && Param::TRANSFORM.iter().all(|&p| photo.settings.get(p) == p.default_value()) {
                return;
            }
            photo.settings.transform = rest;
            for param in Param::TRANSFORM {
                photo.settings.set(param, param.default_value());
            }
            photo.record(format!("transform-reset-{}", photo.history.len()), "Transform", "Reset");
        });
    }

    // ---------------------------------------------------------------- upright

    /// The photo's focal length for the perspective maths, when its EXIF gives one.
    fn upright_focal(&self) -> Option<f32> {
        let prepared = self.preview.prepared.as_ref().filter(|_| self.preview.photo == Some(self.selected))?;
        lens::focal_in_half_diagonals(prepared.source.shot.as_deref())
    }

    /// Choose what Upright goes by. Level, Vertical, Full and Auto look at the photo, in the
    /// background; Guided turns its tool on; Off takes the correction away and keeps the guides.
    pub fn set_upright(&mut self, mode: UprightMode, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        self.lens_panel.guide_drag = None;
        self.lens_panel.upright_task = None;
        self.lens_panel.analysing = None;
        match mode {
            UprightMode::Off => {
                self.lens_panel.guided = false;
                self.edit_geometry(cx, |photo| {
                    if photo.settings.transform.upright != UprightMode::Off {
                        photo.settings.transform.upright = UprightMode::Off;
                        photo.settings.transform.rectify = Rectify::NONE;
                        photo.record("upright", "Upright", "Off");
                    }
                });
            }
            UprightMode::Guided => {
                self.close_retouch(cx);
                // A second press on Guided puts the tool away and keeps what it did.
                if self.lens_panel.guided && self.photo().settings.transform.upright == UprightMode::Guided {
                    self.lens_panel.guided = false;
                    cx.notify();
                    return;
                }
                self.lens_panel.guided = true;
                self.set_module(Module::Develop, cx);
                if self.crop_tool.is_some() {
                    self.close_crop_tool(true, cx);
                }
                self.cancel_film_picker(cx);
                self.target = None;
                let guides = self.photo().settings.transform.guides().to_vec();
                self.apply_guides(&guides, false, cx);
            }
            _ => {
                self.lens_panel.guided = false;
                self.analyse_upright(mode, cx);
            }
        }
        cx.notify();
    }

    fn analyse_upright(&mut self, mode: UprightMode, cx: &mut Context<Self>) {
        let id = self.selected;
        let Some(prepared) = self.preview.prepared.clone().filter(|_| self.preview.photo == Some(id)) else {
            self.show_notice("The photo is still loading: try Upright again in a moment", cx);
            return;
        };
        let settings = self.photo().settings;
        let focal = self.upright_focal();
        let generation = self.generation;
        self.lens_panel.analysing = Some(mode);
        let work = cx.background_executor().spawn(async move {
            // Upright sees the photo as the lens corrections leave it, without the transform.
            let mut lens_only = settings;
            lens_only.transform.on = false;
            lens_only.orientation = Default::default();
            let (w, h) = (prepared.width() as usize, prepared.height() as usize);
            let luma = corrected_luma(&prepared.luma, w, h, &prepared.warp(&lens_only));
            let wanted = match mode {
                UprightMode::Level => perspective::Mode::Level,
                UprightMode::Vertical => perspective::Mode::Vertical,
                UprightMode::Full => perspective::Mode::Full,
                _ => perspective::Mode::Auto,
            };
            perspective::upright(wanted, &luma, w, h, focal)
        });
        self.lens_panel.upright_task = Some(cx.spawn(async move |this, cx| {
            let found = work.await;
            this.update(cx, |this, cx| {
                this.lens_panel.analysing = None;
                if generation != this.generation || this.selected != id {
                    cx.notify();
                    return;
                }
                match found {
                    Some(rectify) => this.edit_geometry(cx, |photo| {
                        photo.settings.transform.upright = mode;
                        photo.settings.transform.rectify = rectify;
                        photo.settings.transform.on = true;
                        photo.record(format!("upright-{}", photo.history.len()), "Upright", mode.label());
                    }),
                    None => this.show_notice(format!("Upright {} found no lines clear enough to go by", mode.label()), cx),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Make Guided the mode and work its correction out from `guides`. Fewer than two lines
    /// correct nothing yet. `changed` says the lines themselves are new (they may already be
    /// in place, moved as the pointer went): without it, nothing new is nothing to record.
    fn apply_guides(&mut self, guides: &[[f32; 4]], changed: bool, cx: &mut Context<Self>) {
        // With two lines each way the lines themselves say what the focal length was, and that
        // makes all four come out true; otherwise the photo's own is the best there is.
        let verticals = guides.iter().filter(|g| (g[0] - g[2]).abs() < (g[1] - g[3]).abs()).count();
        let focal = if verticals >= 2 && guides.len() - verticals >= 2 { None } else { self.upright_focal() };
        let rectify = perspective::guided(guides, focal).unwrap_or(Rectify::NONE);
        let guides = guides.to_vec();
        self.edit_geometry(cx, |photo| {
            let transform = &mut photo.settings.transform;
            if !changed && transform.upright == UprightMode::Guided && transform.rectify == rectify {
                return;
            }
            transform.upright = UprightMode::Guided;
            transform.rectify = rectify;
            transform.set_guides(&guides);
            transform.on = true;
            let lines = match guides.len() {
                0 => "No lines".to_string(),
                1 => "1 line".to_string(),
                n => format!("{n} lines"),
            };
            photo.record(format!("upright-guided-{}", photo.history.len()), "Guided Upright", lines);
        });
    }

    pub fn clear_guides(&mut self, cx: &mut Context<Self>) {
        self.lens_panel.guide_drag = None;
        if !self.photo().settings.transform.guides().is_empty() {
            self.apply_guides(&[], true, cx);
        }
    }

    // ---------------------------------------------------------------- the guided tool

    fn guide_space(&self, cx: &gpui_pre::App) -> Option<GuideSpace> {
        let bounds = self.loupe.bounds.get()?;
        let prepared = self.preview.prepared.as_ref().filter(|_| self.preview.photo == Some(self.selected))?;
        let transform = self.loupe.live_transform(bounds.size).unwrap_or_else(|| self.viewport.read(cx).transform());
        let settings = self.photo().settings;
        Some(GuideSpace { bounds, transform, warp: prepared.warp(&settings), crop: settings.crop })
    }

    fn guide_press(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(space) = self.guide_space(cx) else { return };
        let mut guides = self.photo().settings.transform.guides().to_vec();
        // An end within reach is taken hold of (or, with a double-click, its line removed).
        let near = guides.iter().enumerate().flat_map(|(i, g)| [(i, 0, g[0], g[1]), (i, 1, g[2], g[3])]).find(|&(_, _, x, y)| {
            let at = space.to_screen(x, y);
            f32::from(at.x - e.position.x).hypot(f32::from(at.y - e.position.y)) <= GUIDE_REACH
        });
        if let Some((index, end, ..)) = near {
            if e.click_count >= 2 {
                guides.remove(index);
                self.lens_panel.guide_drag = None;
                self.apply_guides(&guides, true, cx);
            } else {
                self.lens_panel.guide_drag = Some(GuideDrag { index, end, new: false });
            }
        } else if guides.len() < MAX_GUIDES {
            let (x, y) = space.to_guide(e.position);
            guides.push([x, y, x, y]);
            self.photo_mut().settings.transform.set_guides(&guides);
            self.lens_panel.guide_drag = Some(GuideDrag { index: guides.len() - 1, end: 1, new: true });
        } else {
            self.show_notice("Guided Upright takes four lines: move one, or double-click an end to remove it", cx);
        }
        cx.notify();
    }

    fn guide_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.lens_panel.guide_drag else { return };
        let Some(space) = self.guide_space(cx) else { return };
        let (x, y) = space.to_guide(e.position);
        let mut guides = self.photo().settings.transform.guides().to_vec();
        if let Some(guide) = guides.get_mut(drag.index) {
            (guide[drag.end * 2], guide[drag.end * 2 + 1]) = (x, y);
            // The lines follow the pointer; the photo moves when the line is let go.
            self.photo_mut().settings.transform.set_guides(&guides);
            cx.notify();
        }
    }

    fn guide_release(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.lens_panel.guide_drag.take() else { return };
        let mut guides = self.photo().settings.transform.guides().to_vec();
        if let (Some(space), Some(guide)) = (self.guide_space(cx), guides.get(drag.index).copied()) {
            let (a, b) = (space.to_screen(guide[0], guide[1]), space.to_screen(guide[2], guide[3]));
            if drag.new && f32::from(a.x - b.x).hypot(f32::from(a.y - b.y)) < GUIDE_MIN {
                guides.remove(drag.index);
            }
        }
        self.apply_guides(&guides, true, cx);
    }

    /// Guided Upright's lines as they lie on the window now: each one's two ends.
    pub(crate) fn guides_on_screen(&self, cx: &gpui_pre::App) -> Vec<(Point<Pixels>, Point<Pixels>)> {
        let Some(space) = self.guide_space(cx) else { return Vec::new() };
        self.photo().settings.transform.guides().iter().map(|g| (space.to_screen(g[0], g[1]), space.to_screen(g[2], g[3]))).collect()
    }

    /// The Guided tool over the loupe: its lines, and the pointer handling that draws them.
    pub fn render_guided_overlay(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.lens_panel.guided || self.crop_tool.is_some() || self.loupe.show_before.get() || self.module != Module::Develop {
            return None;
        }
        let lines = self.guides_on_screen(cx);
        let (line, shade) = (gpui_pre::Hsla::from(theme(cx).colors.focus), gpui_pre::hsla(0.0, 0.0, 0.0, 0.55));
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .cursor(CursorStyle::Crosshair)
                .debug_selector(|| "guided-tool".into())
                .child(
                    canvas(
                        |_, _, _| (),
                        move |_, (), window, _| {
                            for &(a, b) in &lines {
                                for (width, color) in [(3.5, shade), (1.5, line)] {
                                    let mut path = PathBuilder::stroke(px(width));
                                    path.move_to(a);
                                    path.line_to(b);
                                    if let Ok(path) = path.build() {
                                        window.paint_path(path, color);
                                    }
                                }
                                for end in [a, b] {
                                    let handle = |half: f32| Bounds::new(point(end.x - px(half), end.y - px(half)), size(px(half * 2.0), px(half * 2.0)));
                                    window.paint_quad(fill(handle(4.5), shade));
                                    window.paint_quad(fill(handle(3.0), line));
                                }
                            }
                        },
                    )
                    .size_full(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, e: &MouseDownEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        this.guide_press(e, cx);
                    }),
                )
                .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                    if e.pressed_button == Some(MouseButton::Left) {
                        this.guide_move(e, cx);
                    } else {
                        // A release outside the photo never arrived.
                        this.guide_release(cx);
                    }
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.guide_release(cx)))
                .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.guide_release(cx))),
        )
    }

    // ---------------------------------------------------------------- keeping the controls current

    /// Bring the panels' switches, boxes and hue ranges in line with the photo. Called every
    /// frame; nothing is pushed unless it has changed.
    pub fn sync_lens(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        // The lens box lists the database once it has been read (in the background, at launch).
        if !self.lens_panel.lenses_listed
            && self.lens_database_ready
            && let Some(database) = lens::database()
        {
            let mut lenses: Vec<(String, u32)> = database.lenses().iter().map(|lens| (format!("{} {}", lens.maker, lens.model), lens.id())).collect();
            lenses.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
            let mut options = vec![combobox::OptionItem::new(FROM_EXIF, "The lens the photo names")];
            options.extend(lenses.into_iter().map(|(name, id)| combobox::OptionItem::new(id.to_string(), name)));
            self.lens_panel.lens.update(cx, |lens, cx| lens.set_options(options, cx));
            self.lens_panel.lenses_listed = true;
        }
        let settings = self.photo().settings;
        let (lens, transform) = (settings.lens, settings.transform);
        let switch = |switch: &Entity<Switch>, on: bool, cx: &mut Context<Self>| {
            if switch.read(cx).is_checked() != on {
                switch.update(cx, |switch, cx| {
                    switch.set_checked(on);
                    cx.notify();
                });
            }
        };
        let check = |check: &Entity<Checkbox>, on: bool, cx: &mut Context<Self>| {
            if check.read(cx).is_checked() != on {
                check.update(cx, |check, cx| check.set_checked(on, cx));
            }
        };
        let range = |slider: &Entity<Slider>, ends: (f32, f32), cx: &mut Context<Self>| {
            let wanted = vec![ends.0 as f64, ends.1 as f64];
            if slider.read(cx).values() != wanted {
                slider.update(cx, |slider, cx| slider.set_value(wanted, cx));
            }
        };
        switch(&self.lens_panel.switch.clone(), lens.on, cx);
        switch(&self.lens_panel.transform_switch.clone(), transform.on, cx);
        check(&self.lens_panel.profile.clone(), lens.profile, cx);
        check(&self.lens_panel.remove_ca.clone(), lens.remove_ca, cx);
        check(&self.lens_panel.constrain.clone(), transform.constrain, cx);
        range(&self.lens_panel.purple_hue.clone(), lens.purple_hue, cx);
        range(&self.lens_panel.green_hue.clone(), lens.green_hue, cx);
        let wanted = if lens.lens == 0 { FROM_EXIF.to_string() } else { lens.lens.to_string() };
        if !self.lens_panel.lens.read(cx).is_open() && self.lens_panel.lens.read(cx).value() != Some(wanted.as_str()) {
            self.lens_panel.lens.update(cx, |lens, cx| lens.set_value(Some(wanted), cx));
        }
        // Upright's two rows show the mode that's on, or the one being worked out.
        let shown = self.lens_panel.analysing.unwrap_or(transform.upright);
        for (row, modes) in self.lens_panel.upright.clone().iter().zip(UPRIGHT_ROWS) {
            let wanted = modes.contains(&shown).then(|| shown.id().to_string());
            if row.read(cx).value() != wanted.as_deref() {
                row.update(cx, |row, cx| row.set_value(wanted, cx));
            }
        }
        // The Guided tool belongs to Guided Upright on the photo in front.
        if self.lens_panel.guided && (transform.upright != UprightMode::Guided || self.module != Module::Develop) {
            self.lens_panel.guided = false;
            self.lens_panel.guide_drag = None;
        }
    }

    // ---------------------------------------------------------------- the panels

    /// A two-ended hue slider's row: its name, the slider and the two ends.
    fn hue_row(&self, label: &'static str, slider: Entity<Slider>, ends: (f32, f32), rest: (f32, f32), cx: &Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        div()
            .h(px(t.controls.small))
            .flex()
            .items_center()
            .gap(px(t.spacing.small))
            .child(div().w(ui::scaled(layout::LABEL, cx)).flex_none().whitespace_nowrap().text_color(p.text_muted).child(label))
            .child(div().flex_1().min_w(px(0.0)).child(slider.help(&format!("{label}-help"), label,
                "Choose which fringe hues this correction removes.", "Drag either end · Use the arrow keys for fine changes")))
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
                    .text_color(if ends == rest { p.text_muted } else { p.text })
                    .child(format!("{:.0}–{:.0}", ends.0, ends.1)),
            )
    }

    /// What the panel says about the photo's lens profile.
    fn lens_profile_note(&self) -> String {
        let settings = self.photo().settings;
        let Some(prepared) = self.preview.prepared.as_ref().filter(|_| self.preview.photo == Some(self.selected)) else {
            return "Loading the photo…".into();
        };
        if prepared.lens_corrected() {
            return "This camera writes its own lens corrections into the RAW file, and they are already applied.".into();
        }
        match prepared.profile(settings.lens.lens) {
            Some(profile) => {
                let c = profile.correction;
                let has: Vec<&str> = [(c.distortion.is_some(), "distortion"), (c.vignetting.is_some(), "vignetting"), (c.tca.is_some(), "chromatic aberration")]
                    .into_iter()
                    .filter_map(|(has, what)| has.then_some(what))
                    .collect();
                let what = if has.is_empty() { "no measurements for this shot".to_string() } else { has.join(", ") };
                format!("{}: {what}", profile.name())
            }
            None => match prepared.source.shot.as_deref() {
                Some(shot) if !shot.lens.is_empty() => format!("No profile for {}. Choose a lens above.", shot.lens),
                Some(shot) if !shot.camera.is_empty() => format!("No profile for the {}'s lens. Choose one above.", shot.camera),
                _ => "The photo doesn't name its lens. Choose one above.".into(),
            },
        }
    }

    pub fn render_lens(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let open = self.open_panels.contains(&LENS_PANEL);
        let trigger = panel_trigger(LENS_PANEL, "Lens corrections", open, cx)
            .trailing(div().debug_selector(|| "lens-switch".into()).child(self.lens_panel.switch.clone().help("tip-lens-corrections", "Lens corrections", "Enable the saved corrections for this lens.", ACTIVATE)))
            .on_toggle(toggler(cx, |app, cx| app.toggle_adjustment(Section::Lens, cx)));
        let trigger = adjustment_header(Section::Lens, trigger, cx);
        if !open {
            return div().border_b_1().border_color(p.border).child(trigger);
        }
        let heading = |label: &'static str, cx: &Context<Self>| {
            group_label(label, cx).mt(px(t.spacing.small)).h(ui::scaled(layout::SECTION_TITLE, cx)).flex().items_center()
        };
        let caption = |text: String| div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(text);
        let settings = self.photo().settings;
        let profiles_available = self.lens_database_ready && lens::database().is_some();
        let note = if profiles_available {
            self.lens_profile_note()
        } else if self.lens_database_ready {
            lens::PROFILES_UNAVAILABLE.into()
        } else {
            "Loading lens profiles…".into()
        };
        let profile_sliders = profiles_available.then(|| {
            [Param::LensProfileDistortion, Param::LensProfileVignetting].map(|param| self.slider_row(param, cx))
        });
        let manual = [Param::LensDistortion, Param::LensVignetting, Param::LensVignettingMidpoint].map(|param| self.slider_row(param, cx));
        let purple = self.slider_row(Param::DefringePurple, cx);
        let green = self.slider_row(Param::DefringeGreen, cx);
        let purple_hue = self.hue_row("Purple hue", self.lens_panel.purple_hue.clone(), settings.lens.purple_hue, PURPLE_HUE, cx);
        let green_hue = self.hue_row("Green hue", self.lens_panel.green_hue.clone(), settings.lens.green_hue, GREEN_HUE, cx);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.xsmall))
            .pb(px(t.spacing.small))
            .child(heading("Profile", cx))
            .when(profiles_available, |body| {
                body.child(div().debug_selector(|| "lens-profile".into()).child(self.lens_panel.profile.clone().help("tip-profile-corrections", "Profile corrections", "Apply the chosen lens profile to distortion and dark corners.", ACTIVATE)))
                    .child(div().debug_selector(|| "lens-choice".into()).child(self.lens_panel.lens.clone().help("tip-lens-profile", "Lens profile", "Choose the lens used for the profile corrections.", CHOOSE)))
            })
            .child(div().debug_selector(|| "lens-note".into()).child(caption(note)))
            .children(profile_sliders.into_iter().flatten())
            .child(div().mt(px(t.spacing.xsmall)).debug_selector(|| "lens-ca".into()).child(self.lens_panel.remove_ca.clone().help("tip-remove-chromatic-aberration", "Remove Chromatic Aberration", "Reduce colored edges caused by the lens.", ACTIVATE)))
            .child(heading("Manual", cx))
            .children(manual)
            .child(heading("Defringe", cx))
            .child(purple)
            .child(purple_hue)
            .child(green)
            .child(green_hue)
            .child(
                div().flex().justify_end().child(
                    Button::new("Reset")
                        .id(ui::id("lens-reset"))
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, _, cx| this.reset_lens(cx)))
                        .help("lens-reset-help", "Reset lens corrections", "Restore the default profile and manual corrections.", ACTIVATE),
                ),
            );
        div()
            .border_b_1()
            .border_color(p.border)
            .child(trigger)
            .child(DisclosurePanel::new("lens-panel", "Lens corrections").px(px(t.spacing.medium)).child(body))
    }

    pub fn render_transform(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let open = self.open_panels.contains(&TRANSFORM_PANEL);
        let trigger = panel_trigger(TRANSFORM_PANEL, "Transform", open, cx)
            .trailing(div().debug_selector(|| "transform-switch".into()).child(self.lens_panel.transform_switch.clone().help("tip-transform", "Transform", "Enable the photo’s perspective corrections.", ACTIVATE)))
            .on_toggle(toggler(cx, |app, cx| app.toggle_adjustment(Section::Transform, cx)));
        let trigger = adjustment_header(Section::Transform, trigger, cx);
        if !open {
            return div().border_b_1().border_color(p.border).child(trigger);
        }
        let heading = |label: &'static str, cx: &Context<Self>| {
            group_label(label, cx).mt(px(t.spacing.small)).h(ui::scaled(layout::SECTION_TITLE, cx)).flex().items_center()
        };
        let caption = |text: &'static str| div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(text);
        let transform = self.photo().settings.transform;
        let (guided, analysing) = (self.lens_panel.guided, self.lens_panel.analysing);
        let rows = [0, 1].map(|row| {
            div().debug_selector(move || format!("upright-row-{row}")).child(self.lens_panel.upright[row].clone().help(&format!("tip-upright-mode-{row}"), "Upright mode", "Choose how Laika should correct the horizon and perspective.", CHOOSE))
        });
        let status = if analysing.is_some() {
            "Looking for lines in the photo…"
        } else if guided {
            "Draw two to four lines along things that should be vertical or horizontal. Drag an end to move it; double-click one to remove its line."
        } else if transform.upright == UprightMode::Guided {
            "Press Guided to draw or move its lines."
        } else {
            ""
        };
        let sliders = Param::TRANSFORM.map(|param| self.slider_row(param, cx));
        let has_guides = !transform.guides().is_empty();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.xsmall))
            .pb(px(t.spacing.small))
            .child(heading("Upright", cx))
            .children(rows)
            .when(!status.is_empty(), |body| body.child(div().debug_selector(|| "upright-status".into()).child(caption(status))))
            .when(guided && has_guides, |body| {
                body.child(
                    div().flex().justify_end().child(
                        Button::new("Clear lines")
                            .id(ui::id("upright-clear"))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| this.clear_guides(cx)))
                            .help("upright-clear-help", "Clear guides", "Remove the lines drawn for Guided Upright.", ACTIVATE),
                    ),
                )
            })
            .child(heading("Transform", cx))
            .children(sliders)
            .child(div().mt(px(t.spacing.xsmall)).debug_selector(|| "transform-constrain".into()).child(self.lens_panel.constrain.clone().help("tip-constrain-crop", "Constrain Crop", "Keep the crop inside the corrected image.", ACTIVATE)))
            .child(
                div().flex().justify_end().child(
                    Button::new("Reset")
                        .id(ui::id("transform-reset"))
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, _, cx| this.reset_transform(cx)))
                        .help("transform-reset-help", "Reset Transform", "Restore the default perspective corrections.", ACTIVATE),
                ),
            );
        div()
            .border_b_1()
            .border_color(p.border)
            .child(trigger)
            .child(DisclosurePanel::new("transform-panel", "Transform").px(px(t.spacing.medium)).child(body))
    }
}
