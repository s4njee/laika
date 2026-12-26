//! Develop's two renderings share a single camera. The divider only changes their viewports.

use std::{rc::Rc, sync::Arc};

use gpui_pre::{
    Bounds, Context, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Size, WeakEntity,
    Window, div, point, prelude::*, px, relative, size,
};
use mkit::context_menu::MenuItem;
use mkit::viewport::ViewTransform;
use serde_json::{Value, json};

use crate::app::{Laika, Loupe, Module};
use crate::imaging::{Param, Settings, Show};
use crate::ui::{self, rgba};

pub const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    SideLeftRight,
    SideTopBottom,
    #[default]
    SplitLeftRight,
    SplitTopBottom,
}

impl Mode {
    const ALL: [Self; 4] = [
        Self::SideLeftRight,
        Self::SideTopBottom,
        Self::SplitLeftRight,
        Self::SplitTopBottom,
    ];

    pub(crate) const IDS: &'static [&'static str] = &["side-left-right", "side-top-bottom", "split-left-right", "split-top-bottom"];

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.id() == id)
    }

    pub(crate) fn options() -> impl Iterator<Item = (&'static str, &'static str)> {
        Self::ALL.into_iter().map(|mode| (mode.id(), mode.label()))
    }

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::SideLeftRight => "side-left-right",
            Self::SideTopBottom => "side-top-bottom",
            Self::SplitLeftRight => "split-left-right",
            Self::SplitTopBottom => "split-top-bottom",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::SideLeftRight => "Side by Side (Left / Right)",
            Self::SideTopBottom => "Side by Side (Top / Bottom)",
            Self::SplitLeftRight => "Split (Left / Right)",
            Self::SplitTopBottom => "Split (Top / Bottom)",
        }
    }

    fn stacked(self) -> bool {
        matches!(self, Self::SideTopBottom | Self::SplitTopBottom)
    }

    fn side(self) -> bool {
        matches!(self, Self::SideLeftRight | Self::SideTopBottom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    mode: Mode,
    fraction: f32,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            mode: Mode::default(),
            fraction: 0.5,
        }
    }
}

impl Layout {
    const MIN: f32 = 0.1;
    const MAX: f32 = 0.9;

    pub fn to_json(self) -> Value {
        json!({ "mode": self.mode.id(), "divider": self.fraction })
    }

    pub fn from_json(value: &Value, default: Mode) -> Self {
        let mode = value["mode"]
            .as_str()
            .and_then(|id| Mode::ALL.into_iter().find(|mode| mode.id() == id));
        let fraction = value["divider"].as_f64().unwrap_or(0.5) as f32;
        Self {
            mode: mode.unwrap_or(default),
            fraction: fraction.clamp(Self::MIN, Self::MAX),
        }
    }

    pub(crate) fn mode(self) -> Mode {
        self.mode
    }

    pub(crate) fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    pub fn panes(self, bounds: Bounds<Pixels>) -> [Bounds<Pixels>; 2] {
        let clamp = |length: Pixels| length * self.fraction;
        let (origin, extent) = (bounds.origin, bounds.size);
        if self.mode.stacked() {
            let cut = clamp(extent.height);
            [
                Bounds::new(origin, size(extent.width, cut)),
                Bounds::new(point(origin.x, origin.y + cut), size(extent.width, extent.height - cut)),
            ]
        } else {
            let cut = clamp(extent.width);
            [
                Bounds::new(origin, size(cut, extent.height)),
                Bounds::new(point(origin.x + cut, origin.y), size(extent.width - cut, extent.height)),
            ]
        }
    }

    /// The nominal half-window size keeps Fit and Fill stable throughout a drag.
    pub fn fit_size(self, extent: Size<Pixels>) -> Size<Pixels> {
        match self.mode {
            Mode::SideLeftRight => size(extent.width / 2.0, extent.height),
            Mode::SideTopBottom => size(extent.width, extent.height / 2.0),
            _ => extent,
        }
    }

    /// Convert the shared camera to coordinates local to a pane.
    pub fn pane_transform(self, bounds: Bounds<Pixels>, pane: Bounds<Pixels>, mut t: ViewTransform) -> ViewTransform {
        let shift = if self.mode.side() {
            point(
                (pane.size.width - bounds.size.width) / 2.0,
                (pane.size.height - bounds.size.height) / 2.0,
            )
        } else {
            bounds.origin - pane.origin
        };
        t.offset_x += shift.x.as_f32();
        t.offset_y += shift.y.as_f32();
        t
    }

