//! Develop tools for object removal, spot repair, cloning and eye correction.

use gpui_pre::{
    Context, CursorStyle, Div, Entity, PathBuilder, Pixels, Point, Subscription, Window, canvas,
    div, point, prelude::*, px,
};
use mkit::{
    button::{Button, Size, Variant},
    precision_slider::{ChangeRequested, PrecisionSlider},
    viewport::{PointerInput, PointerPhase},
};

use crate::{
    app::{Laika, Module},
    develop_help::{ACTIVATE, ControlHelp},
    imaging::retouch::{self, Fill, Item, Kind, Retouches},
    masking::Space,
    settings::{REMOVE_FILL, REMOVE_SOURCE_OVERLAY},
    shortcuts::Command,
    ui::{id, palette, section_title, theme},
};

pub(crate) const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));

#[derive(Clone, Copy)]
enum Control {
    Size,
    Feather,
    Opacity,
    Darken,
    Sensitivity,
}

impl Control {
    const ALL: [Self; 5] = [
        Self::Size,
        Self::Feather,
        Self::Opacity,
        Self::Darken,
        Self::Sensitivity,
    ];

    fn spec(self) -> (&'static str, &'static str, f64, f64, f64, f64) {
        match self {
            Self::Size => (
                "Size",
                "Set the diameter as a percentage of the photo’s short edge.",
                3.0,
                0.2,
                44.0,
                0.1,
            ),
            Self::Feather => (
                "Feather",
                "Soften the edge of the repair.",
                35.0,
                0.0,
                100.0,
                1.0,
            ),
            Self::Opacity => (
                "Opacity",
                "Blend the repair with the original pixels.",
                100.0,
                0.0,
                100.0,
                1.0,
            ),
            Self::Darken => (
                "Darken",
                "Reduce brightness in the affected pupil.",
                55.0,
                0.0,
                100.0,
                1.0,
            ),
            Self::Sensitivity => (
                "Sensitivity",
                "Reveal fainter spots in the contrast preview.",
                70.0,
                0.0,
                100.0,
                1.0,
            ),
        }
    }
}

enum Gesture {
    New(Item),
    Source { index: usize, item: Item },
}

impl Gesture {
    fn item(&self) -> &Item {
        match self {
            Self::New(item) | Self::Source { item, .. } => item,
        }
    }
}

pub(crate) struct Tool {
    mode: Option<Kind>,
    active: Option<usize>,
    gesture: Option<Gesture>,
    cursor: Option<[f32; 2]>,
    controls: [Entity<PrecisionSlider>; 5],
    pub(crate) spots: Option<u8>,
}

impl Tool {
    pub(crate) fn mode(&self) -> Option<Kind> {
        self.mode
    }

    pub(crate) fn clear_selection(&mut self) {
        self.active = None;
        self.gesture = None;
        self.cursor = None;
    }

    pub(crate) fn reset(&mut self) {
        self.mode = None;
        self.spots = None;
        self.clear_selection();
    }

    fn value(&self, control: Control, cx: &gpui_pre::App) -> f32 {
        self.controls[control as usize].read(cx).value() as f32
    }
}

pub(crate) fn new_tool(cx: &mut Context<Laika>) -> (Tool, Vec<Subscription>) {
    let controls = Control::ALL.map(|control| {
        let (label, _, value, min, max, step) = control.spec();
        cx.new(|_| PrecisionSlider::controlled(label, value, min, max, step).reset_value(value))
    });
    let subscriptions = Control::ALL
        .iter()
        .zip(&controls)
        .map(|(&control, slider)| {
            cx.subscribe(slider, move |this, slider, change: &ChangeRequested, cx| {
                slider.update(cx, |slider, cx| slider.set_value(change.0, cx));
                this.change_retouch_control(control, change.0 as f32, cx);
            })
        })
        .collect();
    (
        Tool {
            mode: None,
            active: None,
            gesture: None,
            cursor: None,
            controls,
            spots: None,
        },
        subscriptions,
    )
}

