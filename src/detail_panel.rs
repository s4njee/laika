//! The Detail panel (L20): capture sharpening and noise reduction, with a 1:1 preview.
//!
//! - **Sharpening:** Amount, Radius (in pixels of the original), Detail (how much fine texture
//!   is sharpened along with the edges) and Masking (keep sharpening off areas without edges).
//!   Hold ⌥ while moving Masking and the photo shows the mask: white is sharpened, black isn't.
//! - **Noise reduction:** Luminance with its Detail and Contrast, and Color with its Detail and
//!   Smoothness.
//! - **The preview** at the top shows part of the photo at 1:1, one image pixel per screen
//!   pixel, developed from the original. Drag in it to look elsewhere. Sharpening and noise
//!   reduction work at the original's size, so this is where to judge them: at Fit they
//!   barely show.
//! - The switch in the panel's header turns the panel's work off without losing it.

use crate::develop_help::{ControlHelp, ACTIVATE};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui_pre::{
    AppContext, Bounds, Context, Entity, IntoElement, MouseButton, Pixels, RenderImage, Subscription, Task, Window, div,
    point, prelude::*, px, size,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::disclosure::DisclosurePanel;
use mkit::switch::{self, Switch};
use mkit::viewport::{TransformChanged, ViewTransform, Viewport};

use crate::shortcuts::key_label;
use crate::app::{Module, Laika, render_image};
use crate::catalog::{Origin, PhotoId, load_source};
use crate::workspace::Section;
use crate::develop::{adjustment_header, panel_trigger, toggler};
use crate::imaging::{Developed, Param, Prepared, Settings, Show, SourceImage, develop_region_showing, region_apron};
use crate::ui::{self, group_label, layout, palette, theme};

/// The panel's id among the Develop panels.
pub const PANEL: &str = "detail";
/// The preview's height; it is as wide as the panel.
const PANE_HEIGHT: f32 = 150.0;

/// What the preview's painter needs. It is shared with the mkit `Viewport` painter closure,
/// which runs during paint without access to the app.
#[derive(Default)]
pub struct PaneShared {
    /// The developed region on show and where it sits on the original, in its pixels.
    image: RefCell<Option<(Arc<RenderImage>, Region)>>,
    bounds: Cell<Option<Bounds<Pixels>>>,
    scale_factor: Cell<f32>,
}

/// A rectangle of the original, in its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: i64,
    pub y: i64,
    pub w: u32,
    pub h: u32,
}

impl Region {
    fn contains(&self, other: &Region) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.x + other.w as i64 <= self.x + self.w as i64
            && other.y + other.h as i64 <= self.y + self.h as i64
    }
}

/// The part of a `full`-sized photo a pane of `pane` pixels shows at 1:1 around `focus` (as
/// fractions of the photo), kept inside the photo.
pub fn visible_region(focus: (f32, f32), full: (u32, u32), pane: (u32, u32)) -> Region {
    let (w, h) = (pane.0.min(full.0).max(1), pane.1.min(full.1).max(1));
    let place = |centre: f32, size: u32, full: u32| {
        ((centre * full as f32).round() as i64 - size as i64 / 2).clamp(0, (full - size) as i64)
    };
    Region { x: place(focus.0, w, full.0), y: place(focus.1, h, full.1), w, h }
}

/// `visible` with half as much again on every side, kept inside the photo: what is developed,
/// so a small drag doesn't have to wait.
fn with_margin(visible: Region, full: (u32, u32)) -> Region {
    let (mx, my) = ((visible.w / 2) as i64, (visible.h / 2) as i64);
    let (x0, y0) = ((visible.x - mx).max(0), (visible.y - my).max(0));
    let x1 = (visible.x + visible.w as i64 + mx).min(full.0 as i64);
    let y1 = (visible.y + visible.h as i64 + my).min(full.1 as i64);
    Region { x: x0, y: y0, w: (x1 - x0) as u32, h: (y1 - y0) as u32 }
}

/// What the image on show was made from: when any of it changes, it is developed again.
#[derive(Clone, Copy, PartialEq)]
struct Rendered {
    photo: PhotoId,
    settings: Settings,
    show: Show,
    full: (u32, u32),
    region: Region,
}