    /// Map the point being zoomed into the coordinate space of the shared camera.
    pub fn camera_anchor(self, extent: Size<Pixels>, at: Point<f32>) -> Point<f32> {
        if !self.mode.side() {
            return at;
        }
        let bounds = Bounds::new(point(px(0.0), px(0.0)), extent);
        let [before, after] = self.panes(bounds);
        let pane = if before.contains(&point(px(at.x), px(at.y))) {
            before
        } else {
            after
        };
        let local = self.pane_transform(bounds, pane, ViewTransform::default());
        point(
            at.x - pane.origin.x.as_f32() - local.offset_x,
            at.y - pane.origin.y.as_f32() - local.offset_y,
        )
    }

    fn axis(self, at: Point<Pixels>) -> f32 {
        if self.mode.stacked() { at.y.as_f32() } else { at.x.as_f32() }
    }

    fn span(self, extent: Size<Pixels>) -> f32 {
        if self.mode.stacked() {
            extent.height.as_f32()
        } else {
            extent.width.as_f32()
        }
    }
}

/// Use the current framing in both panes so a split meets on the same part of the photo.
pub fn framed(mut before: Settings, after: Settings) -> Settings {
    before.crop = after.crop;
    before.transform = after.transform;
    before.lens.on = after.lens.on;
    before.lens.lens = after.lens.lens;
    before.lens.profile = after.lens.profile;
    before.lens.remove_ca = after.lens.remove_ca;
    for param in Param::TRANSFORM
        .iter()
        .copied()
        .chain([Param::LensDistortion, Param::LensProfileDistortion])
    {
        before.set(param, after.get(param));
    }
    before
}

impl Laika {
    pub fn comparison_layout(&self) -> Option<Layout> {
        (SUPPORTED
            && self.before
            && self.has_photos()
            && self.module == Module::Develop
            && !self.reference.on
            && self.crop_tool.is_none()
            && !self.picker.on
            && !self.masking.on
            && !self.lens_panel.guided
            && self.target.is_none()
            && self.show_mode() == Show::Photo)
            .then_some(self.before_after)
    }

    pub fn before_settings(&self, view: Settings) -> Settings {
        if SUPPORTED {
            let before = self.photo().before_settings.as_deref().copied().unwrap_or_default();
            framed(before, view)
        } else {
            Settings::default()
        }
    }

    pub fn close_comparison(&mut self, cx: &mut Context<Self>) {
        if SUPPORTED && self.before {
            self.toggle_before(cx);
        }
    }

    pub fn comparison_items(&self) -> Vec<MenuItem> {
        let mut items: Vec<_> = Mode::ALL
            .into_iter()
            .map(|mode| {
                let item = MenuItem::new(mode.id(), mode.label());
                if self.before && self.before_after.mode == mode {
                    item.checked(true).disabled(true)
                } else {
                    item
                }
            })
            .collect();
        let before = self.photo().before_settings.as_deref().copied().unwrap_or_default();
        let same = before == self.photo().settings;
        items.extend([
            MenuItem::new("copy-before-to-after", "Copy Before to After").disabled(same),
            MenuItem::new("copy-after-to-before", "Copy After to Before").disabled(same),
        ]);
        items
    }

    pub fn choose_comparison(&mut self, item: &str, cx: &mut Context<Self>) {
        if !SUPPORTED || !self.has_photos() || self.module != Module::Develop {
            return;
        }
        match item {
            "copy-before-to-after" => {
                let settings = self.photo().before_settings.as_deref().copied().unwrap_or_default();
                if settings != self.photo().settings {
                    self.edit(cx, |photo| {
                        photo.settings = settings;
                        photo.record(format!("copy-before-{}", photo.history.len()), "Copy Before to After", "");
                    });
                }
            }
            "copy-after-to-before" => {
                let settings = self.photo().settings;
                if self.photo().before_settings.as_deref().copied().unwrap_or_default() != settings {
                    let id = self.selected;
                    let before = self.capture_photos(&[id], false);
                    self.catalog.photo_mut(id).before_settings = Some(Arc::new(settings));
                    self.dirty.insert(id);
                    self.record_catalog_and_photos(None, "Copy After to Before", before, None);
                    self.save_now(cx);
                    if self.before {
                        self.request_develop(cx);
                    }
                    cx.notify();
                }
            }
            _ => {
                let Some(mode) = Mode::ALL.into_iter().find(|mode| mode.id() == item) else {
                    return;
                };
                if mode != self.before_after.mode || self.before_after_uses_default {
                    self.before_after_uses_default = false;
                    self.before_after = Layout {
                        mode,
                        ..Layout::default()
                    };
                    self.save_ui_state();
                }
                if self.before {
                    self.reference.on = false;
                    self.viewport.update(cx, |_, cx| cx.notify());
                    cx.notify();
                } else {
                    self.toggle_before(cx);
                }
            }
        }
    }

