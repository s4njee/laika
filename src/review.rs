//! The Library's single-photo views: Loupe (E), Compare (C) and Survey (N), with the info overlay
//! (I), Lights Out (L) and the full-screen preview (F).
//!
//! - **Loupe** shows the active photo large. Z, space or a click toggles between Fit and a
//!   close-up; drag pans.
//! - **Compare** shows a Select (left) and a Candidate (right) with one shared zoom and pan, so
//!   both panes always show the same part of their photo. ←/→ change the candidate, ↑ makes the
//!   candidate the select, ↓ swaps them, and Tab moves the keyboard between the panes.
//! - **Survey** tiles the selected photos. ←/→ move among them and / drops the active one out.
//!
//! In these views a rating, flag or label applies to the active photo only, as in Lightroom.
//! The panes are mkit `Viewport`s without their toolbar; previews are developed at
//! the standard preview size in the background and a few are kept.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui_pre::{
    AnyElement, AppContext, Bounds, Context, Entity, IntoElement, MouseButton, MouseDownEvent, MouseUpEvent,
    ObjectFit, Pixels, Point, RenderImage, Subscription, Window, div, fill, img, point, prelude::*, px, size,
};
use mkit::tooltip::Tooltip;
use mkit::viewport::{TransformChanged, ViewTransform, Viewport};

use crate::shortcuts::{Command, key_label};
use crate::app::{LibraryView, Module, Laika, render_shown};
use crate::assets::Icon;
use crate::catalog::{Flag, PhotoId, load_source};
use crate::imaging::{Prepared, Settings, Show, develop_to};
use crate::selection::{Click, Selection};
use crate::ui::{self, MONO, icon, palette, theme};

/// Previews kept in memory (about 13 MB each).
pub(crate) const MAX_PREVIEWS: usize = 12;
const WORKERS: usize = 2;
/// Space kept around a fitted photo.
const PADDING: f32 = 16.0;

/// A zoomed view, in terms that mean the same thing for any photo in any pane: how much closer
/// than Fit, and which point of the photo (0–1 across and down) sits at the pane's centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub closer: f32,
    pub centre: (f32, f32),
}

/// The transform that shows `view` (or Fit, for `None`) of a `content`-sized photo in a pane.
pub fn transform_for(view: Option<View>, content: (f32, f32), pane: (f32, f32)) -> Option<ViewTransform> {
    let fit = ViewTransform::fitted(point(content.0, content.1), point(pane.0, pane.1), PADDING)?;
    let Some(view) = view else { return Some(fit) };
    let scale = fit.scale * view.closer;
    Some(ViewTransform {
        scale,
        offset_x: pane.0 / 2.0 - view.centre.0 * content.0 * scale,
        offset_y: pane.1 / 2.0 - view.centre.1 * content.1 * scale,
    })
}

