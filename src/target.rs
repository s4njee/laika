//! The targeted adjustment tool: while it's on, a drag on the photo edits the panel that owns
//! it. The Tone curve has one, and the Color mixer has one for each of Hue, Saturation,
//! Luminance and the B&W mix. Only one is on at a time.

use gpui_pre::{
    Context, CursorStyle, Div, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, div,
    prelude::*,
};

use crate::app::{Module, Laika};
use crate::imaging::mixer::Mix;

/// Which panel a drag on the photo edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetTool {
    Curve,
    Mixer(Mix),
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
            self.target = None;
        } else {
            self.target = Some(tool);
            self.set_module(Module::Develop, cx);
            let panel = match tool {
                TargetTool::Curve => crate::tone_curve::PANEL,
                TargetTool::Mixer(_) => crate::color_mixer::PANEL,
            };
            if !self.open_panels.contains(&panel) {
                self.open_panels.push(panel);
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
            None => {}
        }
    }

    fn target_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        match self.target {
            Some(TargetTool::Curve) => self.curve_target_move(position, cx),
            Some(TargetTool::Mixer(_)) => self.mixer_target_move(position, cx),
            None => {}
        }
    }

    fn target_release(&mut self, cx: &mut Context<Self>) {
        self.curve_target_release(cx);
        self.mixer_target_release(cx);
    }

    /// Over the loupe while a tool is on: it takes the pointer, so a drag doesn't pan or zoom.
    pub fn render_target_overlay(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if self.target.is_none() || self.crop_tool.is_some() || self.before {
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
