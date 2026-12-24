//! Reference view (L24): a second photo pinned beside the one being developed, for matching
//! a set to a hero frame.
//!
//! - **⇧R** (or the toolbar's Reference button) splits Develop's loupe in two: the reference
//!   photo, and the active one. The divider drags, and the two can sit side by side or one
//!   above the other.
//! - The reference is set by dragging a photo from the filmstrip onto its pane, or from a
//!   thumbnail's menu ("Set as reference photo"). It stays put while the active photo
//!   changes, and comes back with the catalog.
//! - The reference shows as it is developed, fitted to its pane. Every tool, slider and
//!   shortcut still acts on the active photo only.
//!
//! The two halves are the panels of an mkit `SplitPane`, which takes views. Each is a
//! [`Part`]: a view with nothing of its own, which asks the app to draw that half.

use gpui_pre::{
    AnyElement, Context, Entity, IntoElement, ObjectFit, Render, Subscription, WeakEntity, Window, div, img, prelude::*, px,
};
use mkit::empty_state::EmptyState;
use mkit::icon_button::{IconButton, Size as IconSize, Variant as IconVariant};
use mkit::split_pane::{Orientation, RatioChanged, SplitPane};
use mkit::tooltip::Tooltip;
use serde_json::{Value, json};

use crate::shortcuts::Command;
use crate::app::{Module, Laika};
use crate::assets::Icon;
use crate::catalog::PhotoId;
use crate::collections::DraggedPhotos;
use crate::ui::{self, MONO, icon, layout, palette, theme};

/// The narrowest either half gets, as a share of the loupe.
const NARROWEST: f32 = 0.2;

pub struct ReferenceView {
    pub on: bool,
    /// The pinned photo. It may have left the catalog since: ask [`Laika::reference_photo`].
    pub photo: Option<PhotoId>,
    /// One above the other, rather than side by side.
    pub stacked: bool,
    /// The reference's share of the loupe.
    pub ratio: f32,
    split: Option<Split>,
}

/// The split pane while the view is on, and which way it was built to split.
struct Split {
    pane: Entity<SplitPane>,
    stacked: bool,
    _subscription: Subscription,
}

impl Default for ReferenceView {
    fn default() -> Self {
        ReferenceView { on: false, photo: None, stacked: false, ratio: 0.5, split: None }
    }
}

impl ReferenceView {
    pub fn to_json(&self) -> Value {
        json!({ "on": self.on, "photo": self.photo, "stacked": self.stacked, "ratio": (self.ratio * 100.0).round() / 100.0 })
    }

    /// What a catalog stored; anything missing is the default.
    pub fn restore(&mut self, stored: Option<&Value>) {
        let get = |key: &str| stored.and_then(|s| s.get(key));
        self.on = get("on").and_then(Value::as_bool).unwrap_or(false);
        self.photo = get("photo").and_then(Value::as_u64).map(|id| id as PhotoId);
        self.stacked = get("stacked").and_then(Value::as_bool).unwrap_or(false);
        self.ratio = get("ratio").and_then(Value::as_f64).map_or(0.5, |r| (r as f32).clamp(NARROWEST, 1.0 - NARROWEST));
        self.split = None;
    }
}

/// One half of the reference view. It draws nothing itself: the app does, so the active half
/// is the very loupe (tools, overlays and all) that fills the space when the view is off.
pub struct Part {
    app: WeakEntity<Laika>,
    reference: bool,
}

impl Render for Part {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let reference = self.reference;
        let inside: Option<AnyElement> = self
            .app
            .update(cx, |app, cx| {
                if reference { app.render_reference_pane(cx).into_any_element() } else { app.render_loupe_area(cx).into_any_element() }
            })
            .ok();
        div().size_full().flex().flex_col().children(inside)
    }
}

impl Laika {
    /// The pinned photo, if it is still in the catalog.
    pub fn reference_photo(&self) -> Option<PhotoId> {
        self.reference.photo.filter(|id| self.catalog.contains(*id))
    }