    fn move_comparison(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let fraction = fraction.clamp(Layout::MIN, Layout::MAX);
        if self.before_after.fraction != fraction {
            self.before_after.fraction = fraction;
            self.loupe.comparison.set(Some(self.before_after));
            self.viewport.update(cx, |_, cx| cx.notify());
            self.comparison_overlay.update(cx, |_, cx| cx.notify());
        }
    }

    pub fn drag_comparison(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(grab) = self.comparison_grab else { return };
        if event.pressed_button != Some(MouseButton::Left) || self.comparison_layout().is_none() {
            self.finish_comparison_drag(cx);
        } else if let Some(bounds) = self.loupe.bounds.get() {
            let layout = self.before_after;
            let span = layout.span(bounds.size);
            if span > 0.0 {
                self.move_comparison((layout.axis(event.position - bounds.origin) - grab) / span, cx);
            }
            cx.stop_propagation();
        }
    }

    pub fn finish_comparison_drag(&mut self, cx: &mut Context<Self>) {
        if self.comparison_grab.take().is_some() {
            self.save_ui_state();
            cx.notify();
        }
    }
}

/// Divider gestures invalidate the loupe and this overlay so the adjustment panels stay cached.
pub struct Overlay {
    app: WeakEntity<Laika>,
    loupe: Rc<Loupe>,
    focus: FocusHandle,
    pub proofing: bool,
}

impl Overlay {
    pub fn new(app: WeakEntity<Laika>, loupe: Rc<Loupe>, cx: &mut Context<Self>) -> Self {
        Self {
            app,
            loupe,
            focus: cx.focus_handle(),
            proofing: false,
        }
    }
}

