//! The Develop module: navigator, presets and history on the left, the loupe in the middle, and
//! the histogram and adjustment panels on the right, with the filmstrip underneath.

use gpui_pre::{
    App, ClickEvent, Context, Div, Entity, FontWeight, IntoElement, MouseButton, MouseDownEvent, ObjectFit, Window, canvas,
    div, img, point, prelude::*, px,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::disclosure::{DisclosurePanel, DisclosureTrigger};
use mkit::icon_button::{IconButton, Size as IconSize, Variant as IconVariant};
use mkit::precision_slider::PrecisionSlider;
use mkit::tooltip::Tooltip;

use crate::shortcuts::Command;
use crate::app::{Laika, Zoom, mono_value};
use crate::assets::Icon;
use crate::catalog::Flag;
use crate::imaging::Param;
use crate::imaging::retouch::Kind as RetouchKind;
use crate::ui::{
    self, MONO, group_label, icon, layout, numeric, palette, rgba, section_title, theme,
};

use crate::workspace::{Edge, Section, Side, workspace_header};
use crate::develop_help::{self as help, ACTIVATE, CHOOSE, ControlHelp, tip};

impl Laika {
    pub fn render_develop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        self.schedule_develop_hint(cx);
        let (left, right) = self.workspace_widths(window);
        let left_panel = (left > 0.0).then(|| self.render_develop_left(left, cx));
        let right_panel = (right > 0.0).then(|| self.render_develop_right(right, cx));
        let stage = self.render_loupe(cx);
        let filmstrip = self.render_workspace_filmstrip(window, cx);
        div()
            .flex_1().min_h(px(0.0)).flex().flex_col()
            .child(
                div().flex_1().min_h(px(0.0)).flex()
                    .children(left_panel)
                    .when(left > 0.0 && crate::workspace::SUPPORTED, |body| {
                        body.child(self.workspace_divider(Edge::Left, left, cx))
                    })
                    .child(stage)
                    .when(right > 0.0 && crate::workspace::SUPPORTED, |body| {
                        body.child(self.workspace_divider(Edge::Right, right, cx))
                    })
                    .children(right_panel),
            )
            .children(self.render_develop_hint(cx))
            .children(filmstrip)
    }

    // ---------------------------------------------------------------- left panel

    fn render_develop_left(&mut self, width: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let mut sections: Vec<_> = self.workspace.visible(Side::DevelopLeft).into_iter().map(|section| {
            match section {
                Section::Navigator => self.render_navigator(width, cx).into_any_element(),
                Section::Presets => self.render_presets(cx).into_any_element(),
                Section::Snapshots => self.render_snapshots(cx).into_any_element(),
                Section::History => self.render_history(cx).into_any_element(),
                _ => unreachable!(),
            }
        }).collect();
        if sections.is_empty() {
            sections.push(self.workspace_sections_button(Side::DevelopLeft, cx));
        }
        div()
            .id("develop-left")
            .debug_selector(|| "workspace-left".into())
            .w(px(width))
            .min_h(px(0.0))
            .overflow_hidden()
            .flex_none()
            .flex()
            .flex_col()
            .bg(p.surface)
            .border_r_1()
            .border_color(p.border)
            .child(div().flex_1().min_h(px(0.0)).flex().flex_col().children(sections))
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
                            .on_click(cx.listener(|this, _, _, cx| this.open_copy_dialog(cx)))
                            .help("copy-settings-help", "Copy settings", "Choose which current adjustments to copy.", Command::CopySettings.label(cx)),
                    ))
                    .child(stretch(
                        Button::new("Paste")
                            .id(ui::id("paste-settings"))
                            .variant(ButtonVariant::Secondary)
                            .size(ButtonSize::Small)
                            .disabled(self.clipboard.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.paste_settings(cx)))
                            .help("paste-settings-help", "Paste settings", "Apply the copied adjustments to this photo.", Command::PasteSettings.label(cx)),
                    )),
            )
    }

    fn render_navigator(&mut self, panel_width: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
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
            let description = match zoom {
                Zoom::Fit => "Show the entire photo inside the preview.",
                Zoom::Fill => "Fill the preview with the photo.",
                Zoom::Ratio(1) => "Show one source pixel per display pixel.",
                _ => "Show each source pixel at three times its actual size.",
            };
            help::on(div()
                .id(gpui_pre::ElementId::Name(format!("zoom-{}", zoom.label()).into()))
                .role(gpui_pre::accesskit::Role::Button)
                .aria_label(format!("Zoom {}", zoom.label()))
                .px(px(2.0))
                .rounded(px(t.radii.small))
                .cursor_pointer()
                .text_color(if selected { p.text } else { p.text_muted })
                .hover(move |s| s.text_color(p.text))
                .child(zoom.label())
                .on_click(cx.listener(move |this, _, _, cx| this.set_zoom(zoom, cx))), zoom.label(), description, "Click to zoom")
        };
        let options = vec![
            zoom_option(Zoom::Fit, cx),
            zoom_option(Zoom::Fill, cx),
            zoom_option(Zoom::Ratio(1), cx),
            zoom_option(Zoom::Ratio(3), cx),
        ];
        let (cw, ch) = self.loupe.content.get();
        // Fit the photo's own shape inside a square as wide as the panel.
        let side = (panel_width - 2.0 * t.spacing.medium).max(1.0);
        let fit = (side / cw).min(side.min(200.0) / ch);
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
                workspace_header(Side::DevelopLeft, Section::Navigator, section_title("Navigator", cx).child(
                    div()
                        .flex()
                        .gap(px(t.spacing.xsmall))
                        .text_size(px(t.typography.caption))
                        .font_weight(FontWeight::NORMAL)
                        .children(options),
                ), cx),
            )
            .child(
                div()
                    .relative()
                    .self_center()
                    .w(px(width))
                    .h(px(height))
                    .rounded(px(t.radii.small))
                    .overflow_hidden()
                    .bg(ui::PHOTO_SURROUND)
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
                    .map(|navigator| help::on(navigator, "Navigator", "Move the preview to the part of the photo you choose.", "Click or drag"))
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
                label.clone(),
                icon(
                    if filled { Icon::StarFilled } else { Icon::Star },
                    16.0,
                    if filled { p.text } else { p.disabled },
                ),
            )
            .id(ui::id(&format!("star-{n}")))
            .variant(IconVariant::Ghost)
            .size(IconSize::Small)
            .on_click(cx.listener(move |this, _, window, cx| this.cull(window, cx, |app, cx| app.set_rating(n, true, cx))))
            .help(&format!("rating-{n}-help"), &label, "Set this photo’s star rating.", n.to_string())
        });
        let stars: Vec<_> = stars.collect();
        let aid_bar = self.render_aid_bar(cx);
        div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .bg(p.background)
            .child(area)
            .children((!self.workspace.clear_view(self.module)).then(||
                div()
                    .min_h(ui::scaled(layout::TOOLBAR, cx))
                    .flex_none()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(t.spacing.xsmall))
                    .px(px(t.spacing.medium))
                    .py(px(t.spacing.xsmall))
                    .bg(p.surface)
                    .border_t_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(t.spacing.xsmall))
                            .child(Tooltip::new(
                                help::text("Loupe view", "Fit the active photo in the Develop preview.", ACTIVATE),
                                IconButton::new("Loupe view", icon(Icon::Loupe, layout::ICON, p.text))
                                    .id(ui::id("loupe-view"))
                                    .variant(IconVariant::Secondary)
                                    .size(IconSize::Small)
                                    .on_click(cx.listener(|this, _, _, cx| this.set_zoom(Zoom::Fit, cx))),
                            ).id(ui::id("loupe-view-tip")))
                            .child(div().debug_selector(|| "before-after".into()).child(Tooltip::new(
                                help::text("Before and After", "Compare the current edit with the saved Before view.", Command::ToggleBefore.label(cx)),
                                Button::new("Before / after")
                                    .id(ui::id("before-after"))
                                    .variant(if self.before { ButtonVariant::Secondary } else { ButtonVariant::Ghost })
                                    .size(ButtonSize::Small)
                                    .leading(icon(Icon::BeforeAfter, layout::ICON, p.text))
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_before(cx))),
                            ).id(ui::id("before-after-tip"))))
                            .when(crate::before_after::SUPPORTED, |e| e.child(
                                div().debug_selector(|| "before-after-options".into()).child(
                                    IconButton::new("Before and After options", icon(Icon::ChevronDown, layout::ICON, p.text))
                                        .id(ui::id("before-after-options"))
                                        .variant(IconVariant::Ghost)
                                        .size(IconSize::Small)
                                        .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                                            this.open_menu(crate::history::MenuTarget::BeforeAfter, event.position(), window, cx);
                                        }))
                            .help("before-after-options-help", "Before and After options", "Choose a comparison layout or copy settings between Before and After.", ACTIVATE),
                                )
                            ))
                            .child(view_toggles),
                    )
                    .child(aid_bar)
                    .children(picker_bar)
                    .when(!picking, |bar| {
                        bar.child(div().flex().items_center().gap(px(t.spacing.small))
                            .child(div().flex().children(stars))
                            .child(self.render_label_swatches(cx)))
                            .child(div().flex().items_center().child(
                                Button::new(if picked { "Picked" } else { "Pick" })
                                    .id(ui::id("pick"))
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::Small)
                                    .leading(icon(if picked { Icon::FlagFilled } else { Icon::Flag }, layout::ICON, p.text))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_flag(if picked { Flag::Unflagged } else { Flag::Picked }, cx)
                                    })).help("pick-help", "Pick flag", "Mark the photo as a pick or clear its pick flag.", Command::TogglePick.label(cx)),
                            )
                            .child(
                                Button::new(if rejected { "Rejected" } else { "Reject" })
                                    .id(ui::id("reject"))
                                    .variant(if rejected { ButtonVariant::Secondary } else { ButtonVariant::Ghost })
                                    .size(ButtonSize::Small)
                                    .leading(icon(Icon::FlagRejected, layout::ICON, p.text))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_flag(if rejected { Flag::Unflagged } else { Flag::Rejected }, cx)
                                    })).help("reject-help", "Reject flag", "Mark the photo as rejected or clear its reject flag.", Command::Reject.label(cx)),
                            ))
                    })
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
            ))
    }

    /// The photo itself: the viewport, with the tools' overlays and the notes over it.
    pub(crate) fn render_loupe_area(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let crop_overlay = self.render_crop_overlay(cx);
        // The picker and the masking tool both work on the photo with a crosshair.
        let picking = self.picker.on || self.masking.on || self.annotate_panel.is_some();
        let target_overlay = self.render_target_overlay(cx);
        let guided_overlay = self.render_guided_overlay(cx);
        let retouch_overlay = self.render_retouch_overlay(cx);
        let proof_note = self.render_proof_note(cx);
        let active_caption = self.render_active_caption(cx);
        let comparison = self.loupe.comparison.get().map(|_| self.comparison_overlay.clone());
        let t = theme(cx);
        let loading = self.loupe.image.borrow().is_none() && self.preview_error.is_none();
        let error = self.preview_error.clone();
        let ordinary = self.prefs.value(&crate::settings::DEVELOP_SURROUND);
        let proof = self.proof_surround();
        let base = Some(ordinary.color().into());
        let changed = self.loupe.paper.replace(proof) != proof;
        if (self.loupe.develop_surround.replace(base) != base) || changed {
            self.viewport.update(cx, |_, cx| cx.notify());
        }
        let surround = proof.unwrap_or_else(|| ordinary.color().into());
        let surround_text = ui::surround_ink(surround.into());
        let name = if self.proof.on { self.prefs.value(&crate::settings::PROOF_SURROUND).id() } else { ordinary.id() };
        let view = if self.proof.on { "proof" } else { "develop" };
        div()
            .flex_1()
            .min_h(px(0.0))
            .relative()
            .p(px(t.spacing.small))
            .bg(surround)
            .debug_selector(move || format!("{view}-surround-{name}"))
            .child(self.viewport.clone())
            .children(crop_overlay)
            .children(target_overlay)
            .children(guided_overlay)
            .children(retouch_overlay)
            // The picker's cursor. Nothing here takes the pointer: the viewport under
            // it still hears every move and press, and the wheel still zooms.
            .when(picking, |e| e.child(div().absolute().inset_0().cursor(gpui_pre::CursorStyle::Crosshair)))
            // The RGB values under the pointer show beneath the histogram.
            .on_mouse_move(cx.listener(|this, e: &gpui_pre::MouseMoveEvent, _, cx| {
                if this.comparison_grab.is_none() {
                    this.loupe_hover(Some(e.position), cx);
                }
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
                    this.loupe_press = (!this.picker.on && !this.masking.on && this.retouch.mode().is_none() && this.annotate_panel.is_none()).then_some(e.position);
                }),
            )
            .on_mouse_up(
                gpui_pre::MouseButton::Left,
                cx.listener(|this, e: &gpui_pre::MouseUpEvent, window, cx| {
                    if this.comparison_grab.is_some() {
                        this.finish_comparison_drag(cx);
                        cx.stop_propagation();
                        return;
                    }
                    window.focus(&this.focus, cx);
                    let Some(start) = this.loupe_press.take() else { return };
                    let moved = f32::from(e.position.x - start.x).abs() + f32::from(e.position.y - start.y).abs();
                    if moved <= 4.0 {
                        this.toggle_develop_zoom(Some(e.position), cx);
                    }
                }),
            )
            .when(self.loupe.show_before.get(), |e| {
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
                        .text_color(ui::PHOTO_TEXT)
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
                        .text_color(surround_text)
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
                        .text_color(surround_text)
                        .child("Developing…"),
                )
            })
            .children(proof_note)
            .children(active_caption)
            .children(comparison)
    }

    // ---------------------------------------------------------------- right panel

    fn render_develop_right(&mut self, width: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let several = self.selected_count() > 1;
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
            (Icon::Crop, "Crop", Command::ToggleCropTool),
            (Icon::Spot, "Spot removal", Command::ToggleSpotRemoval),
            (Icon::Eraser, "Remove", Command::ToggleRemove),
            (Icon::Mask, "Masking", Command::ToggleMasking),
            (Icon::Eye, "Red eye", Command::ToggleEyeCorrection),
            (Icon::Annotate, "Annotate", Command::ToggleAnnotate),
        ];

        let mut sections = self.workspace.visible(Side::DevelopRight).into_iter().peekable();
        let top_quick = (sections.peek() == Some(&Section::Quick)).then(|| {
            sections.next();
            self.render_quick(cx)
        });
        // Keep the controls for an active tool above Quick, including Crop opened from Quick.
        let tool_active = self.crop_tool.is_some() || self.masking.on || self.retouch.mode().is_some()
            || self.look.browsing || self.proof.on || self.annotate_panel.is_some();
        let (leading_quick, tool_quick) = if tool_active { (None, top_quick) } else { (top_quick, None) };
        let top_histogram = (sections.peek() == Some(&Section::Histogram)).then(|| {
            sections.next();
            self.render_develop_histogram(&exif_row, cx)
        });
        let mut adjustments: Vec<_> = sections.map(|section| match section {
            Section::Quick => self.render_quick(cx).into_any_element(),
            Section::Histogram => self.render_develop_histogram(&exif_row, cx).into_any_element(),
            Section::Basic => self.render_basic_section(cx).into_any_element(),
            Section::ToneCurve => self.render_tone_curve(cx).into_any_element(),
            Section::ColorMixer => self.render_color_mixer(cx).into_any_element(),
            Section::ColorGrading => self.render_color_grading(cx).into_any_element(),
            Section::Detail => self.render_detail(cx).into_any_element(),
            Section::Lens => self.render_lens(cx).into_any_element(),
            Section::Transform => self.render_transform(cx).into_any_element(),
            Section::Effects => self.render_effects(cx).into_any_element(),
            Section::Calibration => self.render_calibration(cx).into_any_element(),
            _ => unreachable!(),
        }).collect();
        if top_histogram.is_none() && leading_quick.is_none() && tool_quick.is_none() && adjustments.is_empty() {
            adjustments.push(self.workspace_sections_button(Side::DevelopRight, cx));
        }
        let profile_browser = self.render_profile_browser(cx);
        let proof_panel = self.render_proof_panel(cx);
        let mask_panel = self.render_mask_panel(cx);
        div()
            .id("develop-right")
            .debug_selector(|| "workspace-right".into())
            .w(px(width))
            .min_h(px(0.0))
            .flex_none()
            .flex()
            .flex_col()
            .bg(p.surface)
            .border_l_1()
            .border_color(p.border)
            .child(
                div()
                    .id("develop-panels")
                    .debug_selector(|| "develop-panels".into())
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .children(leading_quick)
                    .children(top_histogram)
                    .children(proof_panel)
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .px(px(t.spacing.medium))
                            .py(px(t.spacing.small))
                            .border_b_1()
                            .border_color(p.border)
                            .children(tools.into_iter().filter(|(_, _, command)| command.available()).map(|(glyph, name, command)| {
                                let (active, description) = match command {
                                    Command::ToggleCropTool => (self.crop_tool.is_some(), "Crop the photo or straighten its horizon."),
                                    Command::ToggleMasking => (self.masking.on, "Adjust just the part of the photo covered by a mask."),
                                    Command::ToggleSpotRemoval => (self.retouch.mode().is_some_and(|kind| kind.uses_source()), "Heal or clone dust and blemishes from a nearby area."),
                                    Command::ToggleRemove => (self.retouch.mode() == Some(RetouchKind::Remove), "Paint over an object to fill the area from nearby pixels."),
                                    Command::ToggleEyeCorrection => (self.retouch.mode().is_some_and(|kind| kind.is_eye()), "Correct flash reflections in a person’s or pet’s eyes."),
                                    Command::ToggleAnnotate => (self.annotate_panel.is_some(), "Add text, shapes and images to the photo."),
                                    _ => unreachable!("the Develop tool strip only contains tool commands"),
                                };
                                let tip = help::text(name, description, command.label(cx));
                                Tooltip::new(
                                    tip,
                                    IconButton::new(name, icon(glyph, layout::ICON, p.text))
                                        .id(ui::id(&format!("tool-{name}")))
                                        .variant(if active { IconVariant::Secondary } else { IconVariant::Ghost })
                                        .size(IconSize::Small)
                                        .on_click(cx.listener(move |this, _, _, cx| match command {
                                            Command::ToggleCropTool => this.toggle_crop_tool(cx),
                                            Command::ToggleMasking => this.toggle_masking(cx),
                                            Command::ToggleSpotRemoval => this.toggle_retouch(RetouchKind::Heal, cx),
                                            Command::ToggleRemove => this.toggle_retouch(RetouchKind::Remove, cx),
                                            Command::ToggleEyeCorrection => this.toggle_retouch(RetouchKind::RedEye, cx),
                                            Command::ToggleAnnotate => this.toggle_annotate(cx),
                                            _ => unreachable!("the Develop tool strip only contains tool commands"),
                                        })),
                                )
                                .id(ui::id(&format!("tool-{name}-tip")))
                            })),
                    )
                    .children(self.render_crop_panel(cx))
                    .children(self.render_retouch_panel(cx))
                    .children(mask_panel)
                    .children(self.annotate_panel.clone())
                    .children(profile_browser)
                    .children(tool_quick)
                    .children(adjustments),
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
                                .disabled(self.previous_photo_id().is_none())
                                .on_click(cx.listener(|this, _, _, cx| this.apply_previous(cx)))
                                .help("previous-settings-help", "Previous settings", "Apply the adjustments from the previous photo.", Command::PasteFromPrevious.label(cx)),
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
                                    if e.modifiers().secondary() || this.auto_sync {
                                        this.toggle_auto_sync(cx);
                                    } else {
                                        this.open_sync_settings(cx);
                                    }
                                }))
                            .help("sync-settings-help", "Sync settings", "Copy the chosen adjustments to the selected photos.", help::sync_binding(cx)),
                        ))
                    })
                    .child(stretch(
                        Button::new("Reset")
                            .id(ui::id("reset"))
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Small)
                            .leading(icon(Icon::Reset, layout::ICON_SMALL, p.text))
                            .on_click(cx.listener(|this, _, _, cx| this.reset(cx)))
                            .help("reset-help", "Reset Develop settings", "Return this photo’s adjustments to their defaults.", Command::ResetSettings.label(cx)),
                    )),
            )
    }

    fn render_develop_histogram(&mut self, exif: &[String], cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        let clipping = Command::ToggleClipping.label(cx);
        let help = if self.scope_view() == crate::view_aids::Scope::Histogram {
            format!("Drag a region to adjust it. {clipping} shows clipping in the photo.")
        } else {
            format!("{clipping} shows clipping in the photo.")
        };
        let title = div().flex().items_center().h(ui::scaled(layout::SECTION_TITLE, cx)).gap(px(t.spacing.small))
            .child(self.render_scope_choice(cx)).child(Tooltip::new(
            help,
            div().id("histogram-hint").text_size(px(t.typography.caption)).text_color(p.text_muted)
                .child(if self.clip_overlay.any() { "Clipping shown" } else { "" }),
        ).id(ui::id("histogram-hint-tip")));
        div().flex().flex_col().gap(px(t.spacing.small)).p(px(t.spacing.medium))
            .border_b_1().border_color(p.border)
            .child(workspace_header(Side::DevelopRight, Section::Histogram, title, cx))
            .child(self.render_scope(cx))
            .child(self.render_hdr_preview(cx))
            .child(div().flex().justify_between().children(exif.iter().map(|s| numeric(s.clone(), cx))))
            .child(self.render_source_status(cx))
    }

    fn render_basic_section(&mut self, cx: &mut Context<Self>) -> Div {
        let section = Section::Basic;
        let open = self.basic_open;
        let trigger = panel_trigger(section.id(), section.title(), open, cx)
            .on_toggle(toggler(cx, move |app, cx| app.toggle_adjustment(section, cx)));
        div().border_b_1().border_color(palette(cx).border)
            .child(adjustment_header(section, trigger, cx))
            .when(open, |panel| panel.child(
                DisclosurePanel::new("basic-panel", "Basic").px(px(theme(cx).spacing.medium))
                    .child(self.render_basic(cx)),
            ))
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
            .child(self.render_negative(cx))
            .child(
                labelled_row("Treatment", cx)
                    .child(div().flex_1().min_w(px(0.0)).child(self.treatment.clone().help("tip-treatment", "Treatment", crate::strings::text(cx, "Choose color or black-and-white rendering."), CHOOSE))),
            )
            .child(
                labelled_row("White bal.", cx)
                    .h(px(t.controls.large))
                    .child(div().flex_1().min_w(px(0.0)).child(self.white_balance.clone().help("tip-white-balance", "White balance", "Choose a white balance or use the value recorded by the camera.", CHOOSE)))
                    .child(div().debug_selector(|| "wb-picker".into()).child(Tooltip::new(
                        help::text("White balance picker", crate::strings::text(cx, "Sample a neutral area to correct the photo’s color cast."), Command::ToggleWhitePicker.label(cx)),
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
                        help::text("Auto tone", "Set a starting exposure and contrast from the photo.", Command::AutoTone.label(cx)),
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
                    .h(ui::scaled(layout::SECTION_TITLE, cx))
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
        let slider = self
            .sliders
            .iter()
            .find(|(p, _)| *p == param)
            .map(|(_, s)| s.clone())
            .expect("a slider per parameter");
        self.render_param_slider(param, label, slider, cx)
    }

    pub(crate) fn develop_slider(&self, slider: Entity<PrecisionSlider>, cx: &mut Context<Self>) -> Entity<PrecisionSlider> {
        use crate::{develop_defaults::FineDrag, settings::{SLIDER_DOUBLE_RESET, SLIDER_FINE, SLIDER_WHEEL}};
        use mkit::precision_slider::{FineModifier, PointerSettings};
        let pointer = PointerSettings {
            wheel: self.prefs.value(&SLIDER_WHEEL),
            fine: match self.prefs.value(&SLIDER_FINE) {
                FineDrag::Shift => FineModifier::Shift,
                FineDrag::Alt => FineModifier::Alt,
                FineDrag::Control => FineModifier::Control,
                FineDrag::Primary => FineModifier::Primary,
                FineDrag::Disabled => FineModifier::Disabled,
            },
            double_click_reset: self.prefs.value(&SLIDER_DOUBLE_RESET),
        };
        slider.update(cx, |slider, cx| slider.set_pointer_settings(pointer, cx));
        slider
    }

    pub(crate) fn render_param_slider(&self, param: Param, label: &'static str, slider: Entity<PrecisionSlider>, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        let value = self.photo().settings.get(param);
        let slider = self.develop_slider(slider, cx);
        div()
            .h(px(t.controls.small))
            .flex()
            .items_center()
            .gap(px(t.spacing.small))
            .child(
                div()
                    .w(ui::scaled(layout::LABEL, cx))
                    .flex_none()
                    // "Smoothness" is a hair wider than the column: let it run into the gap.
                    .whitespace_nowrap()
                    .text_color(p.text_muted)
                    .child(label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            if e.click_count == 2 && this.prefs.value(&crate::settings::SLIDER_DOUBLE_RESET) {
                                this.edit(cx, |photo| photo.set_param(param, param.default_value()));
                            }
                        }),
                    ),
            )
            .child(
                div().flex_1().min_w(px(0.0))
                    .debug_selector(move || format!("develop-slider-{}", param.key()))
                    .child(help::slider_tip(param, param.label(), slider)))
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
                    .text_color(if value == param.default_value() { p.text_muted } else { p.text })
                    .child(self.photo().format(param, value)),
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
    DisclosureTrigger::new(id.to_string(), crate::strings::text(cx, label).to_string())
        .expanded(open)
        .h(ui::scaled(layout::PANEL_HEADER, cx))
        .px(px(t.spacing.medium))
        .rounded(px(0.0))
        .bg(p.surface)
        .border_color(gpui_pre::transparent_black())
}

pub(crate) fn adjustment_header(
    section: Section, trigger: DisclosureTrigger, cx: &mut Context<Laika>,
) -> gpui_pre::Stateful<Div> {
    workspace_header(Side::DevelopRight, section,
        tip(&format!("open-{}-help", section.id()), crate::strings::text(cx, section.title()), "Expand or collapse this panel.", ACTIVATE, trigger), cx)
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
        .child(div().w(ui::scaled(layout::LABEL, cx)).flex_none().text_color(p.text_muted).child(label))
}

/// Let an mkit button fill its share of a row.
pub fn stretch(child: impl IntoElement) -> Div {
    div().flex_1().flex().flex_col().child(child)
}