impl Laika {
    pub(crate) fn toggle_retouch(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.close_annotate(cx);
        if !SUPPORTED || !self.has_photos() || self.photo().exif.video.is_some() {
            return;
        }
        if self.retouch.mode().is_some_and(|current| {
            current == kind
                || (current.uses_source() && kind.uses_source())
                || (current.is_eye() && kind.is_eye())
        }) {
            self.close_retouch(cx);
            return;
        }
        self.set_module(Module::Develop, cx);
        self.close_crop_tool(true, cx);
        self.close_masking(cx);
        self.close_white_picker(cx);
        self.close_comparison(cx);
        if self.reference.on {
            self.toggle_reference_view(cx);
        }
        self.cancel_film_picker(cx);
        self.target = None;
        self.lens_panel.guided = false;
        self.set_mask_preview(false, cx);
        self.retouch.mode = Some(kind);
        self.retouch.clear_selection();
        if !kind.uses_source() && self.retouch.spots.take().is_some() {
            self.request_develop(cx);
        }
        cx.notify();
    }

    pub(crate) fn close_retouch(&mut self, cx: &mut Context<Self>) {
        if self.retouch.mode.take().is_some() {
            self.retouch.clear_selection();
            if self.retouch.spots.take().is_some() {
                self.request_develop(cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn cancel_retouch(&mut self, cx: &mut Context<Self>) {
        if self.retouch.gesture.take().is_some() {
            cx.notify();
        } else {
            self.close_retouch(cx);
        }
    }

    pub(crate) fn toggle_visualize_spots(&mut self, cx: &mut Context<Self>) {
        if self.module != Module::Develop || !SUPPORTED || !self.has_photos() {
            cx.propagate();
            return;
        }
        if self.retouch.mode().is_none_or(|kind| !kind.uses_source()) {
            self.toggle_retouch(Kind::Heal, cx);
        }
        if self.retouch.spots.take().is_none() {
            self.retouch.spots = Some(self.retouch.value(Control::Sensitivity, cx) as u8);
        }
        self.request_develop(cx);
        cx.notify();
    }

    fn select_retouch_item(&mut self, index: usize, item: &Item, cx: &mut Context<Self>) {
        self.retouch.active = Some(index);
        self.retouch.mode = Some(item.kind);
        if !item.kind.uses_source() && self.retouch.spots.take().is_some() {
            self.request_develop(cx);
        }
        self.sync_retouch_controls(cx);
        cx.notify();
    }

    pub(crate) fn sync_retouch_controls(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.retouch.active else {
            return;
        };
        let items = self
            .has_photos()
            .then(|| self.photo().settings.retouches.get());
        let Some(item) = items.as_deref().and_then(|items| items.get(index)) else {
            self.retouch.active = None;
            return;
        };
        for (control, value) in [
            (Control::Size, item.radius * 200.0),
            (Control::Feather, item.feather * 100.0),
            (Control::Opacity, item.opacity * 100.0),
            (Control::Darken, item.darken * 100.0),
        ] {
            let slider = &self.retouch.controls[control as usize];
            if (slider.read(cx).value() - f64::from(value)).abs() > control.spec().5 * 0.51 {
                slider.update(cx, |slider, cx| slider.set_value(f64::from(value), cx));
            }
        }
    }

    fn change_retouch_control(&mut self, control: Control, value: f32, cx: &mut Context<Self>) {
        if matches!(control, Control::Sensitivity) {
            if let Some(sensitivity) = self.retouch.spots.as_mut() {
                *sensitivity = value as u8;
                self.request_develop(cx);
            }
            return;
        }
        let Some(index) = self.retouch.active else {
            return;
        };
        let mut items = self.photo().settings.retouches.get().to_vec();
        let Some(item) = items.get_mut(index) else {
            return;
        };
        match control {
            Control::Size => item.radius = value / 200.0,
            Control::Feather => item.feather = value / 100.0,
            Control::Opacity => item.opacity = value / 100.0,
            Control::Darken => item.darken = value / 100.0,
            Control::Sensitivity => unreachable!(),
        }
        let label = item.kind.label();
        self.commit_retouches(
            items,
            format!("retouch-{index}-{}", control.spec().0),
            label,
            control.spec().0,
            cx,
        );
    }

    fn commit_retouches(
        &mut self,
        items: Vec<Item>,
        key: String,
        label: &'static str,
        detail: &'static str,
        cx: &mut Context<Self>,
    ) {
        let set = Retouches::of(items);
        if self.photo().settings.retouches != set {
            self.edit(cx, |photo| {
                photo.settings.retouches = set;
                photo.record(key, label, detail);
            });
        }
    }

    fn remove_retouch(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.retouch.active.take() else {
            return;
        };
        let mut items = self.photo().settings.retouches.get().to_vec();
        if index < items.len() {
            let removed = items.remove(index);
            self.commit_retouches(
                items,
                format!("retouch-delete-{}", self.photo().history.len()),
                removed.kind.label(),
                "Delete",
                cx,
            );
        }
    }

    fn toggle_retouch_visibility(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.retouch.active else {
            return;
        };
        let mut items = self.photo().settings.retouches.get().to_vec();
        let Some(item) = items.get_mut(index) else {
            return;
        };
        item.enabled = !item.enabled;
        let (label, detail) = (
            item.kind.label(),
            if item.enabled { "Show" } else { "Hide" },
        );
        self.commit_retouches(
            items,
            format!("retouch-visibility-{}", self.photo().history.len()),
            label,
            detail,
            cx,
        );
    }

    fn change_remove_fill(&mut self, fill: Fill, cx: &mut Context<Self>) {
        let Some(index) = self.retouch.active else {
            return;
        };
        let mut items = self.photo().settings.retouches.get().to_vec();
        let Some(item) = items
            .get_mut(index)
            .filter(|item| item.kind == Kind::Remove)
        else {
            return;
        };
        item.fill = fill;
        self.commit_retouches(
            items,
            format!("remove-fill-{}", self.photo().history.len()),
            Kind::Remove.label(),
            fill.label(),
            cx,
        );
    }

    fn resample_retouch(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.retouch.active else {
            return;
        };
        let Some(prepared) = &self.preview.prepared else {
            return;
        };
        let mut items = self.photo().settings.retouches.get().to_vec();
        let Some(item) = items.get_mut(index).filter(|item| item.kind.uses_source()) else {
            return;
        };
        item.source = retouch::auto_source(&prepared.source, item.points[0], item.radius);
        let label = item.kind.label();
        self.commit_retouches(
            items,
            format!("retouch-source-{}", self.photo().history.len()),
            label,
            "Auto source",
            cx,
        );
    }

    pub(crate) fn retouch_pointer(&mut self, event: &PointerInput, cx: &mut Context<Self>) {
        let Some(kind) = self.retouch.mode() else {
            return;
        };
        if self.module != Module::Develop {
            return;
        }
        if event.phase == PointerPhase::Left {
            self.retouch.cursor = None;
            cx.notify();
            return;
        }
        let Some((bounds, space)) = self.loupe.bounds.get().zip(self.mask_space(cx)) else {
            return;
        };
        let screen = point(
            bounds.origin.x + px(event.local.x),
            bounds.origin.y + px(event.local.y),
        );
        let at = space.to_photo(screen);
        let inside = event.in_content && at.iter().all(|v| (0.0..=1.0).contains(v));
        let at = at.map(|v| v.clamp(0.0, 1.0));
        self.retouch.cursor = inside.then_some(at);
        match event.phase {
            PointerPhase::Pressed if inside => self.retouch_press(kind, at, screen, &space, cx),
            PointerPhase::Dragged => self.retouch_drag(at, space.aspect()),
            PointerPhase::Released => self.retouch_release(at, space.aspect(), cx),
            _ => {}
        }
        cx.notify();
    }

    fn retouch_press(
        &mut self,
        kind: Kind,
        at: [f32; 2],
        screen: Point<Pixels>,
        space: &Space,
        cx: &mut Context<Self>,
    ) {
        let items = self.photo().settings.retouches.get();
        let near = |point| {
            let hit = space.to_screen(point);
            f32::from(hit.x - screen.x).hypot(f32::from(hit.y - screen.y)) <= 7.0
        };
        if let Some(index) = self.retouch.active
            && let Some(item) = items.get(index)
            && kind.uses_source()
            && item.kind.uses_source()
            && near(item.source)
        {
            self.retouch.gesture = Some(Gesture::Source {
                index,
                item: item.clone(),
            });
            return;
        }
        if let Some((index, item)) = items
            .iter()
            .enumerate()
            .rev()
            .find(|(_, item)| visible_pin(kind, item.kind) && near(item.points[0]))
        {
            self.select_retouch_item(index, item, cx);
            return;
        }
        if items.len() == retouch::MAX_ITEMS {
            self.show_notice("Delete a retouch item before adding another.", cx);
            return;
        }
        let Some(prepared) = &self.preview.prepared else {
            return;
        };
        let radius = self.retouch.value(Control::Size, cx) / 200.0;
        let source = if kind.uses_source() {
            retouch::auto_source(&prepared.source, at, radius)
        } else {
            at
        };
        self.retouch.active = None;
        self.retouch.gesture = Some(Gesture::New(Item {
            kind,
            points: vec![at],
            source,
            radius,
            feather: self.retouch.value(Control::Feather, cx) / 100.0,
            opacity: self.retouch.value(Control::Opacity, cx) / 100.0,
            darken: self.retouch.value(Control::Darken, cx) / 100.0,
            enabled: true,
            fill: if kind == Kind::Remove {
                self.prefs.value(&REMOVE_FILL)
            } else {
                Fill::default()
            },
        }));
    }

    fn retouch_drag(&mut self, at: [f32; 2], aspect: f32) {
        match self.retouch.gesture.as_mut() {
            Some(Gesture::Source { item, .. }) => item.source = at,
            Some(Gesture::New(item)) if !item.kind.is_eye() => {
                let last = item.points.last().copied().unwrap_or(at);
                if item.points.len() < retouch::MAX_POINTS
                    && distance(last, at, aspect) > item.radius * 0.16
                {
                    item.points.push(at);
                }
            }
            Some(Gesture::New(item)) => {
                let radius = distance(item.points[0], at, aspect);
                if radius > retouch::MIN_RADIUS {
                    item.radius = radius.min(retouch::MAX_RADIUS);
                }
            }
            None => {}
        }
    }

    fn retouch_release(&mut self, at: [f32; 2], aspect: f32, cx: &mut Context<Self>) {
        self.retouch_drag(at, aspect);
        let Some(gesture) = self.retouch.gesture.take() else {
            return;
        };
        let mut items = self.photo().settings.retouches.get().to_vec();
        let (index, item, detail) = match gesture {
            Gesture::Source { index, item } if index < items.len() => {
                items[index] = item.clone();
                (index, item, "Move source")
            }
            Gesture::New(item) if items.len() < retouch::MAX_ITEMS => {
                let index = items.len();
                items.push(item.clone());
                (index, item, "Add")
            }
            _ => return,
        };
        self.commit_retouches(
            items,
            format!("retouch-{}", self.photo().history.len()),
            item.kind.label(),
            detail,
            cx,
        );
        self.select_retouch_item(index, &item, cx);
    }

    pub(crate) fn render_retouch_overlay(&self, cx: &Context<Self>) -> Option<Div> {
        let mode = self.retouch.mode()?;
        let space = self.mask_space(cx)?;
        let set = self.photo().settings.retouches;
        let items = set.get();
        let active = self.retouch.active;
        let draft = self
            .retouch
            .gesture
            .as_ref()
            .map(|gesture| gesture.item().clone());
        let cursor = self.retouch.cursor;
        let radius = self.retouch.value(Control::Size, cx) / 200.0;
        let source_offset = if mode == Kind::Remove && self.prefs.value(&REMOVE_SOURCE_OVERLAY) {
            active.and_then(|i| {
                items.get(i).filter(|item| item.enabled)?;
                let prepared = self.preview.prepared.as_ref()?;
                prepared
                    .remove_patches
                    .cached(set, i)?
                    .map(|patch| patch.offset)
            })
        } else {
            None
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, _| {
                            window.with_content_mask(
                                Some(gpui_pre::ContentMask { bounds }),
                                |window| {
                                    for (index, item) in items.iter().enumerate() {
                                        if !visible_pin(mode, item.kind)
                                            || (draft.is_some() && active == Some(index))
                                        {
                                            continue;
                                        }
                                        if active == Some(index) && item.kind != Kind::Remove {
                                            paint_item(window, &space, item);
                                        } else {
                                            let pin = space.to_screen(item.points[0]);
                                            let half_width =
                                                if active == Some(index) { 5.0 } else { 3.0 };
                                            let points = [
                                                point(pin.x - px(half_width), pin.y),
                                                point(pin.x + px(half_width), pin.y),
                                            ];
                                            trace(window, points, false);
                                            if active == Some(index)
                                                && let Some(offset) = source_offset
                                            {
                                                paint_stroke(window, &space, item, offset);
                                            }
                                        }
                                    }
                                    if let Some(item) = &draft {
                                        paint_item(window, &space, item);
                                    } else if let Some(at) = cursor {
                                        outline(window, &space, at, radius);
                                    }
                                },
                            );
                        },
                    )
                    .size_full(),
                )
                .cursor(CursorStyle::Crosshair),
        )
    }

    pub(crate) fn render_retouch_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        let mode = self.retouch.mode()?;
        let help = crate::develop_help::panel_help("retouch", "Retouch", cx);
        let p = palette(cx);
        let t = theme(cx);
        let tools: &[Kind] = match mode {
            Kind::Heal | Kind::Clone => &[Kind::Heal, Kind::Clone],
            Kind::RedEye | Kind::PetEye => &[Kind::RedEye, Kind::PetEye],
            Kind::Remove => &[],
        };
        let sliders = self
            .retouch
            .controls
            .clone()
            .map(|slider| self.develop_slider(slider, cx));
        let row = |control: Control| {
            let (label, description, ..) = control.spec();
            let slider = sliders[control as usize].clone();
            div()
                .flex()
                .items_center()
                .gap(px(t.spacing.small))
                .child(div().w(px(70.0)).flex_none().child(label))
                .child(div().flex_1().min_w_0().child(slider.help(
                    &format!("retouch-{}", control as usize),
                    label,
                    description,
                    "Drag or use the arrow keys",
                )))
        };
        let set = self.photo().settings.retouches;
        let items = set.get();
        let selected = self.retouch.active.and_then(|i| items.get(i));
        let no_patch = selected
            .is_some_and(|item| item.kind == Kind::Remove && item.enabled && item.opacity > 0.0)
            && self
                .retouch
                .active
                .zip(self.preview.prepared.as_ref())
                .is_some_and(|(i, prepared)| {
                    matches!(prepared.remove_patches.cached(set, i), Some(None))
                });
        let button = |label, active| {
            Button::new(label)
                .id(id(label))
                .size(Size::Small)
                .variant(if active {
                    Variant::Secondary
                } else {
                    Variant::Ghost
                })
        };
        Some(
            div()
                .debug_selector(|| "retouch-panel".into())
                .p(px(t.spacing.medium))
                .border_b_1()
                .border_color(p.border)
                .flex()
                .flex_col()
                .gap(px(t.spacing.small))
                .child(
                    section_title(
                        match mode {
                            Kind::Heal | Kind::Clone => "Spot Removal",
                            Kind::RedEye | Kind::PetEye => "Eye Correction",
                            Kind::Remove => "Remove",
                        },
                        cx,
                    )
                    .child(help),
                )
                .when(!tools.is_empty(), |panel| {
                    panel.child(div().flex().gap(px(t.spacing.xsmall)).children(
                        tools.iter().copied().map(|kind| {
                            button(kind.label(), kind == mode).on_click(cx.listener(
                                move |app, _, _, cx| {
                                    if app.retouch.mode != Some(kind) {
                                        app.retouch.mode = Some(kind);
                                        app.retouch.clear_selection();
                                        cx.notify();
                                    }
                                },
                            ))
                        }),
                    ))
                })
                .child(row(Control::Size))
                .child(row(Control::Feather))
                .child(row(Control::Opacity))
                .when(mode.is_eye(), |panel| panel.child(row(Control::Darken)))
                .when(mode.uses_source(), |panel| {
                    panel.child(
                        button("Visualize Spots", self.retouch.spots.is_some())
                            .on_click(cx.listener(|app, _, _, cx| app.toggle_visualize_spots(cx)))
                            .help(
                                "visualize-spots-tip",
                                "Visualize Spots",
                                "Show local contrast to find dust and blemishes.",
                                Command::VisualizeSpots.label(cx),
                            ),
                    )
                })
                .when(self.retouch.spots.is_some(), |panel| {
                    panel.child(row(Control::Sensitivity))
                })
                .when(mode == Kind::Remove, |panel| {
                    let strokes = self.render_remove_strokes(&items, cx);
                    panel.when(!strokes.is_empty(), |panel| {
                        panel.child(
                            div()
                                .id("remove-strokes")
                                .max_h(px(132.0))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .children(strokes),
                        )
                    })
                })
                .when(no_patch, |panel| {
                    panel.child(
                        div()
                            .text_color(p.text_muted)
                            .child("No intact patch found. Try a smaller stroke."),
                    )
                })
                .when_some(selected, |panel, item| {
                    panel.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(t.spacing.xsmall))
                            .when(item.kind == Kind::Remove, |row| {
                                row.children(Fill::ALL.into_iter().map(|fill| {
                                    div()
                                        .debug_selector(move || {
                                            format!("remove-fill-{}", fill.id())
                                        })
                                        .child(button(fill.label(), item.fill == fill).on_click(
                                            cx.listener(move |app, _, _, cx| {
                                                app.change_remove_fill(fill, cx)
                                            }),
                                        ))
                                }))
                            })
                            .when(item.kind.uses_source(), |row| {
                                row.child(button("Auto Source", false).on_click(
                                    cx.listener(|app, _, _, cx| app.resample_retouch(cx)),
                                ))
                            })
                            .child(div().debug_selector(|| "retouch-visibility".into()).child(
                                button(if item.enabled { "Hide" } else { "Show" }, false).on_click(
                                    cx.listener(|app, _, _, cx| app.toggle_retouch_visibility(cx)),
                                ),
                            ))
                            .child(
                                div().debug_selector(|| "retouch-delete".into()).child(
                                    button("Delete", false).on_click(
                                        cx.listener(|app, _, _, cx| app.remove_retouch(cx)),
                                    ),
                                ),
                            ),
                    )
                })
                .child(
                    button("Done", false)
                        .on_click(cx.listener(|app, _, _, cx| app.close_retouch(cx)))
                        .help(
                            "retouch-done-tip",
                            "Done",
                            "Close the tool and keep the corrections.",
                            ACTIVATE,
                        ),
                ),
        )
    }

    fn render_remove_strokes(&self, items: &[Item], cx: &mut Context<Self>) -> Vec<Div> {
        items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.kind == Kind::Remove)
            .enumerate()
            .map(|(order, (index, item))| {
                let state = if item.enabled { "" } else { " · Hidden" };
                let button = Button::new(format!("Stroke {}{state}", order + 1))
                    .id(id(&format!("remove-stroke-{index}")))
                    .size(Size::Small)
                    .variant(if self.retouch.active == Some(index) {
                        Variant::Secondary
                    } else {
                        Variant::Ghost
                    })
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(item) = app.photo().settings.retouches.get().get(index) {
                            app.select_retouch_item(index, item, cx);
                        }
                    }));
                div()
                    .debug_selector(move || format!("remove-stroke-{index}"))
                    .child(button)
            })
            .collect()
    }
}

