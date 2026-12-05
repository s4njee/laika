//! The Develop module: navigator, presets and history on the left, the loupe in the middle, and
//! the histogram and adjustment panels on the right, with the filmstrip underneath.

use gpui_pre::{
    App, ClickEvent, Context, Div, FontWeight, IntoElement, MouseButton, MouseDownEvent, ObjectFit, Window, canvas,
    div, img, point, prelude::*, px,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::disclosure::{DisclosurePanel, DisclosureTrigger};
use mkit::icon_button::{IconButton, Size as IconSize, Variant as IconVariant};
use mkit::tooltip::Tooltip;

use crate::app::{Laika, Zoom, mono_value};
use crate::assets::Icon;
use crate::catalog::Flag;
use crate::imaging::Param;
use crate::ui::{
    self, MONO, group_label, icon, layout, numeric, palette, rgba, section_title, theme,
};

const LEFT_WIDTH: f32 = layout::LEFT_PANEL;
const RIGHT_WIDTH: f32 = layout::RIGHT_PANEL;


impl Laika {
    pub fn render_develop(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .child(self.render_develop_left(cx))
                    .child(self.render_loupe(cx))
                    .child(self.render_develop_right(cx)),
            )
            .child(self.render_filmstrip(cx))
    }

    // ---------------------------------------------------------------- left panel

    fn render_develop_left(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        div()
            .w(px(LEFT_WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .bg(p.surface)
            .border_r_1()
            .border_color(p.border)
            .child(self.render_navigator(cx))
            .child(self.render_presets(cx))
            .child(self.render_snapshots(cx))
            .child(self.render_history(cx))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(px(t.spacing.small))
                    .p(px(t.spacing.medium))
                    .border_t_1()
                    .border_color(p.border)
                    .child(stretch(
                        Button::new("Copy settings…")
                            .id(ui::id("copy-settings"))
                            .variant(ButtonVariant::Secondary)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| this.open_copy_dialog(cx))),
                    ))
                    .child(stretch(
                        Button::new("Paste")
                            .id(ui::id("paste-settings"))
                            .variant(ButtonVariant::Secondary)
                            .size(ButtonSize::Small)
                            .disabled(self.clipboard.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.paste_settings(cx))),
                    )),
            )
    }

    fn render_navigator(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        // A history step or snapshot under the pointer shows here instead of the photo.
        let preview = self.navigator_preview();
        let previewing = preview.is_some();
        let image = preview.or_else(|| self.loupe.image.borrow().clone());
        // The part of the photo the loupe shows, as fractions of the frame.
        let visible = self.loupe.bounds.get().map(|bounds| {
            let transform = self.viewport.read(cx).transform();
            let (cw, ch) = self.loupe.content.get();
            let a = transform.screen_to_world(point(0.0, 0.0));
            let b = transform
                .screen_to_world(point(f32::from(bounds.size.width), f32::from(bounds.size.height)));
            let l = (a.x / cw).clamp(0.0, 1.0);
            let r = (b.x / cw).clamp(0.0, 1.0);
            let top = (a.y / ch).clamp(0.0, 1.0);
            let bottom = (b.y / ch).clamp(0.0, 1.0);
            (l, top, (r - l).max(0.02), (bottom - top).max(0.02))
        });
        let zoom_option = |zoom: Zoom, cx: &mut Context<Self>| {
            let selected = self.zoom == zoom;
            div()
                .id(gpui_pre::ElementId::Name(format!("zoom-{}", zoom.label()).into()))
                .role(gpui_pre::accesskit::Role::Button)
                .aria_label(format!("Zoom {}", zoom.label()))
                .px(px(2.0))
                .rounded(px(t.radii.small))
                .cursor_pointer()
                .text_color(if selected { p.text } else { p.text_muted })
                .hover(move |s| s.text_color(p.text))
                .child(zoom.label())
                .on_click(cx.listener(move |this, _, _, cx| this.set_zoom(zoom, cx)))
        };
        let options = vec![
            zoom_option(Zoom::Fit, cx),
            zoom_option(Zoom::Fill, cx),
            zoom_option(Zoom::Ratio(1), cx),
            zoom_option(Zoom::Ratio(3), cx),
        ];
        let (cw, ch) = self.loupe.content.get();
        // Fit the photo's own shape inside a square as wide as the panel.
        let side = LEFT_WIDTH - 2.0 * t.spacing.medium;
        let fit = (side / cw).min(side / ch);
        let (width, height) = (cw * fit, ch * fit);
        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .p(px(t.spacing.medium))
            .pb(px(t.spacing.large))
            .border_b_1()
            .border_color(p.border)
            .child(
                section_title("Navigator", cx).child(
                    div()
                        .flex()
                        .gap(px(t.spacing.xsmall))
                        .text_size(px(t.typography.caption))
                        .font_weight(FontWeight::NORMAL)
                        .children(options),
                ),
            )
            .child(
                div()
                    .relative()
                    .self_center()
                    .w(px(width))
                    .h(px(height))
                    .rounded(px(t.radii.small))
                    .overflow_hidden()
                    .bg(p.background)
                    .when_some(image, |e, image| {
                        // A previewed step may be cropped to another shape: show all of it.
                        let fit = if previewing { ObjectFit::Contain } else { ObjectFit::Cover };
                        e.child(img(image).size_full().object_fit(fit))
                    })
                    // Its bounds, for turning a click into a place on the photo.
                    .child({
                        let loupe = self.loupe.clone();
                        canvas(move |bounds, _, _| loupe.nav_bounds.set(Some(bounds)), |_, _, _, _| {}).absolute().size_full()
                    })
                    .id("navigator")
                    .cursor_pointer()
                    .on_mouse_down(
                        gpui_pre::MouseButton::Left,
                        cx.listener(|this, e: &gpui_pre::MouseDownEvent, _, cx| this.navigate_to(e.position, cx)),
                    )
                    .on_mouse_move(cx.listener(|this, e: &gpui_pre::MouseMoveEvent, _, cx| {
                        if e.pressed_button == Some(gpui_pre::MouseButton::Left) {
                            this.navigate_to(e.position, cx);
                        }
                    }))
                    .when_some(visible.filter(|_| !previewing), |e, (l, top, w, h)| {
                        e.child(
                            div()
                                .absolute()
                                .left(gpui_pre::relative(l))
                                .top(gpui_pre::relative(top))
                                .w(gpui_pre::relative(w))
                                .h(gpui_pre::relative(h))
                                .border_2()
                                .border_color(p.text)
                                .rounded(px(t.radii.small)),
                        )
                    }),
            )
    }

    // ---------------------------------------------------------------- loupe

    fn render_loupe(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // The white balance picker's options take the rating strip's place while it is on.
        let picking = self.picker.on;
        let picker_bar = picking.then(|| self.render_picker_bar(cx));
        // Reference view puts a second photo beside this one, in a split pane.
        let area = match self.reference_split(cx) {
            Some(split) => div().flex_1().min_h(px(0.0)).child(split).into_any_element(),
            None => self.render_loupe_area(cx).into_any_element(),
        };
        let view_toggles = self.render_view_toggles(cx);
        let p = palette(cx);
        let t = theme(cx);
        let photo = self.photo();
        let rating = photo.rating;
        let flag = photo.flag;
        let picked = flag == Flag::Picked;
        let rejected = flag == Flag::Rejected;
        let transform = self.viewport.read(cx).transform();
        // Percent of full resolution on device pixels, as Lightroom states zoom.
        let percent = if matches!(self.zoom, Zoom::Fit | Zoom::Fill) {
            self.zoom_percent(self.loupe.bounds.get().and_then(|b| self.loupe.live_transform(b.size)).map_or(transform.scale, |t| t.scale))
        } else {
            self.zoom_percent(transform.scale)
        }
        .round();
        let zoom_text = format!("{} · {percent}%", self.zoom.label());
        let stars = (1..=5u8).map(|n| {
            let filled = n <= rating;
            let label = if n == 1 { "Rate 1 star".to_string() } else { format!("Rate {n} stars") };
            IconButton::new(
                label,
                icon(
                    if filled { Icon::StarFilled } else { Icon::Star },
                    16.0,
                    if filled { p.text } else { p.disabled },
                ),
            )
            .id(ui::id(&format!("star-{n}")))
            .variant(IconVariant::Ghost)
            .size(IconSize::Small)
            .on_click(cx.listener(move |this, _, _, cx| this.set_rating(n, true, cx)))
        });
        let stars: Vec<_> = stars.collect();
        div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .bg(p.background)
            .child(area)
            .child(
                div()
                    .h(px(layout::TOOLBAR))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(t.spacing.medium))
                    .bg(p.surface)
                    .border_t_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(t.spacing.xsmall))
                            .child(Tooltip::new(
                                "Loupe view  E",
                                IconButton::new("Loupe view", icon(Icon::Loupe, layout::ICON, p.text))
                                    .id(ui::id("loupe-view"))
                                    .variant(IconVariant::Secondary)
                                    .size(IconSize::Small)
                                    .on_click(cx.listener(|this, _, _, cx| this.set_zoom(Zoom::Fit, cx))),
                            ).id(ui::id("loupe-view-tip")))
                            .child(div().debug_selector(|| "before-after".into()).child(Tooltip::new(
                                "Before and after  \\",
                                Button::new("Before / after")
                                    .id(ui::id("before-after"))
                                    .variant(if self.before { ButtonVariant::Secondary } else { ButtonVariant::Ghost })
                                    .size(ButtonSize::Small)
                                    .leading(icon(Icon::BeforeAfter, layout::ICON, p.text))
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_before(cx))),
                            ).id(ui::id("before-after-tip"))))
                            .child(view_toggles),
                    )
                    .children(picker_bar)
                    .children((!picking).then(|| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(t.spacing.medium))
                            .child(div().flex().children(stars))
                            .child(ui::vertical_rule(cx))
                            .child(self.render_label_swatches(cx))
                            .child(ui::vertical_rule(cx))
                            .child(
                                Button::new(if picked { "Picked" } else { "Pick" })
                                    .id(ui::id("pick"))
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::Small)
                                    .leading(icon(if picked { Icon::FlagFilled } else { Icon::Flag }, layout::ICON, p.text))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_flag(if picked { Flag::Unflagged } else { Flag::Picked }, cx)
                                    })),
                            )
                            .child(
                                Button::new(if rejected { "Rejected" } else { "Reject" })
                                    .id(ui::id("reject"))
                                    .variant(if rejected { ButtonVariant::Secondary } else { ButtonVariant::Ghost })
                                    .size(ButtonSize::Small)
                                    .leading(icon(Icon::FlagRejected, layout::ICON, p.text))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_flag(if rejected { Flag::Unflagged } else { Flag::Rejected }, cx)
                                    })),
                            )
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(t.spacing.small))
                            .text_size(px(t.typography.caption))
                            .text_color(p.text_muted)
                            .child("Zoom")
                            .child(div().text_color(p.text).child(mono_value(zoom_text, cx))),
                    ),
            )
    }

    /// The photo itself: the viewport, with the tools' overlays and the notes over it.
    pub(crate) fn render_loupe_area(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let crop_overlay = self.render_crop_overlay(cx);
        // The picker and the masking tool both work on the photo with a crosshair.
        let picking = self.picker.on || self.masking.on;
        let target_overlay = self.render_target_overlay(cx);
        let guided_overlay = self.render_guided_overlay(cx);
        let proof_note = self.render_proof_note(cx);
        let active_caption = self.render_active_caption(cx);
        let t = theme(cx);
        let p = palette(cx);
        let loading = self.loupe.image.borrow().is_none() && self.preview_error.is_none();
        let error = self.preview_error.clone();
        // Simulating paper, the photo sits on the paper's white, as a print would on its sheet.
        let surround = self.proof_surround();
        div()
            .flex_1()
            .min_h(px(0.0))
            .relative()
            .p(px(t.spacing.small))
            .when_some(surround, |e, colour| e.bg(colour))
            .child(self.viewport.clone())
            .children(crop_overlay)
            .children(target_overlay)
            .children(guided_overlay)
            // The picker's cursor. Nothing here takes the pointer: the viewport under
            // it still hears every move and press, and the wheel still zooms.
            .when(picking, |e| e.child(div().absolute().inset_0().cursor(gpui_pre::CursorStyle::Crosshair)))
            // The RGB values under the pointer show beneath the histogram.
            .on_mouse_move(cx.listener(|this, e: &gpui_pre::MouseMoveEvent, _, cx| {
                this.loupe_hover(Some(e.position), cx)
            }))
            .id("loupe-area")
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered {
                    this.loupe_hover(None, cx);
                }
            }))
            // A click (not a drag) toggles between Fit and the last zoom ratio there.
            .on_mouse_down(
                gpui_pre::MouseButton::Left,
                cx.listener(|this, e: &gpui_pre::MouseDownEvent, _, _| {
                    // With the white balance picker a click picks; it doesn't zoom.
                    this.loupe_press = (!this.picker.on && !this.masking.on).then_some(e.position);
                }),
            )
            .on_mouse_up(
                gpui_pre::MouseButton::Left,
                cx.listener(|this, e: &gpui_pre::MouseUpEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    let Some(start) = this.loupe_press.take() else { return };
                    let moved = f32::from(e.position.x - start.x).abs() + f32::from(e.position.y - start.y).abs();
                    if moved <= 4.0 {
                        this.toggle_develop_zoom(Some(e.position), cx);
                    }
                }),
            )
            .when(self.before, |e| {
                e.child(
                    div()
                        .absolute()
                        .top(px(44.0))
                        .left(px(20.0))
                        .h(px(20.0))
                        .px(px(t.spacing.small))
                        .flex()
                        .items_center()
                        .rounded(px(t.radii.small))
                        .bg(rgba(0x0a0a0a, 0.75))
                        .text_size(px(t.typography.caption))
                        .font_weight(FontWeight::MEDIUM)
                        .child("Before"),
                )
            })
            .when_some(error, |e, message| {
                e.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(px(t.spacing.xxlarge))
                        .text_color(p.text_muted)
                        .child(message),
                )
            })
            .when(loading, |e| {
                e.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.text_muted)
                        .child("Developing…"),
                )
            })
            .children(proof_note)
            .children(active_caption)
    }

    // ---------------------------------------------------------------- right panel

    fn render_develop_right(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let several = self.selected_photos().len() > 1;
        let auto_sync = self.auto_sync;
        let p = palette(cx);
        let t = theme(cx);
        let exif = self.photo().exif.clone();
        let exif_row: Vec<String> = [exif.iso, exif.focal, exif.aperture, exif.shutter]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
        let exif_row = if exif_row.is_empty() { vec![exif.dimensions] } else { exif_row };
        let tools = [
            (Icon::Crop, "Crop", "R"),
            (Icon::Spot, "Spot removal", "Q"),
            (Icon::Mask, "Masking", "Shift+W"),
            (Icon::Eye, "Red eye", ""),
        ];

        let basic_open = self.basic_open;
        let basic = self.render_basic(cx);
        let tone_curve = self.render_tone_curve(cx);
        let color_mixer = self.render_color_mixer(cx);
        let color_grading = self.render_color_grading(cx);
        let detail = self.render_detail(cx);
        let lens = self.render_lens(cx);
        let transform = self.render_transform(cx);
        let effects = self.render_effects(cx);
        let calibration = self.render_calibration(cx);
        let profile_browser = self.render_profile_browser(cx);
        let proof_panel = self.render_proof_panel(cx);
        let mask_panel = self.render_mask_panel(cx);
        div()
            .w(px(RIGHT_WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .bg(p.surface)
            .border_l_1()
            .border_color(p.border)
            .child(
                div()
                    .id("develop-panels")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(t.spacing.small))
                            .p(px(t.spacing.medium))
                            .border_b_1()
                            .border_color(p.border)
                            .child(section_title("Histogram", cx).child(Tooltip::new(
                                "Drag a region to adjust it. J shows clipping in the photo.",
                                div().id("histogram-hint").text_size(px(t.typography.caption)).text_color(p.text_muted).child(
                                    if self.clip_overlay.any() { "Clipping shown" } else { "" },
                                ),
                            ).id(ui::id("histogram-hint-tip"))))
                            .child(self.histogram_view.clone())
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .children(exif_row.into_iter().map(|s| numeric(s, cx))),
                            )
                            .child(self.render_source_status(cx)),
                    )
                    .children(proof_panel)
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .px(px(t.spacing.medium))
                            .py(px(t.spacing.small))
                            .border_b_1()
                            .border_color(p.border)
                            .children(tools.into_iter().map(|(glyph, name, key)| {
                                let masking = glyph == Icon::Mask;
                                let available = glyph == Icon::Crop || masking;
                                let active = if masking { self.masking.on } else { available && self.crop_tool.is_some() };
                                let tip = match (available, key.is_empty()) {
                                    (true, _) => format!("{name}  {key}"),
                                    (false, true) => format!("{name} isn't available yet"),
                                    (false, false) => format!("{name}  {key} · not available yet"),
                                };
                                Tooltip::new(
                                    tip,
                                    IconButton::new(name, icon(glyph, layout::ICON, p.text))
                                        .id(ui::id(&format!("tool-{name}")))
                                        .variant(if active { IconVariant::Secondary } else { IconVariant::Ghost })
                                        .size(IconSize::Small)
                                        .disabled(!available)
                                        .on_click(cx.listener(move |this, _, _, cx| if masking { this.toggle_masking(cx) } else { this.toggle_crop_tool(cx) })),
                                )
                                .id(ui::id(&format!("tool-{name}-tip")))
                            })),
                    )
                    .children(self.render_crop_panel(cx))
                    .children(mask_panel)
                    .children(profile_browser)
                    .child(
                        div()
                            .border_b_1()
                            .border_color(p.border)
                            .child(panel_trigger("basic", "Basic", basic_open, cx).on_toggle(toggler(
                                cx,
                                |this, cx| {
                                    this.basic_open = !this.basic_open;
                                    cx.notify();
                                },
                            )))
                            .when(basic_open, |e| {
                                e.child(
                                    DisclosurePanel::new("basic-panel", "Basic")
                                        .px(px(t.spacing.medium))
                                        .child(basic),
                                )
                            }),
                    )
                    .child(tone_curve)
                    .child(color_mixer)
                    .child(color_grading)
                    .child(detail)
                    .child(lens)
                    .child(transform)
                    .child(effects)
                    .child(calibration),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(px(t.spacing.small))
                    .p(px(t.spacing.medium))
                    .border_t_1()
                    .border_color(p.border)
                    // With several photos selected, Lightroom's Previous becomes Sync.
                    .when(!several, |e| {
                        e.child(stretch(
                            Button::new("Previous")
                                .id(ui::id("previous-settings"))
                                .variant(ButtonVariant::Secondary)
                                .size(ButtonSize::Small)
                                .disabled(self.previous_selection.is_none())
                                .on_click(cx.listener(|this, _, _, cx| this.apply_previous(cx))),
                        ))
                    })
                    .when(several, |e| {
                        e.child(stretch(
                            Button::new(if auto_sync { "Auto Sync on" } else { "Sync…" })
                                .id(ui::id("sync-settings"))
                                .variant(if auto_sync { ButtonVariant::Default } else { ButtonVariant::Secondary })
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|this, e: &gpui_pre::ClickEvent, _, cx| {
                                    // ⌘-click switches Auto Sync, as in Lightroom.
                                    if e.modifiers().platform || this.auto_sync {
                                        this.toggle_auto_sync(cx);
                                    } else {
                                        this.open_sync_settings(cx);
                                    }
                                })),
                        ))
                    })
                    .child(stretch(
                        Button::new("Reset")
                            .id(ui::id("reset"))
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Small)
                            .leading(icon(Icon::Reset, layout::ICON_SMALL, p.text))
                            .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
                    )),
            )
    }

    fn render_basic(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let p = palette(cx);
        let profile = self.render_profile_row(cx);
        let picking = self.picker.on;
        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.xsmall))
            .child(profile)
            .child(
                labelled_row("Treatment", cx)
                    .child(div().flex_1().min_w(px(0.0)).child(self.treatment.clone())),
            )
            .child(
                labelled_row("White bal.", cx)
                    .h(px(t.controls.large))
                    .child(div().flex_1().min_w(px(0.0)).child(self.white_balance.clone()))
                    .child(div().debug_selector(|| "wb-picker".into()).child(Tooltip::new(
                        "White balance picker  W",
                        IconButton::new("White balance picker", icon(Icon::Pipette, layout::ICON, if picking { p.text } else { p.text_muted }))
                            .id(ui::id("wb-picker"))
                            .variant(if picking { IconVariant::Secondary } else { IconVariant::Ghost })
                            .size(IconSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_white_picker(cx))),
                    ).id(ui::id("wb-picker-tip")))),
            )
            .children(Param::WHITE_BALANCE.iter().map(|&param| self.slider_row(param, cx)).collect::<Vec<_>>())
            .child(
                div()
                    .mt(px(t.spacing.small))
                    .h(px(t.controls.small))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(group_label("Tone", cx))
                    .child(Tooltip::new(
                        "Auto tone  ⌘U",
                        Button::new("Auto")
                            .id(ui::id("auto-tone"))
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| this.auto_tone(cx))),
                    ).id(ui::id("auto-tone-tip"))),
            )
            .children(Param::TONE.iter().map(|&param| self.slider_row(param, cx)).collect::<Vec<_>>())
            .child(
                div()
                    .mt(px(t.spacing.small))
                    .h(px(layout::SECTION_TITLE))
                    .flex()
                    .items_center()
                    .child(group_label("Presence", cx)),
            )
            .children(Param::PRESENCE.iter().map(|&param| self.slider_row(param, cx)).collect::<Vec<_>>())
    }

    /// Label, mkit precision slider and value readout. Double-click the label (or the slider)
    /// to reset, as in the design.
    pub(crate) fn slider_row(&mut self, param: Param, cx: &mut Context<Self>) -> Div {
        self.slider_row_labelled(param, param.label(), cx)
    }

    /// [`Self::slider_row`] under another label, where the parameter's own would repeat.
    pub(crate) fn slider_row_labelled(&mut self, param: Param, label: &'static str, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        let value = self.photo().settings.get(param);
        let slider = self
            .sliders
            .iter()
            .find(|(p, _)| *p == param)
            .map(|(_, s)| s.clone())
            .expect("a slider per parameter");
        div()
            .h(px(t.controls.small))
            .flex()
            .items_center()
            .gap(px(t.spacing.small))
            .child(
                div()
                    .w(px(layout::LABEL))
                    .flex_none()
                    // "Smoothness" is a hair wider than the column: let it run into the gap.
                    .whitespace_nowrap()
                    .text_color(p.text_muted)
                    .child(label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            if e.click_count == 2 {
                                this.edit(cx, |photo| photo.set_param(param, param.default_value()));
                            }
                        }),
                    ),
            )
            .child(
                div().flex_1().min_w(px(0.0)).child(slider))
            .child(
                div()
                    .w(px(layout::VALUE_WIDTH))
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
                    .text_color(if value == param.default_value() { p.text_muted } else { p.text })
                    .child(self.photo().format(param, value)),
            )
    }

    // ---------------------------------------------------------------- filmstrip

    fn render_filmstrip(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let visible = self.visible_photos();
        let selected = self.selected;
        let photo_name = self.photo().name.clone();
        let source_name = self.catalog.source_name(&self.source);
        // A window of frames around the selection keeps the strip cheap in a large catalog.
        const SPAN: usize = 40;
        let at = visible.iter().position(|&id| id == selected).unwrap_or(0);
        let start = at.saturating_sub(SPAN / 2).min(visible.len().saturating_sub(SPAN));
        let window: Vec<usize> = visible.iter().skip(start).take(SPAN).copied().collect();
        let cells: Vec<_> = window
            .iter()
            .map(|&id| {
                let image = self.thumb(id, cx);
                let photo = self.catalog.photo(id);
                let edited = photo.is_edited();
                let copy_badge = crate::copies::copy_badge(photo, true);
                let (rejected, label) = (photo.rejected(), self.catalog.label_index(&photo.label));
                let is_active = id == selected;
                let is_selected = self.is_selected(id);
                div()
                    .id(("filmstrip", id))
                    .debug_selector(|| format!("filmstrip-{id}"))
                    .w(px(layout::FILMSTRIP_CELL.0))
                    .h(px(layout::FILMSTRIP_CELL.1))
                    .flex_none()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(t.radii.small))
                    .cursor_pointer()
                    .when(is_selected, |e| {
                        e.bg(p.muted).border_2().border_color(if is_active { p.text } else { p.text_muted })
                    })
                    .hover(move |s| s.bg(p.muted))
                    .child(
                        div()
                            .w(px(layout::FILMSTRIP_THUMB.0))
                            .h(px(layout::FILMSTRIP_THUMB.1))
                            .overflow_hidden()
                            .bg(p.elevated)
                            .when_some(image, |e, image| {
                                e.child(
                                    img(image)
                                        .size_full()
                                        .object_fit(ObjectFit::Cover)
                                        .when(rejected, |i| i.opacity(ui::REJECTED_OPACITY)),
                                )
                            }),
                    )
                    .when_some(label, |e, index| {
                        e.child(div().absolute().left(px(8.0)).bottom(px(7.0)).child(ui::label_dot(index, 6.0)))
                    })
                    .when_some(copy_badge, |e, badge| e.child(div().absolute().left(px(6.0)).top(px(5.0)).child(badge)))
                    .when(edited, |e| {
                        e.child(
                            div()
                                .absolute()
                                .right(px(8.0))
                                .bottom(px(7.0))
                                .size(px(5.0))
                                .rounded(px(t.radii.pill))
                                .bg(p.text)
                                .border_1()
                                .border_color(p.background),
                        )
                    })
                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        this.click_photo(id, e.modifiers(), cx)
                    }))
                    // Onto the reference pane, to pin it there.
                    .on_drag(self.dragged_from(id), |dragged, _, _, cx| cx.new(|_| dragged.label()))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            this.photo_context_menu(id, e.position, window, cx)
                        }),
                    )
            })
            .collect();
        let sep = || div().child("/");
        div()
            .h(px(layout::FILMSTRIP))
            .flex_none()
            .flex()
            .flex_col()
            .bg(p.surface)
            .border_t_1()
            .border_color(p.border)
            .child(
                div()
                    .h(px(layout::FILMSTRIP_BAR))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.small))
                    .px(px(t.spacing.large))
                    .text_size(px(t.typography.caption))
                    .text_color(p.text_muted)
                    .child(div().text_color(p.text).child(source_name))
                    .child(sep())
                    .child(format!("{} photos", visible.len()))
                    .child(sep())
                    .child(format!("{} selected", self.selected_photos().len()))
                    .child(sep())
                    .child(div().font_family(MONO).child(photo_name)),
            )
            .child(
                div()
                    .id("filmstrip")
                    .flex_1()
                    .flex()
                    .gap(px(t.spacing.xsmall))
                    .px(px(t.spacing.large))
                    .pb(px(t.spacing.small))
                    .overflow_x_scroll()
                    .children(cells),
            )
    }
}