pub struct DetailPane {
    pub viewport: Entity<Viewport>,
    pub shared: Rc<PaneShared>,
    /// The spot it shows, as fractions of the photo.
    pub focus: (f32, f32),
    /// The pointer went down in the pane and hasn't come up: only a drag moves the view. A
    /// scroll passing over the pane is for the panels around it.
    dragging: bool,
    /// The photo the rest is about.
    photo: Option<PhotoId>,
    rendered: Option<Rendered>,
    /// The photo's full size, once its original has been read.
    pub full: Option<(u32, u32)>,
    /// The original couldn't be read: don't keep trying.
    failed: bool,
    /// A sample photo at full size: samples have no file to read a region from.
    sample: Option<(PhotoId, Arc<SourceImage>)>,
    running: bool,
    task: Option<Task<()>>,
}

impl DetailPane {
    /// The developed region on show, and where it sits on the original.
    #[cfg(test)]
    pub fn shown(&self) -> Option<(Arc<RenderImage>, Region)> {
        self.shared.image.borrow().clone()
    }

    /// Screen pixels per point, as the pane last painted.
    #[cfg(test)]
    pub fn scale_factor(&self) -> f32 {
        self.shared.scale_factor.get()
    }
}

pub struct DetailPanel {
    pub switch: Entity<Switch>,
    pub pane: DetailPane,
    /// The sharpening mask is on show in place of the photo.
    pub mask_preview: bool,
}

impl PaneShared {
    fn paint(&self, bounds: Bounds<Pixels>, transform: ViewTransform, window: &mut Window) {
        if self.bounds.replace(Some(bounds)).map(|b| b.size) != Some(bounds.size) {
            // The pane's size decides what it shows: render again once it is known.
            window.on_next_frame(|window, _| window.refresh());
        }
        let scale_factor = window.scale_factor();
        self.scale_factor.set(scale_factor);
        let Some((image, region)) = self.image.borrow().clone() else { return };
        let a = transform.world_to_screen(point(region.x as f32, region.y as f32));
        let b = transform.world_to_screen(point((region.x + region.w as i64) as f32, (region.y + region.h as i64) as f32));
        // Edges on whole device pixels, so one image pixel is one screen pixel.
        let snap = |v: f32| (v * scale_factor).round() / scale_factor;
        let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
        let (x0, y0) = (snap(ox + a.x), snap(oy + a.y));
        let (x1, y1) = (snap(ox + b.x), snap(oy + b.y));
        let rect = Bounds::new(point(px(x0), px(y0)), size(px(x1 - x0), px(y1 - y0)));
        let _ = window.paint_image(bounds, rect, Default::default(), image, 0, false);
    }
}

pub fn new_panel(cx: &mut Context<Laika>) -> (DetailPanel, Vec<Subscription>) {
    let switch = cx.new(|_| Switch::controlled("Detail on", true).label_hidden(true));
    let shared = Rc::new(PaneShared::default());
    let painter = shared.clone();
    let viewport = cx.new(|_| {
        // The world is the original's pixels; its size here only matters to zoom-to-fit, which
        // the pane doesn't offer.
        Viewport::new("Detail at 1:1", point(1.0, 1.0), move |bounds, transform, window| painter.paint(bounds, transform, window))
            .show_toolbar(false)
            .controlled(ViewTransform::default())
    });
    let subscriptions = vec![
        cx.subscribe(&switch, |this, _, e: &switch::ChangeRequested, cx| this.set_detail_on(e.0, cx)),
        cx.subscribe(&viewport, |this, _, e: &TransformChanged, cx| this.detail_pane_moved(e.0, cx)),
    ];
    let pane = DetailPane { viewport, shared, focus: (0.5, 0.5), dragging: false, photo: None, rendered: None, full: None, failed: false, sample: None, running: false, task: None };
    (DetailPanel { switch, pane, mask_preview: false }, subscriptions)
}

/// What the pane's job needs, and what it sends back.
struct PaneJob {
    photo: PhotoId,
    origin: Origin,
    settings: Settings,
    white: (f32, f32),
    preview: Arc<Prepared>,
    show: Show,
    focus: (f32, f32),
    pane: (u32, u32),
    sample: Option<Arc<SourceImage>>,
}

struct PaneOutput {
    developed: Developed,
    rendered: Rendered,
    sample: Option<Arc<SourceImage>>,
}

