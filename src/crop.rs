//! The crop tool (R) in Develop.
//!
//! While it's open the loupe shows the whole straightened photo with the crop drawn over it:
//! drag the edges or corners to resize, inside to move, and ⌘-drag along something that should
//! be level to straighten. O cycles the guides, X turns the aspect ratio on its side, Enter (or R)
//! keeps the crop and Esc puts back what it was. The panel has the aspect presets, a custom
//! ratio, the lock, the angle and Auto straighten.

use crate::develop_help::{ControlHelp, ACTIVATE, CHOOSE, SLIDER};
use gpui_pre::{
    AppContext, Bounds, Context, Div, Entity, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Subscription, Window, canvas, div, fill, point, prelude::*, px, size,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::precision_slider::{self, PrecisionSlider};
use mkit::select::{self, OptionItem, Select};
use mkit::text_field::{InputChanged, TextField};

use crate::shortcuts::{Command, key_label};
use crate::app::{Laika, Zoom};
use crate::imaging::Crop;
use crate::imaging::geometry::{self, MAX_ANGLE, Warp, auto_straighten};
use crate::imaging::orientation::Orientation;
use crate::ui::{self, palette, section_title, theme};

/// Aspect presets, as width over height for a landscape crop.
const ASPECTS: [(&str, &str, f32); 8] = [
    ("free", "Free", 0.0),
    ("original", "Original", -1.0),
    ("1x1", "1 × 1", 1.0),
    ("4x5", "4 × 5", 5.0 / 4.0),
    ("5x7", "5 × 7", 7.0 / 5.0),
    ("2x3", "2 × 3", 1.5),
    ("16x9", "16 × 9", 16.0 / 9.0),
    ("custom", "Custom", 0.0),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guides {
    Thirds,
    Grid,
    Diagonal,
    Golden,
    None,
}

impl Guides {
    pub(crate) const OPTIONS: &'static [(&'static str, &'static str)] = &[
        ("thirds", "Rule of thirds"), ("grid", "Grid"), ("diagonal", "Diagonals"),
        ("golden", "Golden ratio"), ("none", "No guides"),
    ];
    pub(crate) const IDS: &'static [&'static str] = &["thirds", "grid", "diagonal", "golden", "none"];

    pub(crate) fn id(self) -> &'static str {
        Self::OPTIONS[self as usize].0
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        [Self::Thirds, Self::Grid, Self::Diagonal, Self::Golden, Self::None].into_iter().find(|guide| guide.id() == id)
    }

    fn next(self) -> Self {
        match self {
            Guides::Thirds => Guides::Grid,
            Guides::Grid => Guides::Diagonal,
            Guides::Diagonal => Guides::Golden,
            Guides::Golden => Guides::None,
            Guides::None => Guides::Thirds,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Guides::Thirds => "Rule of thirds",
            Guides::Grid => "Grid",
            Guides::Diagonal => "Diagonals",
            Guides::Golden => "Golden ratio",
            Guides::None => "No guides",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handle {
    Move,
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    /// ⌘-drag: a line along something that should be level.
    Straighten,
}

struct Drag {
    handle: Handle,
    start: Point<Pixels>,
    current: Point<Pixels>,
    from: Crop,
}

pub struct CropTool {
    /// The crop when the tool opened, for Esc.
    before: Crop,
    pub guides: Guides,
    /// Width over height the crop keeps while locked.
    locked: Option<f32>,
    aspect_id: String,
    drag: Option<Drag>,
    auto: Option<gpui_pre::Task<()>>,
    angle: Entity<PrecisionSlider>,
    aspect: Entity<Select>,
    custom: (Entity<TextField>, Entity<TextField>),
    _subscriptions: Vec<Subscription>,
}

impl Laika {
    /// The displayed photo's proportions, in units of the source's height.
    fn crop_space(&self) -> (f32, f32) {
        let photo = self.photo();
        photo.settings.orientation.size(photo.photo_aspect(), 1.0)
    }

    pub(crate) fn orient_selection(&mut self, orientation: Orientation, label: &'static str, cx: &mut Context<Self>) {
        if !crate::imaging::orientation::SUPPORTED || !self.has_photos() {
            cx.propagate();
            return;
        }
        let ids = self.selected_photos();
        if ids.is_empty() { return; }
        // Commit the crop gesture before starting the separate photo-level operation.
        self.close_crop_tool(true, cx);
        self.gallery = None;
        let count = self.edit_photos(&ids, label, cx, |photo| {
            photo.settings.orientation = photo.settings.orientation.followed_by(orientation);
            photo.settings.crop = orientation.crop(photo.settings.crop);
            photo.record(format!("orientation-{}", photo.history.len()), label, "");
        });
        self.notice_batch(count, |count| format!("{label} applied to {count} photos"), cx);
    }

    /// The canvas the crop sits on, in the crop's own space: bent by the lens corrections and
    /// the transform when the photo has any, so a crop can be kept on what they leave.
    pub(crate) fn crop_warp(&self) -> Warp {
        let (w, h) = (self.photo().photo_aspect(), 1.0);
        let settings = self.photo().settings;
        match self.preview.prepared.as_ref().filter(|_| self.preview.photo == Some(self.selected)) {
            Some(prepared) => prepared.warp_at(&settings, w, h),
            None => Warp::new(&settings, None, None, w, h),
        }
    }

    pub fn toggle_crop_tool(&mut self, cx: &mut Context<Self>) {
        self.close_annotate(cx);
        if self.crop_tool.is_some() {
            self.close_crop_tool(true, cx);
        } else {
            self.open_crop_tool(cx);
        }
    }

    fn open_crop_tool(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() || self.photo().exif.video.is_some() {
            return;
        }
        self.cancel_film_picker(cx);
        self.set_module(crate::app::Module::Develop, cx);
        self.close_retouch(cx);
        let crop = self.photo().settings.crop;
        let angle = cx.new(|_| {
            PrecisionSlider::controlled("Angle", crop.angle as f64, -(MAX_ANGLE as f64), MAX_ANGLE as f64, 0.1)
                .reset_value(0.0)
                .bipolar(true)
        });
        let aspect = cx.new(|_| {
            Select::controlled(
                "Aspect",
                ASPECTS.iter().map(|(id, label, _)| OptionItem::new(*id, *label)).collect(),
                Some("free".into()),
            )
        });
        let (w, h) = self.ratio_text(&crop);
        let custom = (
            cx.new(|cx| {
                let mut f = TextField::new(cx);
                f.set_value(w, cx);
                f
            }),
            cx.new(|cx| {
                let mut f = TextField::new(cx);
                f.set_value(h, cx);
                f
            }),
        );
        let subscriptions = vec![
            cx.subscribe(&angle, |this, slider, e: &precision_slider::ChangeRequested, cx| {
                slider.update(cx, |s, cx| s.set_value(e.0, cx));
                this.set_crop_angle(e.0 as f32, cx);
            }),
            cx.subscribe(&aspect, |this, select, e: &select::ValueChanged, cx| {
                let id = e.0.clone().unwrap_or_else(|| "free".into());
                select.update(cx, |s, cx| s.set_value(Some(id.clone()), cx));
                this.choose_aspect(&id, cx);
            }),
            cx.subscribe(&custom.0, |this, _, _: &InputChanged, cx| this.apply_custom_ratio(cx)),
            cx.subscribe(&custom.1, |this, _, _: &InputChanged, cx| this.apply_custom_ratio(cx)),
        ];
        self.crop_tool = Some(CropTool {
            before: crop,
            guides: self.prefs.value(&crate::settings::CROP_GUIDE),
            locked: None,
            aspect_id: "free".into(),
            drag: None,
            auto: None,
            angle,
            aspect,
            custom,
            _subscriptions: subscriptions,
        });
        // Cropping works on the whole photo, fitted.
        self.set_zoom(Zoom::Fit, cx);
        self.request_develop(cx);
        cx.notify();
    }

    /// Close the tool, keeping the crop or putting back the one it opened with.
    pub fn close_crop_tool(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some(tool) = self.crop_tool.take() else { return };
        if !keep && self.photo().settings.crop != tool.before {
            let before = tool.before;
            self.edit(cx, |photo| {
                photo.settings.crop = before;
                photo.record("crop", "Crop", "");
            });
        }
        self.set_zoom(Zoom::Fit, cx);
        self.request_develop(cx);
        cx.notify();
    }

    fn ratio_text(&self, crop: &Crop) -> (String, String) {
        let (w, h) = self.crop_space();
        let r = crop.aspect(w, h);
        if r >= 1.0 { (format!("{:.2}", r).trim_end_matches('0').trim_end_matches('.').to_string(), "1".into()) } else { ("1".into(), format!("{:.2}", 1.0 / r)) }
    }

    /// Change the crop, recording it in history as one step per gesture.
    fn set_crop(&mut self, crop: Crop, record: bool, cx: &mut Context<Self>) {
        let photo = self.photo_mut();
        photo.settings.crop = crop;
        if record {
            photo.record("crop", "Crop", "");
            self.save_now(cx);
        }
        self.viewport.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// The angle slider, Auto and ⌘-drag: turn the photo. A crop that filled the frame keeps
    /// filling it; any other shrinks only as far as the empty corners demand.
    pub fn set_crop_angle(&mut self, angle: f32, cx: &mut Context<Self>) {
        let angle = angle.clamp(-MAX_ANGLE, MAX_ANGLE);
        let (w, h) = self.crop_space();
        let warp = self.crop_warp();
        let crop = self.photo().settings.crop;
        let largest_before = Crop::largest(crop.aspect(w, h), crop.angle, &warp);
        let was_largest = (crop.width() - largest_before.width()).abs() < 0.003 && (crop.height() - largest_before.height()).abs() < 0.003;
        let turned = if was_largest {
            Crop::largest(crop.aspect(w, h), angle, &warp)
        } else {
            Crop { angle, ..crop }.fit(&warp)
        };
        let photo = self.photo_mut();
        photo.settings.crop = turned;
        photo.record("straighten", "Straighten", format!("{angle:.1}°"));
        if let Some(tool) = &self.crop_tool {
            tool.angle.update(cx, |s, cx| s.set_value(angle as f64, cx));
        }
        self.save_now(cx);
        // The straightened photo has to be developed again.
        self.request_develop(cx);
        cx.notify();
    }

    pub fn auto_straighten(&mut self, cx: &mut Context<Self>) {
        let Some(tool) = &self.crop_tool else { return };
        if tool.auto.is_some() { return; }
        let id = self.selected;
        let generation = self.generation;
        let Some(prepared) = self.preview.prepared.clone().filter(|_| self.preview.photo == Some(id)) else {
            self.show_notice("Wait for the photo to load before straightening", cx);
            return;
        };
        let settings = self.photo().settings;
        let job = cx.background_executor().spawn(async move {
            let (w, h) = (prepared.width() as usize, prepared.height() as usize);
            let warp = prepared.warp(&settings);
            if warp.is_plain() {
                auto_straighten(&prepared.luma, w, h)
            } else {
                let luma = geometry::bend(&prepared.luma, w, h, &warp);
                let (w, h) = settings.orientation.size(w, h);
                auto_straighten(&luma, w, h)
            }
        });
        let task = cx.spawn(async move |this, cx| {
            let found = job.await;
            this.update(cx, |app, cx| {
                if let Some(tool) = &mut app.crop_tool {
                    tool.auto = None;
                }
                cx.notify();
                if app.generation != generation || app.selected != id || app.crop_tool.is_none()
                    || app.photo().settings != settings
                {
                    return;
                }
                match found {
                    Some(angle) => {
                        app.set_crop_angle(angle, cx);
                        app.show_notice(format!("Straightened by {angle:.1}°"), cx);
                    }
                    None => app.show_notice("No clear horizon or upright lines to straighten by", cx),
                }
            }).ok();
        });
        if let Some(tool) = &mut self.crop_tool {
            tool.auto = Some(task);
        }
        cx.notify();
    }

    fn choose_aspect(&mut self, id: &str, cx: &mut Context<Self>) {
        let (w, h) = self.crop_space();
        let warp = self.crop_warp();
        let crop = self.photo().settings.crop;
        let portrait = crop.aspect(w, h) < 1.0;
        let ratio = match ASPECTS.iter().find(|a| a.0 == id).map(|a| a.2) {
            Some(r) if r > 0.0 => Some(if portrait { 1.0 / r } else { r }),
            // The original's own shape, turned to match the crop.
            Some(r) if r < 0.0 => Some(if portrait == (w < h) { w / h } else { h / w }),
            _ => None,
        };
        let custom = id == "custom";
        if let Some(tool) = &mut self.crop_tool {
            tool.aspect_id = id.into();
            tool.locked = if custom { Some(crop.aspect(w, h)) } else { ratio };
        }
        if let Some(r) = ratio {
            self.set_crop(crop.with_aspect(r, &warp), true, cx);
        } else if custom {
            self.apply_custom_ratio(cx);
        }
        cx.notify();
    }

    fn apply_custom_ratio(&mut self, cx: &mut Context<Self>) {
        let Some(tool) = &self.crop_tool else { return };
        if tool.aspect_id != "custom" {
            return;
        }
        let read = |field: &Entity<TextField>, cx: &Context<Self>| field.read(cx).text().trim().parse::<f32>().ok().filter(|v| *v > 0.0);
        let (Some(a), Some(b)) = (read(&tool.custom.0, cx), read(&tool.custom.1, cx)) else { return };
        let ratio = a / b;
        if let Some(tool) = &mut self.crop_tool {
            tool.locked = Some(ratio);
        }
        let warp = self.crop_warp();
        let crop = self.photo().settings.crop;
        self.set_crop(crop.with_aspect(ratio, &warp), true, cx);
    }

    /// The lock: keep the crop's current shape while resizing, or let it go free.
    pub fn toggle_crop_lock(&mut self, cx: &mut Context<Self>) {
        let (w, h) = self.crop_space();
        let aspect = self.photo().settings.crop.aspect(w, h);
        if let Some(tool) = &mut self.crop_tool {
            tool.locked = if tool.locked.is_some() { None } else { Some(aspect) };
            let id = if tool.locked.is_some() { "custom" } else { "free" };
            tool.aspect_id = id.into();
            tool.aspect.update(cx, |s, cx| s.set_value(Some(id.into()), cx));
        }
        cx.notify();
    }

    /// X: the crop on its side.
    pub fn swap_crop(&mut self, cx: &mut Context<Self>) {
        let swapped = self.photo().settings.crop.swapped(&self.crop_warp());
        if let Some(tool) = &mut self.crop_tool
            && let Some(r) = tool.locked.as_mut()
        {
            *r = 1.0 / *r;
        }
        self.set_crop(swapped, true, cx);
    }

    pub fn cycle_crop_guides(&mut self, cx: &mut Context<Self>) {
        if let Some(tool) = &mut self.crop_tool {
            tool.guides = tool.guides.next();
            let label = tool.guides.label();
            self.show_notice(label, cx);
        }
    }

    pub fn reset_crop(&mut self, cx: &mut Context<Self>) {
        if let Some(tool) = &mut self.crop_tool {
            tool.locked = None;
            tool.aspect_id = "free".into();
            tool.aspect.update(cx, |s, cx| s.set_value(Some("free".into()), cx));
            tool.angle.update(cx, |s, cx| s.set_value(0.0, cx));
        }
        self.set_crop(Crop::default(), true, cx);
        self.request_develop(cx);
    }

    // ---------------------------------------------------------------- the overlay

    /// The crop rectangle on screen (window coordinates) and the size of the whole canvas there.
    pub(crate) fn crop_on_screen(&self) -> Option<(Bounds<Pixels>, (f32, f32), Bounds<Pixels>)> {
        let bounds = self.loupe.bounds.get()?;
        let t = self.loupe.live_transform(bounds.size)?;
        let (cw, ch) = self.loupe.content.get();
        let crop = self.photo().settings.crop;
        let origin = t.world_to_screen(point(0.0, 0.0));
        let canvas = Bounds::new(
            point(bounds.origin.x + px(origin.x), bounds.origin.y + px(origin.y)),
            size(px(cw * t.scale), px(ch * t.scale)),
        );
        let (sw, sh) = (cw * t.scale, ch * t.scale);
        let rect = Bounds::new(
            point(canvas.origin.x + px(crop.left * sw), canvas.origin.y + px(crop.top * sh)),
            size(px(crop.width() * sw), px(crop.height() * sh)),
        );
        Some((rect, (sw, sh), canvas))
    }

    fn crop_handle_at(&self, p: Point<Pixels>, modifiers: Modifiers) -> Option<Handle> {
        if modifiers.secondary() {
            return Some(Handle::Straighten);
        }
        let (rect, ..) = self.crop_on_screen()?;
        let (x, y) = (f32::from(p.x), f32::from(p.y));
        let (l, t) = (f32::from(rect.left()), f32::from(rect.top()));
        let (r, b) = (f32::from(rect.right()), f32::from(rect.bottom()));
        let reach = 10.0;
        let near = |a: f32, b: f32| (a - b).abs() <= reach;
        let within_x = x >= l - reach && x <= r + reach;
        let within_y = y >= t - reach && y <= b + reach;
        Some(match (near(x, l), near(x, r), near(y, t), near(y, b)) {
            (true, _, true, _) => Handle::TopLeft,
            (_, true, true, _) => Handle::TopRight,
            (true, _, _, true) => Handle::BottomLeft,
            (_, true, _, true) => Handle::BottomRight,
            (true, ..) if within_y => Handle::Left,
            (_, true, ..) if within_y => Handle::Right,
            (_, _, true, _) if within_x => Handle::Top,
            (_, _, _, true) if within_x => Handle::Bottom,
            _ if x > l && x < r && y > t && y < b => Handle::Move,
            _ => return None,
        })
    }

    fn crop_press(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(handle) = self.crop_handle_at(e.position, e.modifiers) else { return };
        let from = self.photo().settings.crop;
        if let Some(tool) = &mut self.crop_tool {
            tool.drag = Some(Drag { handle, start: e.position, current: e.position, from });
        }
        cx.notify();
    }

    fn crop_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((_, (sw, sh), canvas)) = self.crop_on_screen() else { return };
        let (w, h) = self.crop_space();
        let warp = self.crop_warp();
        let Some(tool) = &mut self.crop_tool else { return };
        let Some(drag) = &mut tool.drag else { return };
        drag.current = e.position;
        if drag.handle == Handle::Straighten {
            cx.notify();
            return;
        }
        let (handle, from, locked) = (drag.handle, drag.from, tool.locked);
        let dx = f32::from(e.position.x - drag.start.x) / sw;
        let dy = f32::from(e.position.y - drag.start.y) / sh;
        let nx = (f32::from(e.position.x - canvas.origin.x) / sw).clamp(0.0, 1.0);
        let ny = (f32::from(e.position.y - canvas.origin.y) / sh).clamp(0.0, 1.0);
        let candidate = drag_crop(from, handle, (dx, dy), (nx, ny), locked, (w, h));
        // Stay on the photo: go as far toward what was asked as the empty corners allow.
        let current = self.photo().settings.crop;
        let crop = if candidate.is_inside(&warp) { candidate } else { toward(current, candidate, &warp) };
        self.set_crop(crop, false, cx);
    }

    fn crop_release(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(tool) = &mut self.crop_tool else { return };
        let Some(drag) = tool.drag.take() else { return };
        if drag.handle == Handle::Straighten {
            // The line drawn should be level (or plumb, if nearer): turn by its tilt.
            let (dx, dy) = (f32::from(e.position.x - drag.start.x), f32::from(e.position.y - drag.start.y));
            if dx.hypot(dy) < 8.0 {
                cx.notify();
                return;
            }
            let tilt = dy.atan2(dx).to_degrees();
            let tilt = (tilt + 45.0).rem_euclid(90.0) - 45.0;
            let angle = self.photo().settings.crop.angle - tilt;
            self.set_crop_angle(angle, cx);
            return;
        }
        let crop = self.photo().settings.crop;
        self.set_crop(crop, true, cx);
    }

    /// The crop overlay, over Develop's loupe while the tool is open. It takes the pointer: the
    /// viewport under it would pan with a drag, and the photo would follow the handle being
    /// dragged, which then never moves on the photo.
    pub fn render_crop_overlay(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let tool = self.crop_tool.as_ref()?;
        let geometry = self.crop_on_screen();
        let guides = tool.guides;
        let line = tool.drag.as_ref().filter(|d| d.handle == Handle::Straighten).map(|d| (d.start, d.current));
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .debug_selector(|| "crop-tool".into())
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, _| {
                            let Some((rect, _, _)) = geometry else { return };
                            paint_overlay(bounds, rect, guides, line, window);
                        },
                    )
                    .size_full(),
                )
                .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    this.crop_press(e, cx);
                }))
                .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                    if e.pressed_button == Some(MouseButton::Left) {
                        this.crop_move(e, cx);
                    }
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.crop_release(e, cx)))
                .on_mouse_up_out(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.crop_release(e, cx))),
        )
    }

    /// The Crop & Straighten panel.
    pub fn render_crop_panel(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let p = palette(cx);
        let t = theme(cx);
        let tool = self.crop_tool.as_ref()?;
        let locked = tool.locked.is_some();
        let custom = tool.aspect_id == "custom";
        let (aspect, angle, custom_fields) = (tool.aspect.clone(), tool.angle.clone(), tool.custom.clone());
        let angle = self.develop_slider(angle, cx);
        let angle_value = self.photo().settings.crop.angle;
        let row = |label: &'static str| {
            div().flex().items_center().gap(px(t.spacing.small)).child(div().w(px(56.0)).flex_none().text_color(p.text_muted).child(label))
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(t.spacing.small))
                .p(px(t.spacing.medium))
                .border_b_1()
                .border_color(p.border)
                .child(section_title("Crop & Straighten", cx).child(crate::develop_help::panel_help("crop", "Crop and Straighten", cx)))
                .child(
                    row("Aspect")
                        .child(div().flex_1().min_w(px(0.0)).child(aspect.help("tip-crop-aspect", "Crop aspect", "Choose the proportions of the crop.", CHOOSE)))
                        .child(
                            Button::new(if locked { "Locked" } else { "Unlocked" })
                                .id(ui::id("crop-lock"))
                                .variant(if locked { ButtonVariant::Secondary } else { ButtonVariant::Ghost })
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_crop_lock(cx)))
                                .help("crop-lock-help", "Lock crop aspect", "Keep the current proportions while dragging the crop.", Command::LockCropAspect.label(cx)),
                        ),
                )
                .when(custom, |e| {
                    e.child(
                        row("Ratio")
                            .child(div().w(px(56.0)).child(custom_fields.0.help("tip-ratio-width", "Ratio width", "Enter the width part of the custom crop ratio.", "Return applies the ratio")))
                            .child(div().text_color(p.text_muted).child("×"))
                            .child(div().w(px(56.0)).child(custom_fields.1.help("tip-ratio-height", "Ratio height", "Enter the height part of the custom crop ratio.", "Return applies the ratio"))),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_color(p.text_muted).child("Angle"))
                        .child(div().font_family(crate::ui::MONO).text_size(px(t.typography.caption)).child(format!("{angle_value:+.1}°"))),
                )
                .child(angle.help("tip-straighten-angle", "Straighten angle", "Rotate the crop to level the photo.", SLIDER))
                .child(
                    div()
                        .flex()
                        .gap(px(t.spacing.small))
                        .child(
                            div().debug_selector(|| "crop-auto-button".into()).child(Button::new("Auto")
                                .id(ui::id("crop-auto"))
                                .disabled(tool.auto.is_some())
                                .variant(ButtonVariant::Secondary)
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| this.auto_straighten(cx)))
                                .help("crop-auto-help", "Auto straighten", "Look for a horizon and correct its angle.", ACTIVATE)),
                        )
                        .child(
                            Button::new("Reset")
                                .id(ui::id("crop-reset"))
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| this.reset_crop(cx)))
                                .help("crop-reset-help", "Reset crop", "Restore the full photo and its original angle.", ACTIVATE),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("Done")
                                .id(ui::id("crop-done"))
                                .variant(ButtonVariant::Default)
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| this.close_crop_tool(true, cx)))
                                .help("crop-done-help", "Apply crop", "Keep the crop and return to Develop.", "Return"),
                        ),
                )
                .child(
                    div()
                        .text_size(px(t.typography.caption))
                        .text_color(p.text_muted)
                        .child(format!("Drag edges or corners · {}-drag along a horizon to straighten · {} guides · {} swap aspect · {} done · {} cancel",
                            key_label("secondary"), Command::CycleCropGuides.label(cx), Command::Reject.label(cx),
                            Command::OpenSelected.label(cx), Command::ExitGallery.label(cx))),
                ),
        )
    }
}