impl Render for Overlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(layout) = self.loupe.comparison.get() else {
            return div();
        };
        let theme = ui::theme(cx);
        let inset = px(theme.spacing.small);
        let palette = ui::palette(cx);
        let stacked = layout.mode.stacked();
        let at = relative(layout.fraction);
        let focus = self.focus.clone();
        let (on_press, on_key) = (self.app.clone(), self.app.clone());
        let caption = |label, top| {
            div()
                .absolute()
                .top(top)
                .left(inset)
                .px(inset)
                .py(px(2.0))
                .rounded(px(theme.radii.small))
                .text_size(px(theme.typography.caption))
                .text_color(ui::PHOTO_TEXT)
                .bg(rgba(0x0a0a0a, 0.75))
                .child(label)
        };
        let divider = div()
            .id("comparison-divider")
            .debug_selector(|| "comparison-divider".into())
            .map(|divider| crate::develop_help::on(divider, "Before and After divider", "Change how much of the preview each side takes.", "Drag or use the arrow keys · Home / End to move to the limits"))
            .occlude()
            .absolute()
            .flex()
            .items_center()
            .justify_center()
            .when(stacked, |e| {
                e.left_0().top(at).mt(px(-8.0)).w_full().h(px(16.0)).cursor_row_resize()
            })
            .when(!stacked, |e| {
                e.top_0().left(at).ml(px(-8.0)).h_full().w(px(16.0)).cursor_col_resize()
            })
            .child(
                div()
                    .absolute()
                    .bg(rgba(0x000000, 0.75))
                    .when(stacked, |e| e.w_full().h(px(4.0)))
                    .when(!stacked, |e| e.h_full().w(px(4.0))),
            )
            .child(
                div()
                    .absolute()
                    .bg(ui::PHOTO_TEXT)
                    .when(stacked, |e| e.w_full().h(px(2.0)))
                    .when(!stacked, |e| e.h_full().w(px(2.0))),
            )
            .child(
                div()
                    .bg(palette.surface)
                    .border_1()
                    .border_color(palette.text_muted)
                    .rounded(px(theme.radii.small))
                    .when(stacked, |e| e.w(px(30.0)).h(px(12.0)))
                    .when(!stacked, |e| e.h(px(30.0)).w(px(12.0))),
            )
            .track_focus(&focus)
            .tab_index(0)
            .key_context("ComparisonDivider")
            .role(gpui_pre::accesskit::Role::Splitter)
            .aria_label("Before and After divider")
            .aria_orientation(if stacked {
                gpui_pre::accesskit::Orientation::Horizontal
            } else {
                gpui_pre::accesskit::Orientation::Vertical
            })
            .aria_numeric_value(f64::from(layout.fraction * 100.0))
            .aria_min_numeric_value(f64::from(Layout::MIN * 100.0))
            .aria_max_numeric_value(f64::from(Layout::MAX * 100.0))
            .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
                on_press
                    .update(cx, |app, cx| {
                        if let Some(bounds) = app.loupe.bounds.get() {
                            window.focus(&focus, cx);
                            app.loupe_press = None;
                            app.comparison_grab =
                                Some(layout.axis(event.position - bounds.origin) - layout.span(bounds.size) * layout.fraction);
                            cx.stop_propagation();
                        }
                    })
                    .ok();
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let fraction = match (stacked, event.keystroke.key.as_str()) {
                    (false, "left") | (true, "up") => layout.fraction - 0.025,
                    (false, "right") | (true, "down") => layout.fraction + 0.025,
                    (_, "home") => Layout::MIN,
                    (_, "end") => Layout::MAX,
                    _ => return,
                };
                on_key
                    .update(cx, |app, cx| {
                        app.move_comparison(fraction, cx);
                        app.save_ui_state();
                        cx.notify();
                        cx.stop_propagation();
                        window.prevent_default();
                    })
                    .ok();
            });
        div()
            .absolute()
            .top(inset)
            .bottom(inset)
            .left(inset)
            .right(inset)
            .child(caption(
                if self.loupe.before.borrow().is_some() {
                    "Before"
                } else {
                    "Preparing Before…"
                },
                if self.proofing {
                    px(theme.controls.xsmall + theme.spacing.medium)
                } else {
                    inset
                },
            ))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .when(stacked, |e| e.top(at).left_0())
                    .when(!stacked, |e| e.left(at))
                    .child(caption("After", inset)),
            )
            .child(divider)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_keeps_world_points_aligned_as_the_divider_moves() {
        let bounds = Bounds::new(point(px(25.0), px(12.0)), size(px(800.0), px(600.0)));
        let t = ViewTransform {
            scale: 3.0,
            offset_x: -52.0,
            offset_y: -43.0,
        };
        let world = point(110.0, 70.0);
        let screen = |pane: Bounds<Pixels>, local: Point<f32>| pane.origin + point(px(local.x), px(local.y));
        for mode in [Mode::SplitLeftRight, Mode::SplitTopBottom] {
            for fraction in [0.125, 0.5, 0.75] {
                let layout = Layout { mode, fraction };
                for pane in layout.panes(bounds) {
                    assert_eq!(
                        screen(pane, layout.pane_transform(bounds, pane, t).world_to_screen(world)),
                        screen(bounds, t.world_to_screen(world)),
                    );
                }
            }
        }
    }

    #[test]
    fn side_by_side_keeps_pane_centers_and_pointer_zoom_linked() {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(600.0)));
        let camera_center = point(400.0, 300.0);
        let t = ViewTransform {
            scale: 2.0,
            offset_x: -150.0,
            offset_y: -35.0,
        };
        let world = t.screen_to_world(camera_center);
        for mode in [Mode::SideLeftRight, Mode::SideTopBottom] {
            let centered = Layout {
                mode,
                ..Layout::default()
            };
            let layout = Layout { mode, fraction: 0.75 };
            assert_eq!(layout.fit_size(bounds.size), centered.fit_size(bounds.size));
            for pane in layout.panes(bounds) {
                let local = layout.pane_transform(bounds, pane, t).world_to_screen(world);
                assert_eq!(local, point(pane.size.width.as_f32() / 2.0, pane.size.height.as_f32() / 2.0));
                let at = pane.center() + point(px(15.0), px(10.0));
                assert_eq!(
                    layout.camera_anchor(bounds.size, point(at.x.as_f32(), at.y.as_f32())),
                    point(415.0, 310.0)
                );
            }
        }
    }
}