    /// ⇧R: split the loupe, or make it whole again. From the Library it goes to Develop first.
    pub fn toggle_reference_view(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        self.close_retouch(cx);
        if self.module != Module::Develop {
            self.reference.on = true;
            self.set_module(Module::Develop, cx);
        } else {
            self.reference.on = !self.reference.on;
        }
        if self.reference.on {
            self.close_comparison(cx);
        }
        self.reference_changed(cx);
    }

    /// Pin `id` as the reference (or unpin with `None`), and show the view.
    pub fn set_reference(&mut self, id: Option<PhotoId>, cx: &mut Context<Self>) {
        self.reference.photo = id.filter(|id| self.catalog.contains(*id));
        if self.reference.photo.is_some() {
            self.close_retouch(cx);
            self.reference.on = true;
            self.close_comparison(cx);
        }
        self.reference_changed(cx);
    }

    /// Side by side, or one above the other.
    pub fn toggle_reference_stacked(&mut self, cx: &mut Context<Self>) {
        self.reference.stacked = !self.reference.stacked;
        self.reference_changed(cx);
    }

    fn reference_changed(&mut self, cx: &mut Context<Self>) {
        // The loupe's pane changes size, and with it what Fit means.
        self.sync_viewport(cx);
        self.save_ui_state();
        cx.notify();
    }

    /// The split pane holding both halves while the view is on. Built when first needed, and
    /// again when the split turns the other way (an mkit `SplitPane` keeps its orientation).
    pub(crate) fn reference_split(&mut self, cx: &mut Context<Self>) -> Option<Entity<SplitPane>> {
        if !self.reference.on || !self.has_photos() {
            self.reference.split = None;
            return None;
        }
        let stacked = self.reference.stacked;
        if self.reference.split.as_ref().is_none_or(|s| s.stacked != stacked) {
            let app = cx.weak_entity();
            let part = |reference: bool, cx: &mut Context<Self>| cx.new(|_| Part { app: app.clone(), reference });
            let (leading, trailing) = (part(true, cx), part(false, cx));
            let ratio = self.reference.ratio;
            let pane = cx.new(|_| {
                SplitPane::new(leading, trailing, ratio)
                    .bounds(NARROWEST, 1.0 - NARROWEST)
                    .orientation(if stacked { Orientation::Vertical } else { Orientation::Horizontal })
            });
            let subscription = cx.subscribe(&pane, |this, _, e: &RatioChanged, cx| {
                this.reference.ratio = e.0;
                this.reference_changed(cx);
            });
            self.reference.split = Some(Split { pane, stacked, _subscription: subscription });
        }
        self.reference.split.as_ref().map(|s| s.pane.clone())
    }