/// What a drag of `handle` asks for, from the crop `from` when it started. `delta` is the
/// pointer's move and `at` its place, both in fractions of the canvas; `locked` keeps the
/// width-over-height ratio in a `space` (photo width, height) photo.
fn drag_crop(from: Crop, handle: Handle, delta: (f32, f32), at: (f32, f32), locked: Option<f32>, space: (f32, f32)) -> Crop {
    const MIN: f32 = 0.03;
    let mut c = from;
    match handle {
        Handle::Move => {
            let dx = delta.0.clamp(-from.left, 1.0 - from.right);
            let dy = delta.1.clamp(-from.top, 1.0 - from.bottom);
            return Crop { left: from.left + dx, right: from.right + dx, top: from.top + dy, bottom: from.bottom + dy, ..from };
        }
        Handle::Left | Handle::TopLeft | Handle::BottomLeft => c.left = at.0.min(from.right - MIN),
        Handle::Right | Handle::TopRight | Handle::BottomRight => c.right = at.0.max(from.left + MIN),
        _ => {}
    }
    match handle {
        Handle::Top | Handle::TopLeft | Handle::TopRight => c.top = at.1.min(from.bottom - MIN),
        Handle::Bottom | Handle::BottomLeft | Handle::BottomRight => c.bottom = at.1.max(from.top + MIN),
        _ => {}
    }
    let Some(ratio) = locked else { return c };
    let (w, h) = space;
    // Keep the shape: a corner sets the width and the height follows, anchored at the opposite
    // corner; an edge sets one side and the other follows about the centre.
    let width_px = c.width() * w;
    let height_px = c.height() * h;
    match handle {
        Handle::TopLeft | Handle::TopRight | Handle::BottomLeft | Handle::BottomRight => {
            let nh = width_px / ratio / h;
            if matches!(handle, Handle::TopLeft | Handle::TopRight) {
                c.top = c.bottom - nh;
            } else {
                c.bottom = c.top + nh;
            }
        }
        Handle::Left | Handle::Right => {
            let (cy, nh) = ((from.top + from.bottom) / 2.0, width_px / ratio / h);
            c.top = cy - nh / 2.0;
            c.bottom = cy + nh / 2.0;
        }
        Handle::Top | Handle::Bottom => {
            let (cx, nw) = ((from.left + from.right) / 2.0, height_px * ratio / w);
            c.left = cx - nw / 2.0;
            c.right = cx + nw / 2.0;
        }
        _ => {}
    }
    c
}

