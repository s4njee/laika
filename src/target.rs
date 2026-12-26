//! The targeted adjustment tool: while it's on, a drag on the photo edits the panel that owns
//! it. The Tone curve has one, and the Color mixer has one for each of Hue, Saturation,
//! Luminance and the B&W mix. Only one is on at a time.

use gpui_pre::{
    Context, CursorStyle, Div, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, div,
    prelude::*,
};

use crate::app::{Module, Laika};
use crate::imaging::mixer::Mix;
use crate::negative_panel::FilmSample;
use crate::point_colour_panel::ColourScope;

/// Which panel a drag on the photo edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetTool {
    Curve,
    Mixer(Mix),
    PointColour(ColourScope),
    Film(FilmSample),
}

impl Laika {
    /// Turn a panel's tool on, or off if it is the one that's on.
    pub fn toggle_target(&mut self, tool: TargetTool, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        self.curve.drag = None;
        self.mixer.drag = None;
        if self.target == Some(tool) {
            if !self.cancel_point_picker(cx) && !self.cancel_film_picker(cx) {
                self.target = None;
            }
        } else {
            self.close_retouch(cx);
            if matches!(tool, TargetTool::PointColour(_) | TargetTool::Film(_)) {
                self.close_white_picker(cx);
                self.close_crop_tool(true, cx);
                self.lens_panel.guided = false;
                self.detail.mask_preview = false;
                self.masking.pending = None;
                self.masking.picking = None;
            }
            if matches!(tool, TargetTool::Film(_)) {
                self.close_masking(cx);
                if self.before {
                    self.toggle_before(cx);
                }
                if self.reference.on {
                    self.toggle_reference_view(cx);
                }
                self.look.hover = None;
            }
            self.target = Some(tool);
            self.set_module(Module::Develop, cx);
            let panel = match tool {
                TargetTool::Curve => Some(crate::workspace::Section::ToneCurve),
                TargetTool::Film(_) => Some(crate::workspace::Section::Basic),
                TargetTool::Mixer(_) | TargetTool::PointColour(ColourScope::Photo) => Some(crate::workspace::Section::ColorMixer),
                TargetTool::PointColour(ColourScope::Mask(_)) => None,
            };
            if let Some(panel) = panel {
                self.show_adjustment(panel, cx);
            }
            // The mixer's tool reads colours from a develop of its own.
            self.request_develop(cx);
        }
        cx.notify();
    }

    fn target_press(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        match self.target {
            Some(TargetTool::Curve) => self.curve_target_press(position, cx),
            Some(TargetTool::Mixer(mix)) => self.mixer_target_press(mix, position, cx),
            Some(TargetTool::PointColour(scope)) => self.point_colour_press(scope, position, cx),
            Some(TargetTool::Film(sample)) => self.film_pick(sample, position, cx),
            None => {}
        }
    }

    fn target_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        match self.target {
            Some(TargetTool::Curve) => self.curve_target_move(position, cx),
            Some(TargetTool::Mixer(_)) => self.mixer_target_move(position, cx),
            Some(TargetTool::PointColour(_) | TargetTool::Film(_)) | None => {}
        }
    }

    fn target_release(&mut self, cx: &mut Context<Self>) {
        self.curve_target_release(cx);
        self.mixer_target_release(cx);
    }

    /// Over the loupe while a tool is on: it takes the pointer, so a drag doesn't pan or zoom.
    pub fn render_target_overlay(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if self.target.is_none() || self.crop_tool.is_some() || self.loupe.show_before.get() {
            return None;
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .cursor(CursorStyle::Crosshair)
                .debug_selector(|| "target-tool".into())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, e: &MouseDownEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        if matches!(this.target, Some(TargetTool::PointColour(_) | TargetTool::Film(_))) {
                            // The picker finishes on mouse down. The same click must not zoom.
                            cx.stop_propagation();
                        }
                        this.target_press(e.position, cx);
                    }),
                )
                .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                    if e.pressed_button == Some(MouseButton::Left) {
                        this.target_move(e.position, cx);
                    } else {
                        // A release outside the photo never arrived.
                        this.target_release(cx);
                        this.loupe_hover(Some(e.position), cx);
                    }
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.target_release(cx)))
                .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.target_release(cx))),
        )
    }
}