/// The [`View`] a transform amounts to; `None` when it is no closer than Fit.
pub fn view_from(transform: ViewTransform, content: (f32, f32), pane: (f32, f32)) -> Option<View> {
    let fit = ViewTransform::fitted(point(content.0, content.1), point(pane.0, pane.1), PADDING)?;
    let closer = transform.scale / fit.scale;
    if closer <= 1.02 {
        return None;
    }
    let centre = transform.screen_to_world(point(pane.0 / 2.0, pane.1 / 2.0));
    Some(View {
        closer,
        centre: ((centre.x / content.0).clamp(0.0, 1.0), (centre.y / content.1).clamp(0.0, 1.0)),
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lights {
    #[default]
    On,
    Dim,
    Out,
}

impl Lights {
    fn next(self) -> Self {
        match self {
            Lights::On => Lights::Dim,
            Lights::Dim => Lights::Out,
            Lights::Out => Lights::On,
        }
    }

    /// How visible the panels and toolbars are.
    pub fn chrome_opacity(self) -> f32 {
        match self {
            Lights::On => 1.0,
            Lights::Dim => 0.2,
            Lights::Out => 0.0,
        }
    }
}

struct LargePreview {
    image: Arc<RenderImage>,
    size: (u32, u32),
    settings: Settings,
    warp: crate::imaging::geometry::Warp,
}

/// What a pane's painter needs; shared with the `Viewport`'s painter closure.
#[derive(Default)]
struct PaneState {
    image: RefCell<Option<Arc<RenderImage>>>,
    content: Cell<(f32, f32)>,
    bounds: Cell<Option<Bounds<Pixels>>>,
    view: Cell<Option<View>>,
    surround: Cell<Option<gpui_pre::Rgba>>,
    aids: RefCell<crate::view_aids::Drawing>,
}

impl PaneState {
    fn pane_size(&self) -> Option<(f32, f32)> {
        self.bounds.get().map(|b| (f32::from(b.size.width), f32::from(b.size.height)))
    }

    fn transform(&self) -> Option<ViewTransform> {
        transform_for(self.view.get(), self.content.get(), self.pane_size()?)
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        if self.bounds.replace(Some(bounds)).map(|b| b.size) != Some(bounds.size) {
            // The pane changed size, which changes what Fit means: render again to resync.
            // A refresh asked for while painting is lost; ask for one after this frame.
            window.on_next_frame(|window, _| window.refresh());
        }
        window.paint_quad(fill(bounds, self.surround.get().unwrap_or(ui::PHOTO_SURROUND)));
        let (Some(image), Some(t)) = (self.image.borrow().clone(), self.transform()) else { return };
        let (cw, ch) = self.content.get();
        let origin = t.world_to_screen(point(0.0, 0.0));
        let rect = Bounds::new(
            point(bounds.origin.x + px(origin.x), bounds.origin.y + px(origin.y)),
            size(px(cw * t.scale), px(ch * t.scale)),
        );
        let _ = window.paint_image(bounds, rect, Default::default(), image, 0, false);
        self.aids.borrow().paint(bounds, rect, window);
    }
}

pub struct Pane {
    viewport: Entity<Viewport>,
    state: Rc<PaneState>,
    _subscription: Subscription,
}

/// State of the Loupe, Compare and Survey views.
pub struct Review {
    previews: HashMap<PhotoId, LargePreview>,
    pending: HashSet<PhotoId>,
    failed: HashSet<PhotoId>,
    seen: HashMap<PhotoId, u64>,
    workers: usize,
    panes: [Pane; 2],
    /// The zoom both panes share; `None` is Fit.
    pub view: Option<View>,
    /// Compare's Select and Candidate.
    pub compare: Option<(PhotoId, PhotoId)>,
    /// The Candidate pane has the keyboard (ratings and flags go to it).
    pub candidate_focused: bool,
    /// 0 off, 1 file name and capture time, 2 exposure.
    pub info: u8,
    pub lights: Lights,
    /// The full-screen preview is showing, and whether it put the window into full screen.
    pub preview: Option<bool>,
    /// Where a press started, to tell a click from a drag.
    press: Option<(usize, Point<Pixels>)>,
}

impl Review {
    #[cfg(test)]
    pub(crate) fn pane_aids(&self, index: usize) -> crate::view_aids::Drawing {
        self.panes[index].state.aids.borrow().clone()
    }

    pub(crate) fn retry_preview(&mut self, id: PhotoId) {
        self.failed.remove(&id);
    }

    pub fn new(cx: &mut Context<Laika>) -> Self {
        let pane = |index: usize, cx: &mut Context<Laika>| {
            let state = Rc::new(PaneState::default());
            state.content.set((3.0, 2.0));
            let painter = state.clone();
            let viewport = cx.new(|_| {
                Viewport::new(if index == 0 { "Photo" } else { "Candidate photo" }, point(3.0, 2.0), move |bounds, _, window| {
                    painter.paint(bounds, window)
                })
                .show_toolbar(false)
                .controlled(ViewTransform::default())
            });
            let subscription = cx.subscribe(&viewport, move |this, _, e: &TransformChanged, cx| {
                this.review_transform_requested(index, e.0, cx);
            });
            Pane { viewport, state, _subscription: subscription }
        };
        Review {
            previews: HashMap::new(),
            pending: HashSet::new(),
            failed: HashSet::new(),
            seen: HashMap::new(),
            workers: 0,
            panes: [pane(0, cx), pane(1, cx)],
            view: None,
            compare: None,
            candidate_focused: false,
            info: 0,
            lights: Lights::On,
            preview: None,
            press: None,
        }
    }

    /// A `Viewport` takes the keyboard when it's pressed, and then its own arrow keys (pan) would
    /// replace the app's (next photo, candidate). Hand the keyboard straight back.
    pub fn release_focus(&self, app: &gpui_pre::FocusHandle, window: &mut Window, cx: &mut Context<Laika>) {
        use gpui_pre::Focusable;
        for pane in &self.panes {
            // The handle exists once the viewport has rendered, which painting implies.
            if pane.state.bounds.get().is_some() && pane.viewport.read(cx).focus_handle(cx).is_focused(window) {
                window.focus(app, cx);
            }
        }
    }

    /// Drop `id`'s large preview: its file has other pixels now.
    /// Drop every preview: they were made for another display.
    pub fn forget_all(&mut self, cx: &mut Context<Laika>) {
        for (_, preview) in self.previews.drain() {
            cx.drop_image(preview.image, None);
        }
        self.failed.clear();
    }

    pub fn forget(&mut self, id: PhotoId, cx: &mut Context<Laika>) {
        if let Some(preview) = self.previews.remove(&id) {
            cx.drop_image(preview.image, None);
        }
        self.failed.remove(&id);
    }

    /// Forget everything tied to a catalog that has closed.
    pub fn clear(&mut self, cx: &mut Context<Laika>) {
        for (_, preview) in self.previews.drain() {
            cx.drop_image(preview.image, None);
        }
        for pane in &self.panes {
            pane.state.image.borrow_mut().take();
        }
        self.pending.clear();
        self.failed.clear();
        self.seen.clear();
        self.workers = 0;
        self.view = None;
        self.compare = None;
        self.candidate_focused = false;
    }
}

impl LibraryView {
    /// Loupe, Compare and Survey: views of particular photos rather than of the whole source.
    pub fn is_review(self) -> bool {
        matches!(self, LibraryView::Loupe | LibraryView::Compare | LibraryView::Survey)
    }
}

impl Laika {
    // ---------------------------------------------------------------- previews

    #[cfg(test)]
    pub(crate) fn review_idle(&self) -> bool {
        self.review.workers == 0
    }

    /// The current large preview, without queuing any offscreen work.
    pub(crate) fn cached_review_image(&self, id: PhotoId) -> Option<Arc<RenderImage>> {
        self.review.previews.get(&id)
            .filter(|preview| preview.settings == self.catalog.photo(id).settings)
            .map(|preview| preview.image.clone())
    }

    pub(crate) fn review_preview_failed(&self, id: PhotoId) -> bool {
        self.review.failed.contains(&id)
    }

    pub(crate) fn request_visible_review(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        if !self.catalog.contains(id) { return; }
        self.review.seen.insert(id, self.frame);
        if self.cached_review_image(id).is_none() {
            self.request_review(id, cx);
        }
    }

    /// The large preview for `id` if it's ready and current; otherwise it's requested and the
    /// thumbnail stands in.
    pub(crate) fn review_image(&mut self, id: PhotoId, cx: &mut Context<Self>) -> Option<(Arc<RenderImage>, (f32, f32))> {
        self.review.seen.insert(id, self.frame);
        let settings = self.catalog.photo(id).settings;
        let ready = self.review.previews.get(&id).map(|p| (p.image.clone(), p.size, p.settings == settings));
        if !matches!(ready, Some((_, _, true))) {
            self.request_review(id, cx);
        }
        match ready {
            Some((image, size, _)) => Some((image, (size.0 as f32, size.1 as f32))),
            None => {
                let thumb = self.thumb(id, cx)?;
                let size = thumb.size(0);
                Some((thumb, (size.width.0 as f32, size.height.0 as f32)))
            }
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn clear_large_previews(&mut self, cx: &mut Context<Self>) {
        for (_, preview) in self.review.previews.drain() {
            cx.drop_image(preview.image, None);
        }
        self.review.failed.clear();
    }

    fn request_review(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        if self.review.workers >= WORKERS.min(crate::imaging::cores()) || self.review.failed.contains(&id) || !self.review.pending.insert(id) {
            return;
        }
        let photo = self.catalog.photo(id);
        let (origin, settings, white) = (photo.origin.clone(), photo.settings, photo.white());
        let generation = self.generation;
        self.review.workers += 1;
        // Straight into the display's colour space, as Develop's loupe is.
        let shown = crate::imaging::space::display();
        let into = shown.clone();
        let edge = self.standard_preview_edge;
        let job = cx.background_executor().spawn(async move {
            let source = load_source(&origin, Some(edge))?;
            let white = source.as_shot.unwrap_or(white);
            let prepared = Prepared::new(Arc::new(source));
            let warp = prepared.warp(&settings);
            Ok::<_, String>((develop_to(&prepared, &settings, white, Show::Photo, &into), warp))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.review.workers -= 1;
                this.review.pending.remove(&id);
                match result {
                    // (One made for a display the window has since left is asked for again.)
                    Ok(_) if crate::imaging::space::display() != shown || edge != this.standard_preview_edge => {}
                    Ok((developed, warp)) => {
                        let size = (developed.width, developed.height);
                        let preview = LargePreview { image: render_shown(developed), size, settings, warp };
                        if let Some(old) = this.review.previews.insert(id, preview) {
                            cx.drop_image(old.image, None);
                        }
                        this.evict_previews(cx);
                    }
                    Err(message) => {
                        eprintln!("preview for photo {id}: {message}");
                        this.review.failed.insert(id);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn evict_previews(&mut self, cx: &mut Context<Self>) {
        let excess = self.review.previews.len().saturating_sub(MAX_PREVIEWS);
        if excess == 0 {
            return;
        }
        let mut by_age: Vec<(u64, PhotoId)> =
            self.review.previews.keys().map(|&id| (self.review.seen.get(&id).copied().unwrap_or(0), id)).collect();
        by_age.sort_unstable();
        for (_, id) in by_age.into_iter().take(excess) {
            if let Some(preview) = self.review.previews.remove(&id) {
                cx.drop_image(preview.image, None);
            }
        }
    }

    // ---------------------------------------------------------------- zoom

    /// Give pane `index` its photo and bring its `Viewport` in line with the shared view.
    fn load_pane(&mut self, index: usize, id: PhotoId, cx: &mut Context<Self>) {
        let image = self.review_image(id, cx);
        let drawing = if self.aids.active()
            && let Some(preview) = self.review.previews.get(&id)
                .filter(|preview| preview.settings == self.catalog.photo(id).settings)
        {
            let (photo, warp, crop) = (preview.image.clone(), preview.warp.clone(), preview.settings.crop);
            self.aid_drawing(index + 1, id, photo, None, Some((&warp, &crop)), cx)
        } else {
            Default::default()
        };
        let pane = &self.review.panes[index];
        if crate::view_aids::Drawing::install(&pane.state.aids, drawing) {
            pane.viewport.update(cx, |_, cx| cx.notify());
        }
        let surround = if self.review.preview.is_some() {
            gpui_pre::rgb(0x000000)
        } else if self.library_view == LibraryView::Loupe {
            self.prefs.value(&crate::settings::LOUPE_SURROUND).color()
        } else {
            ui::PHOTO_SURROUND
        };
        if pane.state.surround.replace(Some(surround)) != Some(surround) {
            pane.viewport.update(cx, |_, cx| cx.notify());
        }
        if let Some((image, size)) = image {
            *pane.state.image.borrow_mut() = Some(image);
            pane.state.content.set(size);
        } else {
            pane.state.image.borrow_mut().take();
        }
        pane.state.view.set(self.review.view);
        if let Some(transform) = pane.state.transform() {
            pane.viewport.update(cx, |v, cx| {
                if v.transform() != transform {
                    v.set_transform(transform, cx);
                }
            });
        }
    }

    /// A pane was panned or zoomed: turn that into the shared view, which both panes follow.
    fn review_transform_requested(&mut self, index: usize, transform: ViewTransform, cx: &mut Context<Self>) {
        let state = &self.review.panes[index].state;
        let Some(pane) = state.pane_size() else { return };
        self.review.view = view_from(transform, state.content.get(), pane);
        cx.notify();
    }

    /// Z, space or a click: Fit, or a close-up centred on `at` (a point in pane `index`).
    pub fn toggle_review_zoom(&mut self, index: usize, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if self.review.view.is_some() {
            self.review.view = None;
            cx.notify();
            return;
        }
        let state = &self.review.panes[index].state;
        let (Some(fit), Some(bounds)) = (state.transform(), state.bounds.get()) else { return };
        let content = state.content.get();
        // One preview pixel per point, and at least twice Fit.
        let closer = (1.0 / fit.scale).max(2.0);
        let centre = match at {
            Some(p) => {
                let world = fit.screen_to_world(point(f32::from(p.x - bounds.origin.x), f32::from(p.y - bounds.origin.y)));
                ((world.x / content.0).clamp(0.0, 1.0), (world.y / content.1).clamp(0.0, 1.0))
            }
            None => (0.5, 0.5),
        };
        self.review.view = Some(View { closer, centre });
        cx.notify();
    }

    // ---------------------------------------------------------------- view changes

    /// Called when the Library view changes: set Compare up, or leave the review views tidily.
    pub fn enter_library_view(&mut self, view: LibraryView, cx: &mut Context<Self>) {
        self.review.view = None;
        self.review.candidate_focused = false;
        self.review.compare = None;
        if view == LibraryView::Compare && self.has_photos() {
            let visible = self.visible_photos();
            let select = self.selected;
            // The candidate is the other selected photo, or the next one along.
            let candidate = self
                .selected_photos()
                .into_iter()
                .find(|&id| id != select)
                .or_else(|| {
                    let at = visible.iter().position(|&id| id == select)?;
                    visible.get(at + 1).or_else(|| at.checked_sub(1).and_then(|i| visible.get(i))).copied()
                })
                .unwrap_or(select);
            self.set_compare(select, candidate, false, cx);
        }
    }

    pub(crate) fn review_selection_state(&self) -> serde_json::Value {
        match (self.module, self.library_view) {
            (Module::Library, LibraryView::Compare) => serde_json::json!({
                "pair": self.review.compare,
                "candidate_focused": self.review.candidate_focused,
            }),
            (Module::Library, LibraryView::Survey) => serde_json::json!({"photos": self.selected_photos()}),
            _ => serde_json::Value::Null,
        }
    }

    pub(crate) fn restore_review_selection(&mut self, state: &serde_json::Value) {
        if self.module != Module::Library || !matches!(self.library_view, LibraryView::Compare | LibraryView::Survey) {
            return;
        }
        let visible = self.visible_order();
        let Some(&first) = visible.first() else { return };
        let active = if visible.contains(&self.selected) { self.selected } else { first };
        match self.library_view {
            LibraryView::Compare => {
                let stored = serde_json::from_value::<(PhotoId, PhotoId)>(state["pair"].clone()).ok()
                    .filter(|(select, candidate)| visible.contains(select) && visible.contains(candidate));
                let (select, candidate) = stored.unwrap_or_else(|| {
                    let candidate = visible.iter().copied().skip_while(|id| *id != active).nth(1).unwrap_or(first);
                    (active, candidate)
                });
                self.review.compare = Some((select, candidate));
                self.review.candidate_focused = stored.is_some() && select != candidate
                    && state["candidate_focused"].as_bool().unwrap_or(false);
                self.selected = if self.review.candidate_focused { candidate } else { select };
                self.selection = Selection::from_photos([select, candidate]);
            }
            LibraryView::Survey => {
                let photos = serde_json::from_value::<Vec<PhotoId>>(state["photos"].clone()).unwrap_or_default();
                self.selected = active;
                self.selection = Selection::from_photos(photos.into_iter().filter(|id| visible.contains(id)).chain([active]));
            }
            _ => {}
        }
    }

    /// Show `select` and `candidate` in Compare; they become the selection.
    fn set_compare(&mut self, select: PhotoId, candidate: PhotoId, candidate_focused: bool, cx: &mut Context<Self>) {
        self.review.compare = Some((select, candidate));
        self.review.candidate_focused = candidate_focused && candidate != select;
        let active = if self.review.candidate_focused { candidate } else { select };
        let visible = self.visible_photos();
        let mut selection = Selection::single(select);
        let mut scratch = select;
        selection.click(&mut scratch, candidate, Click::Toggle, &visible);
        self.selection = selection;
        self.activate(active, cx);
    }

    /// ←/→ in a review view. Returns false when the view doesn't take the key.
    pub fn review_step(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        if self.module != Module::Library {
            return false;
        }
        let visible = self.visible_photos();
        match self.library_view {
            LibraryView::Compare => {
                let Some((select, candidate)) = self.review.compare else { return true };
                // The candidate walks through the photos, stepping over the select.
                let mut at = visible.iter().position(|&id| id == candidate).unwrap_or(0) as isize;
                loop {
                    at += delta;
                    match visible.get(at.max(-1) as usize) {
                        Some(&id) if at >= 0 && id != select => {
                            self.set_compare(select, id, self.review.candidate_focused, cx);
                            break;
                        }
                        Some(_) if at >= 0 => continue,
                        _ => break,
                    }
                }
                true
            }
            LibraryView::Survey if self.selection.len() > 1 => {
                let tiles = self.selection.ordered(&visible);
                let at = tiles.iter().position(|&id| id == self.selected).unwrap_or(0) as isize;
                let next = tiles[(at + delta).clamp(0, tiles.len() as isize - 1) as usize];
                self.activate(next, cx);
                true
            }
            _ => false,
        }
    }

    pub fn in_compare(&self) -> bool {
        self.module == Module::Library && self.library_view == LibraryView::Compare && self.review.preview.is_none()
    }

    /// ↑ in Compare: the candidate becomes the select, and the next photo the candidate.
    pub fn compare_make_select(&mut self, cx: &mut Context<Self>) {
        let Some((select, candidate)) = self.review.compare else { return };
        if candidate == select {
            return;
        }
        let visible = self.visible_photos();
        let at = visible.iter().position(|&id| id == candidate).unwrap_or(0);
        let next = visible[at + 1..]
            .iter()
            .chain(visible[..at].iter().rev())
            .copied()
            .find(|&id| id != candidate && id != select)
            .unwrap_or(select);
        self.set_compare(candidate, next, self.review.candidate_focused, cx);
    }

    /// ↓ in Compare: exchange the select and the candidate.
    pub fn compare_swap(&mut self, cx: &mut Context<Self>) {
        if let Some((select, candidate)) = self.review.compare {
            self.set_compare(candidate, select, self.review.candidate_focused, cx);
        }
    }

    /// Tab in Compare: move the keyboard to the other pane.
    pub fn compare_focus_other(&mut self, cx: &mut Context<Self>) {
        if let Some((select, candidate)) = self.review.compare {
            self.set_compare(select, candidate, !self.review.candidate_focused, cx);
        }
    }

    /// / in Survey: drop the active photo out of the survey.
    pub fn survey_remove(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        if self.selection.len() < 2 {
            return;
        }
        let visible = self.visible_photos();
        let mut active = self.selected;
        if id != active {
            // Removing another tile: toggle it out without moving the active photo.
            let mut scratch = id;
            self.selection.click(&mut scratch, id, Click::Toggle, &visible);
        } else {
            self.selection.click(&mut active, id, Click::Toggle, &visible);
            self.activate(active, cx);
        }
        cx.notify();
    }

    pub fn cycle_info(&mut self, cx: &mut Context<Self>) {
        self.review.info = (self.review.info + 1) % 3;
        cx.notify();
    }

    pub fn cycle_lights(&mut self, cx: &mut Context<Self>) {
        self.review.lights = self.review.lights.next();
        let text = match self.review.lights {
            Lights::On => "Lights on",
            Lights::Dim => "Lights dim",
            Lights::Out => "Lights out",
        };
        self.show_notice(text, cx);
    }

    /// F: the active photo alone on black, filling the screen.
    pub fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.review.preview.take() {
            Some(entered_fullscreen) => {
                if entered_fullscreen && window.is_fullscreen() {
                    window.toggle_fullscreen();
                }
                // The arrow keys may have moved on while Compare was covered: start it again
                // from the photo now on show.
                if self.in_compare() {
                    self.enter_library_view(LibraryView::Compare, cx);
                }
            }
            None => {
                if !self.has_photos() {
                    return;
                }
                self.close_retouch(cx);
                let enter = !window.is_fullscreen();
                if enter {
                    window.toggle_fullscreen();
                }
                self.review.preview = Some(enter);
            }
        }
        self.review.view = None;
        cx.notify();
    }

    // ---------------------------------------------------------------- rendering

    /// What the info overlay says about a photo.
    fn info_lines(&self, id: PhotoId) -> Vec<String> {
        let photo = self.catalog.photo(id);
        let fields = match self.review.info {
            1 => self.prefs.value(&crate::settings::INFO_ONE),
            2 => self.prefs.value(&crate::settings::INFO_TWO),
            _ => return Vec::new(),
        };
        let region = self.prefs.region();
        fields.into_iter().filter_map(|field| field.text(photo, region)).collect()
    }

    /// One zoomable pane showing `id`, with its overlays.
    fn render_pane(&mut self, index: usize, id: PhotoId, caption: Option<&'static str>, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let t = theme(cx);
        self.load_pane(index, id, cx);
        let photo = self.catalog.photo(id);
        let info = self.info_lines(id);
        let (rating, flag, label) = (photo.rating, photo.flag, self.catalog.label_index(&photo.label));
        let name = photo.name.clone();
        let focused = self.review.compare.is_some() && (index == 1) == self.review.candidate_focused;
        let in_compare = self.review.compare.is_some();
        let status = (in_compare || rating > 0 || flag != Flag::Unflagged || label.is_some()).then(|| {
            div()
                .absolute()
                .left(px(t.spacing.medium))
                .bottom(px(t.spacing.medium))
                .flex()
                .items_center()
                .gap(px(t.spacing.small))
                .px(px(t.spacing.small))
                .h(px(t.controls.xsmall))
                .rounded(px(t.radii.small))
                .bg(ui::rgba(0x0a0a0a, 0.7))
                .text_color(ui::PHOTO_TEXT)
                .text_size(px(t.typography.caption))
                .when(in_compare, |e| e.child(div().font_family(MONO).child(name)))
                .children(label.map(|l| ui::label_dot(l, 8.0)))
                .when(flag != Flag::Unflagged, |e| {
                    e.child(icon(if flag == Flag::Rejected { Icon::FlagRejected } else { Icon::FlagFilled }, 11.0, ui::PHOTO_TEXT))
                })
                .when(rating > 0, |e| e.child("★".repeat(rating as usize)))
        });
        div()
            .id(("review-pane", index))
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .when(in_compare, |e| {
                e.rounded(px(t.radii.large)).border_2().border_color(if focused { p.text } else { gpui_pre::transparent_black().into() })
            })
            .child(self.review.panes[index].viewport.clone())
            .when_some(caption, |e, caption| {
                e.child(
                    div()
                        .absolute()
                        .top(px(t.spacing.medium))
                        .right(px(t.spacing.medium))
                        .px(px(t.spacing.small))
                        .h(px(t.controls.xsmall))
                        .flex()
                        .items_center()
                        .rounded(px(t.radii.small))
                        .bg(ui::rgba(0x0a0a0a, 0.7))
                        .text_size(px(t.typography.caption))
                        .text_color(if focused { ui::PHOTO_TEXT } else { ui::PHOTO_TEXT_MUTED })
                        .child(caption),
                )
            })
            .when(!info.is_empty(), |e| {
                e.child(
                    div()
                        .absolute()
                        .top(px(t.spacing.medium))
                        .left(px(t.spacing.medium))
                        .p(px(t.spacing.small))
                        .max_w(gpui_pre::relative(0.75))
                        .rounded(px(t.radii.small))
                        .bg(ui::rgba(0x0a0a0a, 0.7))
                        .text_color(ui::PHOTO_TEXT)
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .text_size(px(t.typography.caption))
                        .children(info.into_iter().enumerate().map(|(i, line)| {
                            div().debug_selector({
                                let line = line.clone();
                                move || format!("loupe-info-line-{line}")
                            }).when(i == 0, |e| e.font_family(MONO)).when(i > 0, |e| e.text_color(ui::PHOTO_TEXT_MUTED)).child(line)
                        })),
                )
            })
            .children(status)
            // A click (not a drag) zooms; in Compare it first moves the keyboard to that pane.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, _| this.review.press = Some((index, e.position))),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseUpEvent, window, cx| {
                    // Keep the app's single-key shortcuts working after a press in the viewport.
                    window.focus(&this.focus, cx);
                    let Some((pressed, start)) = this.review.press.take() else { return };
                    let moved = f32::from(e.position.x - start.x).abs() + f32::from(e.position.y - start.y).abs();
                    if pressed != index || moved > 4.0 {
                        return;
                    }
                    if this.review.compare.is_some() && (index == 1) != this.review.candidate_focused {
                        this.compare_focus_other(cx);
                    } else {
                        this.toggle_review_zoom(index, Some(e.position), cx);
                    }
                }),
            )
            .into_any_element()
    }

    fn render_compare(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let t = theme(cx);
        let Some((select, candidate)) = self.review.compare.filter(|(s, c)| self.catalog.contains(*s) && self.catalog.contains(*c))
        else {
            return div().flex_1().into_any_element();
        };
        let action = |label: &'static str, id: &'static str| {
            mkit::button::Button::new(label).id(ui::id(id)).variant(mkit::button::Variant::Ghost).size(mkit::button::Size::Small)
        };
        let bar = div()
            .opacity(self.review.lights.chrome_opacity())
            .flex_none()
            .h(px(t.controls.medium))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(t.spacing.small))
            .text_size(px(t.typography.caption))
            .text_color(p.text_muted)
            .child(Tooltip::new(
                "Swap select and candidate  ↓",
                action("Swap", "compare-swap").on_click(cx.listener(|this, _, _, cx| this.compare_swap(cx))),
            ).id(ui::id("compare-swap-tip")))
            .child(Tooltip::new(
                "Make the candidate the select  ↑",
                action("Make select", "compare-make-select").on_click(cx.listener(|this, _, _, cx| this.compare_make_select(cx))),
            ).id(ui::id("compare-make-select-tip")))
            .child(div().child(if self.review.view.is_some() { "Zoom linked · Z for Fit" } else { "←/→ candidate · Tab other pane · Z zoom" }));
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
                    .gap(px(t.spacing.small))
                    .p(px(t.spacing.small))
                    .child(self.render_pane(0, select, Some("Select"), cx))
                    .child(self.render_pane(1, candidate, Some("Candidate"), cx)),
            )
            .child(bar)
            .child(div().px(px(t.spacing.medium)).opacity(self.review.lights.chrome_opacity())
                .child(self.render_aid_bar(cx)))
            .into_any_element()
    }

    fn render_survey(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let t = theme(cx);
        let ids = self.selected_photos();
        let n = ids.len();
        // A survey larger than the preview cache would continuously evict previews it still needs.
        let use_previews = n <= MAX_PREVIEWS;
        // As close to square as the count allows, wider than tall.
        let columns = ((n as f32).sqrt().ceil() as usize).max(1);
        let removable = n > 1;
        let rows: Vec<AnyElement> = ids
            .chunks(columns)
            .map(|row| {
                let tiles: Vec<AnyElement> = row
                    .iter()
                    .map(|&id| {
                        let image = if use_previews {
                            self.review_image(id, cx).map(|(image, _)| image)
                        } else {
                            self.thumb(id, cx)
                        };
                        let photo = self.catalog.photo(id);
                        let active = id == self.selected;
                        let (rating, flag, label, name) =
                            (photo.rating, photo.flag, self.catalog.label_index(&photo.label), photo.name.clone());
                        div()
                            .id(("survey-tile", id))
                            .group("survey-tile")
                            .relative()
                            .flex_1()
                            .min_w(px(0.0))
                            .min_h(px(0.0))
                            .rounded(px(t.radii.large))
                            .border_2()
                            .border_color(if active { p.text } else { gpui_pre::transparent_black().into() })
                            .overflow_hidden()
                            .cursor_pointer()
                            .bg(ui::PHOTO_SURROUND)
                            .when_some(image, |e, image| {
                                e.child(
                                    img(image)
                                        .size_full()
                                        .object_fit(ObjectFit::Contain)
                                        .when(flag == Flag::Rejected, |i| i.opacity(ui::REJECTED_OPACITY)),
                                )
                            })
                            .child(
                                div()
                                    .absolute()
                                    .left(px(t.spacing.small))
                                    .bottom(px(t.spacing.small))
                                    .flex()
                                    .items_center()
                                    .gap(px(t.spacing.small))
                                    .px(px(t.spacing.small))
                                    .h(px(t.controls.xsmall))
                                    .rounded(px(t.radii.small))
                                    .bg(ui::rgba(0x0a0a0a, 0.7))
                                    .text_color(ui::PHOTO_TEXT)
                                    .text_size(px(t.typography.caption))
                                    .child(div().font_family(MONO).child(name))
                                    .children(label.map(|l| ui::label_dot(l, 8.0)))
                                    .when(flag != Flag::Unflagged, |e| {
                                        e.child(icon(
                                            if flag == Flag::Rejected { Icon::FlagRejected } else { Icon::FlagFilled },
                                            11.0,
                                            ui::PHOTO_TEXT,
                                        ))
                                    })
                                    .when(rating > 0, |e| e.child("★".repeat(rating as usize))),
                            )
                            .when(removable, |e| {
                                e.child(
                                    div().absolute().top(px(t.spacing.small)).right(px(t.spacing.small)).invisible().group_hover("survey-tile", |s| s.visible()).child(
                                        Tooltip::new(
                                            "Remove from the survey  /",
                                            div()
                                                .id(("survey-remove", id))
                                                .size(px(20.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .rounded(px(t.radii.small))
                                                .bg(ui::rgba(0x0a0a0a, 0.8))
                                                .text_color(ui::PHOTO_TEXT)
                                                .child("×")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.survey_remove(id, cx);
                                                })),
                                        )
                                        .id(ui::id(&format!("survey-remove-{id}-tip"))),
                                    ),
                                )
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                window.focus(&this.focus, cx);
                                this.activate(id, cx);
                            }))
                            .into_any_element()
                    })
                    .collect();
                div().flex_1().min_h(px(0.0)).flex().gap(px(t.spacing.small)).children(tiles).into_any_element()
            })
            .collect();
        div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .p(px(t.spacing.small))
            .children(rows)
            .when(n == 1, |e| {
                e.child(
                    div()
                        .flex_none()
                        .text_size(px(t.typography.caption))
                        .text_color(p.text_muted)
                        .child(format!("Survey shows the selected photos. Select several in the grid ({}- or {}-click), then press {}.",
                            key_label("secondary"), key_label("shift"), Command::ShowSurvey.label(cx))),
                )
            })
            .into_any_element()
    }

    /// The body of the Loupe, Compare or Survey view.
    pub fn render_review_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        if self.review.preview.is_some() {
            // The full-screen preview has the loupe pane.
            return div().flex_1().into_any_element();
        }
        match self.library_view {
            LibraryView::Compare => self.render_compare(cx),
            LibraryView::Survey => self.render_survey(cx),
            _ => {
                let surround = self.prefs.value(&crate::settings::LOUPE_SURROUND);
                div()
                    .debug_selector(move || format!("library-surround-{}", surround.id()))
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .flex_col()
                    .bg(surround.color())
                    .p(px(t.spacing.small))
                    .child(self.render_pane(0, self.selected, None, cx))
                    .child(div().opacity(self.review.lights.chrome_opacity()).child(self.render_aid_bar(cx)))
                    .into_any_element()
            }
        }
    }

    /// The full-screen preview: the active photo on black, over everything.
    pub fn render_preview_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.review.preview?;
        if !self.has_photos() || self.photo().exif.video.is_some() {
            return None;
        }
        // Compare's bookkeeping doesn't apply here: one pane, the active photo.
        let compare = self.review.compare.take();
        let pane = self.render_pane(0, self.selected, None, cx);
        self.review.compare = compare;
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .bg(gpui_pre::black())
                .child(pane)
                .into_any_element(),
        )
    }

    /// The icon buttons for the three review views, for the Library toolbar.
    pub(crate) fn review_view_buttons(&self) -> [(LibraryView, Icon, &'static str, Command); 3] {
        [
            (LibraryView::Loupe, Icon::ViewLoupe, "Loupe view", Command::ShowLoupe),
            (LibraryView::Compare, Icon::ViewCompare, "Compare view", Command::ShowCompare),
            (LibraryView::Survey, Icon::ViewSurvey, "Survey view", Command::ShowSurvey),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn centre_of(transform: ViewTransform, content: (f32, f32), pane: (f32, f32)) -> (f32, f32) {
        let c = transform.screen_to_world(point(pane.0 / 2.0, pane.1 / 2.0));
        (c.x / content.0, c.y / content.1)
    }

    /// The shared view puts the same point of each photo at the centre of its pane, at the same
    /// magnification over Fit, whatever the photos' sizes and the panes' shapes.
    #[test]
    fn compare_panes_stay_in_sync() {
        let landscape = ((1800.0, 1200.0), (620.0, 500.0));
        let portrait = ((1200.0, 1800.0), (580.0, 500.0));
        let view = View { closer: 3.0, centre: (0.3, 0.7) };
        for (content, pane) in [landscape, portrait] {
            let fit = transform_for(None, content, pane).unwrap();
            let t = transform_for(Some(view), content, pane).unwrap();
            assert!((t.scale / fit.scale - 3.0).abs() < 1e-4);
            let c = centre_of(t, content, pane);
            assert!((c.0 - 0.3).abs() < 1e-4 && (c.1 - 0.7).abs() < 1e-4, "{c:?}");
        }
        // A pan in one pane becomes a view that moves the other by the same share of its photo.
        let (content, pane) = landscape;
        let panned = transform_for(Some(view), content, pane).unwrap().panned(-90.0, 40.0);
        let shared = view_from(panned, content, pane).unwrap();
        let other = transform_for(Some(shared), portrait.0, portrait.1).unwrap();
        let (a, b) = (centre_of(panned, content, pane), centre_of(other, portrait.0, portrait.1));
        assert!((a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4, "{a:?} vs {b:?}");
    }

    #[test]
    fn fit_is_the_absence_of_a_view() {
        let (content, pane) = ((1800.0, 1200.0), (620.0, 500.0));
        let fit = transform_for(None, content, pane).unwrap();
        assert_eq!(view_from(fit, content, pane), None);
        // Zooming out past Fit is still Fit.
        assert_eq!(view_from(fit.zoomed_at(point(310.0, 250.0), 0.5), content, pane), None);
        let closer = view_from(fit.zoomed_at(point(310.0, 250.0), 2.0), content, pane).unwrap();
        assert!((closer.closer - 2.0).abs() < 1e-4 && (closer.centre.0 - 0.5).abs() < 1e-3);
    }

    #[test]
    fn lights_cycle_on_dim_out() {
        assert_eq!(Lights::On.next().next().next(), Lights::On);
        assert_eq!((Lights::Dim.chrome_opacity(), Lights::Out.chrome_opacity()), (0.2, 0.0));
    }
}