/// As far from `from` toward `to` as stays on the photo.
fn toward(from: Crop, to: Crop, warp: &Warp) -> Crop {
    let mix = |t: f32| Crop {
        left: from.left + (to.left - from.left) * t,
        top: from.top + (to.top - from.top) * t,
        right: from.right + (to.right - from.right) * t,
        bottom: from.bottom + (to.bottom - from.bottom) * t,
        angle: to.angle,
    };
    if !from.is_inside(warp) {
        return to.fit(warp);
    }
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..20 {
        let mid = (lo + hi) / 2.0;
        if mix(mid).is_inside(warp) { lo = mid } else { hi = mid }
    }
    mix(lo)
}

fn paint_overlay(
    bounds: Bounds<Pixels>,
    rect: Bounds<Pixels>,
    guides: Guides,
    line: Option<(Point<Pixels>, Point<Pixels>)>,
    window: &mut Window,
) {
    let shade = gpui_pre::black().opacity(0.55);
    let white = gpui_pre::white();
    // Everything outside the crop, dimmed.
    let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    for area in [
        Bounds::from_corners(bounds.origin, point(bounds.right(), t)),
        Bounds::from_corners(point(bounds.left(), b), bounds.bottom_right()),
        Bounds::from_corners(point(bounds.left(), t), point(l, b)),
        Bounds::from_corners(point(r, t), point(bounds.right(), b)),
    ] {
        if area.size.width > px(0.0) && area.size.height > px(0.0) {
            window.paint_quad(fill(area, shade));
        }
    }
    let hline = |y: Pixels, window: &mut Window, alpha: f32| {
        window.paint_quad(fill(Bounds::new(point(l, y), size(rect.size.width, px(1.0))), white.opacity(alpha)))
    };
    let vline = |x: Pixels, window: &mut Window, alpha: f32| {
        window.paint_quad(fill(Bounds::new(point(x, t), size(px(1.0), rect.size.height)), white.opacity(alpha)))
    };
    let (w, h) = (rect.size.width, rect.size.height);
    match guides {
        Guides::Thirds => {
            for f in [1.0 / 3.0, 2.0 / 3.0] {
                hline(t + h * f, window, 0.5);
                vline(l + w * f, window, 0.5);
            }
        }
        Guides::Grid => {
            for i in 1..8 {
                let f = i as f32 / 8.0;
                hline(t + h * f, window, 0.3);
                vline(l + w * f, window, 0.3);
            }
        }
        Guides::Golden => {
            for f in [0.382, 0.618] {
                hline(t + h * f, window, 0.5);
                vline(l + w * f, window, 0.5);
            }
        }
        Guides::Diagonal => {
            let side = w.min(h);
            for (from, dir) in [((l, t), (1.0, 1.0)), ((r, t), (-1.0, 1.0)), ((l, b), (1.0, -1.0)), ((r, b), (-1.0, -1.0))] {
                dots(window, point(from.0, from.1), point(from.0 + side * dir.0, from.1 + side * dir.1), white.opacity(0.5));
            }
        }
        Guides::None => {}
    }
    // The frame and its handles.
    for edge in [
        Bounds::new(point(l, t), size(w, px(1.0))),
        Bounds::new(point(l, b - px(1.0)), size(w, px(1.0))),
        Bounds::new(point(l, t), size(px(1.0), h)),
        Bounds::new(point(r - px(1.0), t), size(px(1.0), h)),
    ] {
        window.paint_quad(fill(edge, white.opacity(0.9)));
    }
    let handle = px(8.0);
    for (x, y) in [(l, t), (r, t), (l, b), (r, b), ((l + r) / 2.0, t), ((l + r) / 2.0, b), (l, (t + b) / 2.0), (r, (t + b) / 2.0)] {
        window.paint_quad(fill(Bounds::new(point(x - handle / 2.0, y - handle / 2.0), size(handle, handle)), white));
    }
    if let Some((a, b)) = line {
        dots(window, a, b, gpui_pre::hsla(0.13, 0.95, 0.6, 1.0));
    }
}