/// `region` of `source` with `apron` more pixels on every side, repeating the border where
/// that runs off the image.
fn cut(source: &SourceImage, region: Region, apron: u32) -> SourceImage {
    let (w, h) = (region.w + 2 * apron, region.h + 2 * apron);
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h as i64 {
        let sy = (region.y - apron as i64 + y).clamp(0, source.height as i64 - 1) as usize;
        for x in 0..w as i64 {
            let sx = (region.x - apron as i64 + x).clamp(0, source.width as i64 - 1) as usize;
            let at = (sy * source.width as usize + sx) * 3;
            rgb.extend_from_slice(&source.rgb[at..at + 3]);
        }
    }
    SourceImage { width: w, height: h, rgb, linear: None, as_shot: None, scale: source.scale, shot: None, reference: None }
}

fn render_pane(job: PaneJob) -> Result<PaneOutput, String> {
    let (full, region, mut source, sample) = match &job.origin {
        Origin::Sample(_) => {
            let whole = match job.sample {
                Some(whole) => whole,
                None => Arc::new(load_source(&job.origin, None)?),
            };
            let full = (whole.width, whole.height);
            let region = with_margin(visible_region(job.focus, full, job.pane), full);
            let apron = region_apron(full.0);
            (full, region, cut(&whole, region, apron), Some(whole))
        }
        Origin::File { path } | Origin::ApplePhotos { path, .. } => {
            let full = crate::imaging::tiles::level_size(path, 0)?;
            let region = with_margin(visible_region(job.focus, full, job.pane), full);
            let apron = region_apron(full.0) as i64;
            let source = crate::imaging::tiles::render_region(
                path,
                0,
                region.x - apron,
                region.y - apron,
                region.w + 2 * apron as u32,
                region.h + 2 * apron as u32,
            )?
            .source;
            (full, region, source, None)
        }
    };
    let apron = region_apron(full.0);
    let origin = (region.x - apron as i64, region.y - apron as i64);
    let edits = job.settings.retouches;
    if !edits.is_empty() {
        match (&job.origin, &sample) {
            (Origin::File { path } | Origin::ApplePhotos { path, .. }, _) => {
                crate::imaging::tiles::retouch_region(&mut source, path, 0, origin, full, &job.preview, edits)?;
            }
            (Origin::Sample(_), Some(whole)) => {
                use crate::imaging::retouch::{Donor, apply};
                let result: Result<(), std::convert::Infallible> = apply(
                    &mut source, (origin.0 as i32, origin.1 as i32), full, &job.preview, edits,
                    |rect| Ok(Donor::read(rect, whole, (0, 0))),
                );
                result.unwrap();
            }
            _ => unreachable!("the sample original was loaded above"),
        }
    }
    let corrected = job.preview.retouched(edits);
    let preview = corrected.as_deref().unwrap_or(&job.preview);
    let developed = develop_region_showing(&source, apron, origin, full, preview, &job.settings, job.white, job.show);
    let rendered = Rendered { photo: job.photo, settings: job.settings, show: job.show, full, region };
    Ok(PaneOutput { developed, rendered, sample })
}

impl Laika {
    /// What the loupe, the tiles and the 1:1 preview paint: the photo, or the sharpening mask.
    pub fn show_mode(&self) -> Show {
        if self.module == crate::app::Module::Develop && self.retouch.mode().is_some()
            && let Some(sensitivity) = self.retouch.spots
        {
            return Show::Spots(sensitivity);
        }
        // The sharpening mask, the masking tool's overlay, or the photo.
        if self.detail.mask_preview { Show::SharpenMask } else { self.mask_show().unwrap_or(Show::Photo) }
    }

    /// Show the sharpening mask in place of the photo, or the photo again.
    pub fn set_mask_preview(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.detail.mask_preview != on {
            self.detail.mask_preview = on;
            self.request_develop(cx);
            cx.notify();
        }
    }

    /// ⌥ went down or up. The mask shows while it is held and Masking moves; letting go of it
    /// brings the photo back.
    pub fn set_alt_down(&mut self, down: bool, cx: &mut Context<Self>) {
        self.alt_down = down;
        if !down {
            self.set_mask_preview(false, cx);
        }
    }

    /// The header switch: the settings stay as they are, and apply or don't.
    pub fn set_detail_on(&mut self, on: bool, cx: &mut Context<Self>) {
        self.edit(cx, |photo| {
            if photo.settings.detail_on != on {
                photo.settings.detail_on = on;
                photo.record("detail-switch", "Detail", if on { "On" } else { "Off" });
            }
        });
    }

