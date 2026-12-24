//! Stateless tooltip wrapper using GPUI's delayed hover tooltip support.
extern crate gpui_pre as gpui;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gpui_pre::{AnyElement, IntoElement, Render, RenderOnce, Window, div, prelude::*, px};
use mkit_core::theme::Theme;

const SHOW_DELAY: Duration = Duration::from_millis(500);
static NEXT_TOOLTIP_ID: AtomicUsize = AtomicUsize::new(1);

#[derive(IntoElement)]
pub struct Tooltip {
    label: String,
    child: AnyElement,
    disabled: bool,
    id: usize,
}

impl Tooltip {
    /// Attach help to the element itself, preserving its layout and identity.
    pub fn attach<E: StatefulInteractiveElement>(control: E, label: impl Into<String>) -> E {
        let label = label.into();
        control
            .aria_description(label.clone())
            .tooltip_show_delay(SHOW_DELAY)
            .tooltip(move |_, cx| cx.new(|_| TooltipLabel(label.clone())).into())
    }

    pub fn new(label: impl Into<String>, child: impl IntoElement) -> Self {
        Self {
            label: label.into(),
            child: child.into_any_element(),
            disabled: false,
            id: NEXT_TOOLTIP_ID.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// A stable id for the wrapper. Without one each construction takes a new id, so a wrapper
    /// rebuilt every frame gives its child a new element identity every frame, and a click
    /// whose press and release fall in different frames is lost. Unique among siblings.
    pub fn id(mut self, id: usize) -> Self {
        self.id = id;
        self
    }

    pub fn disabled(mut self, v: bool) -> Self {
        self.disabled = v;
        self
    }
}

struct TooltipLabel(String);

impl Render for TooltipLabel {
    fn render(&mut self, _: &mut Window, cx: &mut gpui_pre::Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        let c = t.colors;
        // shadcn/ui tooltip: a primary-filled label. High contrast keeps solid text on the
        // background with an outline instead of the accent fill; see the spec's theme table.
        let high_contrast = t.name == "high-contrast";
        let (bg, fg) =
            if high_contrast { (c.background, c.text) } else { (c.accent, c.accent_text) };
        div()
            .px(px(t.spacing.medium))
            // 6px (shadcn `py-1.5`): the midpoint of the xsmall and small spacing tokens.
            .py(px((t.spacing.xsmall + t.spacing.small) / 2.0))
            .rounded(px(t.radii.medium))
            .when(high_contrast, |label| {
                label.border(px(t.borders.hairline)).border_color(c.border)
            })
            .bg(bg)
            .text_color(fg)
            .text_size(px(t.typography.caption))
            .whitespace_nowrap()
            .child(self.0.clone())
    }
}

impl RenderOnce for Tooltip {
    fn render(self, _: &mut Window, _: &mut gpui_pre::App) -> impl IntoElement {
        let mut root = div().id(("mkit-tooltip-trigger", self.id)).relative().child(self.child);
        if !self.disabled {
            let label = self.label;
            root = root
                .aria_description(label.clone())
                .tooltip_show_delay(SHOW_DELAY)
                .tooltip(move |_, cx| cx.new(|_| TooltipLabel(label.clone())).into());
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_pre::{Context, FocusHandle, Focusable, KeyBinding, TestAppContext, actions};

    const KEY_CONTEXT: &str = "TooltipFocusTest";
    actions!(tooltip_test, [FocusNext]);

    struct FocusChild {
        focus: FocusHandle,
    }

    impl Focusable for FocusChild {
        fn focus_handle(&self, _: &gpui_pre::App) -> FocusHandle {
            self.focus.clone()
        }
    }

    impl Render for FocusChild {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .id("tooltip-focus-child")
                .track_focus(&self.focus)
                .tab_stop(true)
                .role(gpui_pre::accesskit::Role::Button)
                .aria_label("Focus child")
                .w(px(40.0))
                .h(px(40.0))
        }
    }

    struct TooltipHost {
        child: gpui_pre::Entity<FocusChild>,
        before: FocusHandle,
        after: FocusHandle,
    }

    impl Render for TooltipHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .key_context(KEY_CONTEXT)
                .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
                .child(div().id("before").track_focus(&self.before).tab_stop(true))
                .child(Tooltip::new("Focus child help", self.child.clone()))
                .child(div().id("after").track_focus(&self.after).tab_stop(true))
        }
    }

    struct ClickHost {
        clicks: usize,
        frames: usize,
    }

    impl Render for ClickHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.frames += 1;
            let child = div()
                .id("tooltip-click-child")
                .debug_selector(|| "tooltip-click-child".into())
                .size(px(40.0))
                .on_click(cx.listener(|this, _, _, _| this.clicks += 1));
            div().child(Tooltip::new("Help", child).id(7))
        }
    }

    /// The wrapper is rebuilt every frame. With a stable id its child keeps its identity, so a
    /// click whose press and release are a frame apart still lands.
    #[gpui_pre::test]
    fn a_stable_id_keeps_a_click_that_spans_frames(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        let (host, visual) = cx.add_window_view(|_, _| ClickHost { clicks: 0, frames: 0 });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let at = visual.debug_bounds("tooltip-click-child").unwrap().center();
        visual.simulate_mouse_down(at, gpui_pre::MouseButton::Left, gpui_pre::Modifiers::default());
        let frames = host.read_with(visual, |host, _| host.frames);
        host.update(visual, |_, cx| cx.notify());
        visual.update(|window, cx| window.draw(cx).clear(cx));
        assert!(host.read_with(visual, |host, _| host.frames) > frames, "a frame in between");
        visual.simulate_mouse_up(at, gpui_pre::MouseButton::Left, gpui_pre::Modifiers::default());
        assert_eq!(host.read_with(visual, |host, _| host.clicks), 1);
    }

    #[test]
    fn disabled_is_stored() {
        let x = Tooltip::new("Help", div()).disabled(true);
        assert!(x.disabled);
    }

    #[test]
    fn hover_delay_is_half_second() {
        assert_eq!(SHOW_DELAY, Duration::from_millis(500));
    }

    #[gpui_pre::test]
    fn tab_focus_stays_on_the_wrapped_child(cx: &mut TestAppContext) {
        cx.update(|app| {
            mkit_core::theme::set_light_theme(app);
            app.bind_keys([KeyBinding::new("tab", FocusNext, Some(KEY_CONTEXT))]);
        });
        let (host, visual) = cx.add_window_view(|_, cx| {
            let focus = cx.focus_handle().tab_stop(true);
            let child = cx.new(|_| FocusChild { focus });
            TooltipHost {
                child,
                before: cx.focus_handle().tab_stop(true),
                after: cx.focus_handle().tab_stop(true),
            }
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let (before, after) =
            host.read_with(visual, |host, _| (host.before.clone(), host.after.clone()));
        visual.update(|window, cx| before.focus(window, cx));
        visual.simulate_keystrokes("tab");
        assert!(visual.update(|window, cx| host.read(cx).child.read(cx).focus.is_focused(window)));
        visual.simulate_keystrokes("tab");
        assert!(visual.update(|window, _| after.is_focused(window)));
    }
}