/// A dotted line from `a` to `b`.
fn dots(window: &mut Window, a: Point<Pixels>, b: Point<Pixels>, color: impl Into<gpui_pre::Hsla>) {
    let color = color.into();
    let (dx, dy) = (f32::from(b.x - a.x), f32::from(b.y - a.y));
    let n = (dx.hypot(dy) / 4.0) as usize;
    for i in 0..=n {
        let f = i as f32 / n.max(1) as f32;
        let p = point(a.x + px(dx * f), a.y + px(dy * f));
        window.paint_quad(fill(Bounds::new(point(p.x - px(1.0), p.y - px(1.0)), size(px(2.0), px(2.0))), color));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_corners_keep_the_shape() {
        let space = (1.5, 1.0);
        let from = Crop::default().with_aspect(1.0, &Warp::plain(1.5, 1.0));
        let dragged = drag_crop(from, Handle::BottomRight, (-0.1, 0.0), (from.right - 0.1, from.bottom), Some(1.0), space);
        assert!((dragged.aspect(space.0, space.1) - 1.0).abs() < 1e-3);
        // Anchored at the top-left.
        assert_eq!((dragged.left, dragged.top), (from.left, from.top));
    }

    #[test]
    fn free_edges_move_alone_and_moves_stay_on_the_canvas() {
        let from = Crop { left: 0.2, top: 0.2, right: 0.8, bottom: 0.8, angle: 0.0 };
        let left = drag_crop(from, Handle::Left, (0.0, 0.0), (0.1, 0.5), None, (1.5, 1.0));
        assert_eq!((left.left, left.right, left.top), (0.1, 0.8, 0.2));
        let moved = drag_crop(from, Handle::Move, (0.5, -0.5), (0.0, 0.0), None, (1.5, 1.0));
        assert!((moved.right - 1.0).abs() < 1e-6 && moved.top.abs() < 1e-6);
    }

    #[test]
    fn a_drag_onto_an_empty_corner_stops_at_the_photo() {
        let warp = Warp::plain(1.5, 1.0);
        let from = Crop::largest(1.5, 6.0, &warp);
        let wanted = Crop { right: 1.0, bottom: 1.0, ..from };
        let got = toward(from, wanted, &warp);
        assert!(got.is_inside(&warp) && got.right >= from.right);
    }
}