    pub fn reset_detail(&mut self, cx: &mut Context<Self>) {
        self.edit(cx, |photo| {
            if Param::DETAIL.iter().all(|&p| photo.settings.get(p) == p.default_value()) {
                return;
            }
            for param in Param::DETAIL {
                photo.settings.set(param, param.default_value());
            }
            let key = format!("detail-reset-{}", photo.history.len());
            photo.record(key, "Detail", "Reset");
        });
    }

    /// Bring the header switch in line with the photo. Called every frame.
    pub fn sync_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        // ⌥ may have gone down or up while nothing in the window was listening for it.
        let alt = window.modifiers().alt;
        if alt != self.alt_down {
            self.set_alt_down(alt, cx);
        }
        // A click in the preview leaves the keys with the app: the arrows still change photo.
        if self.detail.pane.shared.bounds.get().is_some()
            && gpui_pre::Focusable::focus_handle(self.detail.pane.viewport.read(cx), cx).is_focused(window)
        {
            window.focus(&self.focus, cx);
        }
        let on = self.photo().settings.detail_on;
        if self.detail.switch.read(cx).is_checked() != on {
            self.detail.switch.update(cx, |switch, cx| {
                switch.set_checked(on);
                cx.notify();
            });
        }
    }

    /// The pane's size in image pixels: one per device pixel.
    fn detail_pane_pixels(&self) -> Option<(u32, u32)> {
        let bounds = self.detail.pane.shared.bounds.get()?;
        let scale_factor = self.detail.pane.shared.scale_factor.get().max(1.0);
        let pixels = |length: Pixels| (f32::from(length) * scale_factor).round().max(1.0) as u32;
        Some((pixels(bounds.size.width), pixels(bounds.size.height)))
    }

    /// The transform that puts the focus at the pane's centre at 1:1.
    fn detail_pane_transform(&self, full: (u32, u32)) -> Option<ViewTransform> {
        let bounds = self.detail.pane.shared.bounds.get()?;
        let pane = self.detail_pane_pixels()?;
        let scale = 1.0 / self.detail.pane.shared.scale_factor.get().max(1.0);
        let visible = visible_region(self.detail.pane.focus, full, pane);
        // A photo smaller than the pane sits in its middle.
        let centre = |start: i64, shown: u32, pane: Pixels| f32::from(pane) / 2.0 - (start as f32 + shown as f32 / 2.0) * scale;
        Some(ViewTransform {
            scale,
            offset_x: centre(visible.x, visible.w, bounds.size.width),
            offset_y: centre(visible.y, visible.h, bounds.size.height),
        })
    }

    /// A drag in the pane: look at another part of the photo, still at 1:1.
    fn detail_pane_moved(&mut self, wanted: ViewTransform, cx: &mut Context<Self>) {
        if !self.detail.pane.dragging {
            return;
        }
        let (Some(full), Some(bounds)) = (self.detail.pane.full, self.detail.pane.shared.bounds.get()) else { return };
        let centre = wanted.screen_to_world(point(f32::from(bounds.size.width) / 2.0, f32::from(bounds.size.height) / 2.0));
        self.detail.pane.focus = ((centre.x / full.0 as f32).clamp(0.0, 1.0), (centre.y / full.1 as f32).clamp(0.0, 1.0));
        // Keep the focus where the pane can actually centre it, so a drag past the edge
        // doesn't have to be undone before the view moves back.
        if let Some(pane) = self.detail_pane_pixels() {
            let visible = visible_region(self.detail.pane.focus, full, pane);
            self.detail.pane.focus = (
                (visible.x as f32 + visible.w as f32 / 2.0) / full.0 as f32,
                (visible.y as f32 + visible.h as f32 / 2.0) / full.1 as f32,
            );
        }
        cx.notify();
    }

    /// Another catalog: its photos are other photos, whatever their ids.
    pub fn forget_detail_pane(&mut self, cx: &mut Context<Self>) {
        let pane = &mut self.detail.pane;
        (pane.photo, pane.rendered, pane.full, pane.sample, pane.failed) = (None, None, None, None, false);
        if let Some((old, _)) = pane.shared.image.borrow_mut().take() {
            cx.drop_image(old, None);
        }
    }

    /// Keep the 1:1 preview in line with the photo, its settings and where the pane looks.
    /// Called every frame; a develop only starts when something it shows has changed.
    pub fn request_detail_pane(&mut self, cx: &mut Context<Self>) {
        let id = self.selected;
        let open = self.module == Module::Develop && self.has_photos() && self.open_panels.contains(&PANEL)
            && self.workspace.shown(self.module, crate::workspace::Edge::Right)
            && self.workspace.section_shown(crate::workspace::Side::DevelopRight, Section::Detail);
        if !open || self.preview.photo != Some(id) {
            return;
        }
        // A new photo starts at the centre of what is kept of it, with nothing to show until
        // it is developed.
        if self.detail.pane.photo != Some(id) {
            let crop = self.catalog.photo(id).settings.crop;
            let pane = &mut self.detail.pane;
            pane.photo = Some(id);
            pane.focus = ((crop.left + crop.right) / 2.0, (crop.top + crop.bottom) / 2.0);
            (pane.rendered, pane.full, pane.failed) = (None, None, false);
            if let Some((old, _)) = pane.shared.image.borrow_mut().take() {
                cx.drop_image(old, None);
            }
        }
        if let Some(full) = self.detail.pane.full
            && let Some(transform) = self.detail_pane_transform(full)
            && self.detail.pane.viewport.read(cx).transform() != transform
        {
            self.detail.pane.viewport.update(cx, |viewport, cx| viewport.set_transform(transform, cx));
        }
        let (Some(pane), Some(preview)) = (self.detail_pane_pixels(), self.preview.prepared.clone()) else { return };
        let photo = self.catalog.photo(id);
        let show = match self.show_mode() { Show::Spots(_) => Show::Photo, show => show };
        let settings = photo.settings;
        let current = self.detail.pane.rendered.is_some_and(|r| {
            r.settings == settings && r.show == show && r.region.contains(&visible_region(self.detail.pane.focus, r.full, pane))
        });
        if current || self.detail.pane.running || self.detail.pane.failed {
            return;
        }
        let job = PaneJob {
            photo: id,
            origin: photo.origin.clone(),
            settings,
            white: preview.source.as_shot.unwrap_or(photo.white()),
            preview,
            show,
            focus: self.detail.pane.focus,
            pane,
            sample: self.detail.pane.sample.as_ref().filter(|(photo, _)| *photo == id).map(|(_, source)| source.clone()),
        };
        self.detail.pane.running = true;
        let generation = self.generation;
        let work = cx.background_executor().spawn(async move { render_pane(job) });
        self.detail.pane.task = Some(cx.spawn(async move |this, cx| {
            let output = work.await;
            this.update(cx, |this, cx| this.finish_detail_pane(generation, id, output, cx)).ok();
        }));
    }

    fn finish_detail_pane(&mut self, generation: u64, id: PhotoId, output: Result<PaneOutput, String>, cx: &mut Context<Self>) {
        self.detail.pane.running = false;
        if generation != self.generation || self.detail.pane.photo != Some(id) {
            cx.notify();
            return;
        }
        match output {
            Ok(PaneOutput { developed, rendered, sample }) => {
                if let Some(sample) = sample {
                    self.detail.pane.sample = Some((id, sample));
                }
                self.detail.pane.full = Some(rendered.full);
                self.detail.pane.rendered = Some(rendered);
                let image = render_image(developed);
                if let Some((old, _)) = self.detail.pane.shared.image.borrow_mut().replace((image, rendered.region)) {
                    cx.drop_image(old, None);
                }
            }
            Err(message) => {
                // The original can't be read (it may have moved): the pane stays empty.
                eprintln!("1:1 detail preview unavailable: {message}");
                self.detail.pane.failed = true;
            }
        }
        self.detail.pane.viewport.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    // ---------------------------------------------------------------- the panel

    pub fn render_detail(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let open = self.open_panels.contains(&PANEL);
        let trigger = panel_trigger(PANEL, "Detail", open, cx)
            .trailing(div().debug_selector(|| "detail-switch".into()).child(self.detail.switch.clone().help("tip-detail", "Detail", "Enable sharpening and noise reduction for this photo.", ACTIVATE)))
            .on_toggle(toggler(cx, |app, cx| app.toggle_adjustment(Section::Detail, cx)));
        let trigger = adjustment_header(Section::Detail, trigger, cx);
        if !open {
            return div().border_b_1().border_color(p.border).child(trigger);
        }
        let heading = |label: &'static str, cx: &Context<Self>| {
            group_label(label, cx).mt(px(t.spacing.small)).h(ui::scaled(layout::SECTION_TITLE, cx)).flex().items_center()
        };
        let caption = |text: gpui_pre::SharedString| div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(text);
        let sharpening = [Param::SharpenAmount, Param::SharpenRadius, Param::SharpenDetail].map(|param| self.slider_row(param, cx));
        let masking = self.slider_row(Param::SharpenMasking, cx);
        let luminance =
            [Param::NoiseLuminance, Param::NoiseLuminanceDetail, Param::NoiseLuminanceContrast].map(|param| self.slider_row(param, cx));
        let color = [Param::NoiseColor, Param::NoiseColorDetail, Param::NoiseColorSmoothness].map(|param| self.slider_row(param, cx));
        let masked = self.detail.mask_preview;
        let body = div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.xsmall))
            .pb(px(t.spacing.small))
            .child(
                div()
                    .id("detail-pane")
                    .debug_selector(|| "detail-pane".into())
                    .map(|pane| crate::develop_help::on(pane, "Detail preview",
                        "Inspect the part of the photo affected by sharpening and noise reduction.", "Drag to pan"))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, _| this.detail.pane.dragging = true))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.detail.pane.dragging = false))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.detail.pane.dragging = false))
                    .cursor_grab()
                    .h(px(PANE_HEIGHT))
                    .rounded(px(t.radii.small))
                    .overflow_hidden()
                    .bg(p.background)
                    .child(self.detail.pane.viewport.clone()),
            )
            .child(caption(if masked { "The sharpening mask: white is sharpened" } else { "1:1 · drag to look elsewhere" }.into()))
            .child(heading("Sharpening", cx))
            .children(sharpening)
            .child(div().debug_selector(|| "detail-masking".into()).child(masking))
            .child(caption(format!("Hold {} while moving Masking to see the mask", key_label("alt")).into()))
            .child(heading("Noise reduction", cx))
            .children(luminance)
            .child(div().h(px(t.spacing.small)))
            .children(color)
            .child(
                div().flex().justify_end().child(
                    Button::new("Reset")
                        .id(ui::id("detail-reset"))
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, _, cx| this.reset_detail(cx)))
                        .help("detail-reset-help", "Reset Detail", "Restore the default sharpening and noise reduction.", ACTIVATE),
                ),
            );
        div()
            .border_b_1()
            .border_color(p.border)
            .child(trigger)
            .child(DisclosurePanel::new("detail-panel", "Detail").px(px(t.spacing.medium)).child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pane shows a pane's worth of the original around the focus, never off its edge, and
    /// what is developed for it reaches a little further.
    #[test]
    fn the_pane_shows_the_focus_at_one_to_one_inside_the_photo() {
        let full = (6000, 4000);
        let centre = visible_region((0.5, 0.5), full, (520, 300));
        assert_eq!(centre, Region { x: 2740, y: 1850, w: 520, h: 300 });
        assert_eq!(visible_region((0.0, 0.0), full, (520, 300)), Region { x: 0, y: 0, w: 520, h: 300 });
        assert_eq!(visible_region((1.0, 1.0), full, (520, 300)), Region { x: 5480, y: 3700, w: 520, h: 300 });
        // A photo smaller than the pane is shown whole.
        assert_eq!(visible_region((0.5, 0.5), (300, 200), (520, 300)), Region { x: 0, y: 0, w: 300, h: 200 });
        let rendered = with_margin(centre, full);
        assert_eq!(rendered, Region { x: 2480, y: 1700, w: 1040, h: 600 });
        assert!(rendered.contains(&centre) && rendered.contains(&visible_region((0.52, 0.52), full, (520, 300))));
        assert!(!rendered.contains(&visible_region((0.6, 0.5), full, (520, 300))));
        assert_eq!(with_margin(visible_region((0.0, 0.0), full, (520, 300)), full), Region { x: 0, y: 0, w: 780, h: 450 });
    }

    #[test]
    fn a_cut_repeats_the_border() {
        let source = SourceImage { width: 3, height: 2, rgb: (0..18).collect(), linear: None, as_shot: None, scale: 1.0, shot: None, reference: None };
        let piece = cut(&source, Region { x: 0, y: 0, w: 2, h: 1 }, 1);
        assert_eq!((piece.width, piece.height), (4, 3));
        // The top-left pixel three times, then its neighbour, on each of the first two rows.
        assert_eq!(piece.rgb[..12], [0, 1, 2, 0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(piece.rgb[12..24], piece.rgb[..12]);
        assert_eq!(piece.rgb[24..27], [9, 10, 11]);
    }
}