/// Adapt a view callback to the trigger's `Fn(&mut Window, &mut App)` toggle handler.
pub(crate) fn toggler(
    cx: &Context<Laika>,
    f: impl Fn(&mut Laika, &mut Context<Laika>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let view = cx.entity().downgrade();
    move |_, cx| {
        view.update(cx, |this, cx| f(this, cx)).ok();
    }
}

pub(crate) fn panel_trigger(id: &str, label: &str, open: bool, cx: &App) -> DisclosureTrigger {
    let t = theme(cx);
    let p = palette(cx);
    DisclosureTrigger::new(id.to_string(), label.to_string())
        .expanded(open)
        .h(px(layout::PANEL_HEADER))
        .px(px(t.spacing.medium))
        .rounded(px(0.0))
        .bg(p.surface)
        .border_color(gpui_pre::transparent_black())
}

/// A row with the design's 84px label column.
pub(crate) fn labelled_row(label: &'static str, cx: &App) -> Div {
    let p = palette(cx);
    let t = theme(cx);
    div()
        .h(px(t.controls.medium))
        .flex()
        .items_center()
        .gap(px(t.spacing.small))
        .child(div().w(px(layout::LABEL)).flex_none().text_color(p.text_muted).child(label))
}

/// Let an mkit button fill its share of a row.
pub fn stretch(child: impl IntoElement) -> Div {
    div().flex_1().flex().flex_col().child(child)
}