fn visible_pin(mode: Kind, item: Kind) -> bool {
    (mode == Kind::Remove) == (item == Kind::Remove)
}

fn distance(a: [f32; 2], b: [f32; 2], aspect: f32) -> f32 {
    ((a[0] - b[0]) * aspect.max(1.0)).hypot((a[1] - b[1]) / aspect.min(1.0))
}

fn trace(
    window: &mut Window,
    points: impl IntoIterator<Item = Point<Pixels>> + Clone,
    closed: bool,
) {
    for (width, color) in [
        (2.75, gpui_pre::rgba(0x000000b0)),
        (1.15, gpui_pre::rgba(0xfffffff0)),
    ] {
        let mut path = PathBuilder::stroke(px(width));
        let mut iter = points.clone().into_iter();
        let Some(first) = iter.next() else { return };
        path.move_to(first);
        for p in iter {
            path.line_to(p);
        }
        if closed {
            path.close();
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

fn outline(window: &mut Window, space: &Space, center: [f32; 2], radius: f32) {
    let aspect = space.aspect();
    trace(
        window,
        (0..32).map(|i| {
            let (s, c) = (std::f32::consts::TAU * i as f32 / 32.0).sin_cos();
            space.to_screen([
                center[0] + c * radius / aspect.max(1.0),
                center[1] + s * radius * aspect.min(1.0),
            ])
        }),
        true,
    );
}

fn paint_stroke(window: &mut Window, space: &Space, item: &Item, offset: [f32; 2]) {
    let shifted = |p: [f32; 2]| [p[0] + offset[0], p[1] + offset[1]];
    let first = shifted(item.points[0]);
    outline(window, space, first, item.radius);
    if item.points.len() > 1 {
        trace(
            window,
            item.points.iter().map(|&p| space.to_screen(shifted(p))),
            false,
        );
        outline(
            window,
            space,
            shifted(*item.points.last().unwrap()),
            item.radius,
        );
    }
}

fn paint_item(window: &mut Window, space: &Space, item: &Item) {
    paint_stroke(window, space, item, [0.0; 2]);
    if item.kind.uses_source() {
        outline(window, space, item.source, item.radius);
        trace(
            window,
            [
                space.to_screen(item.points[0]),
                space.to_screen(item.source),
            ],
            false,
        );
    }
}