    /// The reference's half: the pinned photo, or how to pin one.
    pub(crate) fn render_reference_pane(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let id = self.reference_photo();
        let image = id.and_then(|id| self.review_image(id, cx)).map(|(image, _)| image);
        let name = id.map(|id| {
            let photo = self.catalog.photo(id);
            if photo.copy_name.is_empty() { photo.name.clone() } else { format!("{} · {}", photo.name, photo.copy_name) }
        });
        let pinned = id.is_some();
        div()
            .id("reference-pane")
            .debug_selector(|| "reference-pane".into())
            .flex_1()
            .min_h(px(0.0))
            .relative()
            .p(px(t.spacing.small))
            .flex()
            .items_center()
            .justify_center()
            .when(pinned, |e| e.bg(ui::PHOTO_SURROUND))
            // A photo dragged from the filmstrip (or the grid) becomes the reference.
            .drag_over::<DraggedPhotos>(move |style, _, _, _| style.bg(p.elevated))
            .on_drop(cx.listener(|this, dragged: &DraggedPhotos, _, cx| {
                if let Some(&id) = dragged.ids.first() {
                    this.set_reference(Some(id), cx);
                }
            }))
            .when_some(image, |e, image| e.child(img(image).size_full().object_fit(ObjectFit::Contain)))
            .when(!pinned, |e| {
                e.child(
                    EmptyState::new("No reference photo")
                        .id(ui::id("no-reference"))
                        .icon(icon(Icon::Reference, 24.0, p.text_muted))
                        .description("Drag a photo here from the filmstrip, or right-click one and choose Set as reference photo."),
                )
            })
            .child(
                div()
                    .debug_selector(|| "reference-caption".into())
                    .absolute()
                    .top(px(t.spacing.medium))
                    .left(px(t.spacing.medium))
                    .px(px(t.spacing.small))
                    .h(px(t.controls.xsmall))
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.small))
                    .rounded(px(t.radii.small))
                    .bg(ui::rgba(0x0a0a0a, 0.7))
                    .text_color(ui::PHOTO_TEXT)
                    .text_size(px(t.typography.caption))
                    .child("Reference")
                    .children(name.map(|name| div().font_family(MONO).text_color(ui::PHOTO_TEXT_MUTED).child(name))),
            )
    }

    /// "Active" over the photo being developed, while a reference sits beside it.
    pub(crate) fn render_active_caption(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.reference.on {
            return None;
        }
        let t = theme(cx);
        Some(
            div()
                .debug_selector(|| "active-caption".into())
                .absolute()
                .top(px(t.spacing.medium))
                .right(px(t.spacing.medium))
                .px(px(t.spacing.small))
                .h(px(t.controls.xsmall))
                .flex()
                .items_center()
                .rounded(px(t.radii.small))
                .bg(ui::rgba(0x0a0a0a, 0.7))
                .text_color(ui::PHOTO_TEXT)
                .text_size(px(t.typography.caption))
                .child("Active"),
        )
    }

    /// The loupe toolbar's view switches: reference view (and which way it splits) and soft
    /// proofing.
    pub(crate) fn render_view_toggles(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let (on, stacked, proofing) = (self.reference.on, self.reference.stacked, self.proof.on);
        let toggle = |label: &'static str, glyph: Icon, active: bool| {
            IconButton::new(label, icon(glyph, layout::ICON, p.text))
                .variant(if active { IconVariant::Secondary } else { IconVariant::Ghost })
                .size(IconSize::Small)
        };
        div()
            .flex()
            .items_center()
            .gap(px(t.spacing.xsmall))
            .child(div().debug_selector(|| "reference-view".into()).child(
                Tooltip::new(
                    crate::develop_help::text("Reference view", "Place a pinned photo next to the photo you are editing.", Command::ToggleReferenceView.label(cx)),
                    toggle("Reference view", Icon::Reference, on)
                        .id(ui::id("reference-view"))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_reference_view(cx))),
                )
                .id(ui::id("reference-view-tip")),
            ))
            .when(on, |e| {
                e.child(div().debug_selector(|| "reference-stacked".into()).child(
                    Tooltip::new(
                        crate::develop_help::text("Reference layout", if stacked { "Move the reference beside the active photo." } else { "Move the reference above the active photo." }, crate::develop_help::ACTIVATE),
                        toggle(
                            if stacked { "Reference beside the photo" } else { "Reference above the photo" },
                            if stacked { Icon::SplitColumns } else { Icon::SplitRows },
                            false,
                        )
                        .id(ui::id("reference-stacked"))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_reference_stacked(cx))),
                    )
                    .id(ui::id("reference-stacked-tip")),
                ))
            })
            .when(crate::host::FILES, |row| {
                row.child(div().debug_selector(|| "soft-proofing".into()).child(
                    Tooltip::new(
                        crate::develop_help::text("Soft proofing", "Preview how this photo’s colors will look in an output profile.", Command::ToggleSoftProofing.label(cx)),
                        toggle("Soft proofing", Icon::Proof, proofing)
                            .id(ui::id("soft-proofing"))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_soft_proofing(cx))),
                    )
                    .id(ui::id("soft-proofing-tip")),
                ))
            })
    }
}
