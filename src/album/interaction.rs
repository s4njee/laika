//! Album editing gestures. Pointer previews never write to the catalog.

use std::{collections::HashSet, rc::Rc};

use gpui_pre::{Bounds, Context, Modifiers, Pixels, Point, point, px};

use super::{
    Album,
    layout::{Breakpoint, Grid, MAX_ROWS, Rect, Span, Width},
    module::TrayFilter,
    page::STUDIO,
};
use crate::{
    app::{Laika, Module},
    catalog::{Catalog, PhotoId},
};

#[derive(Clone, Copy)]
pub(super) struct GridFrame {
    pub bounds: Bounds<Pixels>,
    pub scale: f32,
}

impl GridFrame {
    fn point(self, at: Point<Pixels>) -> (f32, f32) {
        let offset = at - self.bounds.origin;
        (
            offset.x.as_f32() / self.scale,
            offset.y.as_f32() / self.scale,
        )
    }
}

#[derive(Clone, Copy)]
pub(super) enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::TopLeft => "nw",
            Self::TopRight => "ne",
            Self::BottomLeft => "sw",
            Self::BottomRight => "se",
        }
    }

    pub fn accessible_name(self) -> &'static str {
        match self {
            Self::TopLeft => "Top left resize handle",
            Self::TopRight => "Top right resize handle",
            Self::BottomLeft => "Bottom left resize handle",
            Self::BottomRight => "Bottom right resize handle",
        }
    }

    pub fn left(self) -> bool {
        matches!(self, Self::TopLeft | Self::BottomLeft)
    }
    pub fn top(self) -> bool {
        matches!(self, Self::TopLeft | Self::TopRight)
    }
}

#[derive(Clone)]
pub(super) struct Overlay {
    pub cells: Vec<Rect>,
    pub badge: Option<String>,
}

#[derive(Default)]
pub(super) struct Gesture {
    pub overlay: Option<Overlay>,
    drop: Option<(Rc<[PhotoId]>, usize)>,
    resize: Option<Resize>,
}

impl Gesture {
    pub fn active(&self) -> bool {
        self.resize.is_some() || self.drop.is_some()
    }
}

struct Resize {
    photo: PhotoId,
    start: Point<Pixels>,
    corner: Corner,
    scale: f32,
    grid: Grid,
    original: Span,
    candidate: Span,
    aspect: f32,
}

impl Resize {
    fn span(&self, at: Point<Pixels>, shift: bool) -> Span {
        let delta = at - self.start;
        resize_span(
            self.grid,
            self.original,
            self.aspect,
            (delta.x.as_f32().abs() + delta.y.as_f32().abs()) >= 3.0,
            (
                delta.x.as_f32() / self.scale * if self.corner.left() { -1.0 } else { 1.0 },
                delta.y.as_f32() / self.scale * if self.corner.top() { -1.0 } else { 1.0 },
            ),
            shift,
        )
    }
}

impl Laika {
    pub(crate) fn can_arrange_album(&self) -> bool {
        self.module == Module::Album && self.album_workspace.breakpoint == Breakpoint::Desktop
    }

    pub(crate) fn album_gesture_active(&self) -> bool {
        self.module == Module::Album
            && (self.album_workspace.canvas.gesture.active() || self.album_focal_active())
    }

    pub(crate) fn cancel_album_gesture(&mut self, cx: &mut Context<Self>) -> bool {
        let state = &mut self.album_workspace.canvas.gesture;
        if state.active() {
            *state = Gesture::default();
            cx.notify();
            true
        } else {
            false
        }
    }

    pub(super) fn preview_album_drop(
        &mut self,
        photos: Rc<[PhotoId]>,
        at: Point<Pixels>,
        inside: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = inside.then(|| self.album_drop_index(&photos, at)).flatten() else {
            self.cancel_album_gesture(cx);
            return;
        };
        let state = &self.album_workspace.canvas.gesture;
        if state
            .drop
            .as_ref()
            .is_some_and(|(ids, old)| *old == index && ids.as_ref() == photos.as_ref())
        {
            return;
        }
        let overlay = self.active_album().and_then(|album| {
            let mut draft = album.clone();
            for &id in photos.iter() {
                if self.catalog.contains(id) && draft.cell(id).is_none() {
                    draft.cells.push(super::Cell::new(id, false));
                }
            }
            draft
                .place_block(&photos, index)
                .then(|| overlay(&draft, &self.catalog, &photos, false, cx))
        });
        self.album_workspace.canvas.gesture = Gesture {
            drop: Some((photos, index)),
            overlay,
            resize: None,
        };
        cx.notify();
    }

    fn album_drop_index(&self, photos: &[PhotoId], at: Point<Pixels>) -> Option<usize> {
        if !self.can_arrange_album() {
            return None;
        }
        let canvas = &self.album_workspace.canvas;
        let frame = canvas.measured.get()?;
        let geometry = canvas.geometry()?;
        Some(insertion_index(
            &geometry.cells,
            geometry.height,
            photos,
            frame.point(at),
        ))
    }

    pub(super) fn finish_album_drop(
        &mut self,
        photos: &[PhotoId],
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let index = self.album_drop_index(photos, at);
        self.cancel_album_gesture(cx);
        let Some(index) = index else { return };
        self.place_album_block(photos, index, cx);
    }

    fn place_album_block(&mut self, photos: &[PhotoId], index: usize, cx: &mut Context<Self>) {
        let photos: Vec<_> = photos
            .iter()
            .copied()
            .filter(|&id| self.catalog.contains(id))
            .collect();
        if photos.is_empty() {
            return;
        }
        let label = if self.active_album().is_some_and(|album| {
            photos
                .iter()
                .all(|&id| album.cell(id).is_some_and(|cell| cell.placed))
        }) {
            "move album photos"
        } else {
            "place album photos"
        };
        if self.edit_album(label, cx, |catalog, album_id| {
            catalog.add_to_collection(album_id, &photos);
            catalog
                .albums
                .get_mut(album_id)
                .is_some_and(|album| album.place_block(&photos, index))
        }) {
            if !photos.contains(&self.selected) {
                self.select(photos[0], cx);
            }
            self.expand_album_photo(cx);
        }
    }

    pub(super) fn begin_album_resize(
        &mut self,
        photo: PhotoId,
        corner: Corner,
        start: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if !self.can_arrange_album() {
            return;
        }
        let Some(album) = self.active_album() else {
            return;
        };
        let Some(cell) = album.cell(photo).filter(|cell| cell.placed) else {
            return;
        };
        let Some(frame) = self.album_workspace.canvas.measured.get() else {
            return;
        };
        let span = album.span_for(cell);
        let resize = Resize {
            photo,
            start,
            corner,
            scale: frame.scale,
            grid: album.grid,
            original: span,
            candidate: span,
            aspect: self.catalog.photo(photo).display_aspect(),
        };
        let preview = overlay(album, &self.catalog, &[photo], true, cx);
        self.album_workspace.canvas.gesture = Gesture {
            resize: Some(resize),
            overlay: Some(preview),
            drop: None,
        };
        if !self.is_selected(photo) {
            self.select(photo, cx);
        }
        cx.notify();
    }

    pub(crate) fn drag_album_resize(
        &mut self,
        at: Point<Pixels>,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let Some(resize) = &self.album_workspace.canvas.gesture.resize else {
            return;
        };
        let span = resize.span(at, modifiers.shift);
        if span == resize.candidate {
            return;
        }
        let photo = resize.photo;
        let Some(mut draft) = self.active_album().cloned() else {
            return;
        };
        draft.set_span(photo, span);
        let state = &mut self.album_workspace.canvas.gesture;
        state.resize.as_mut().unwrap().candidate = span;
        state.overlay = Some(overlay(&draft, &self.catalog, &[photo], true, cx));
        cx.notify();
    }

    pub(crate) fn finish_album_pointer(
        &mut self,
        at: Point<Pixels>,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let Some(resize) = self.album_workspace.canvas.gesture.resize.take() else {
            self.cancel_album_gesture(cx);
            return;
        };
        self.album_workspace.canvas.gesture = Gesture::default();
        let span = resize.span(at, modifiers.shift);
        if self.can_arrange_album() && span != resize.original {
            self.edit_album("resize album photo", cx, |catalog, id| {
                catalog
                    .albums
                    .get_mut(id)
                    .is_some_and(|album| album.set_span(resize.photo, span))
            });
        }
        cx.notify();
    }

    pub(super) fn edit_album(
        &mut self,
        label: &'static str,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Catalog, &str) -> bool,
    ) -> bool {
        self.edit_album_grouped(label, None, cx, edit)
    }

    pub(super) fn edit_album_grouped(
        &mut self,
        label: &'static str,
        group: Option<crate::undo::Group>,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Catalog, &str) -> bool,
    ) -> bool {
        if self.module != Module::Album {
            return false;
        }
        let Some(id) = self.active_album().map(|album| album.collection.clone()) else {
            return false;
        };
        let before = self.catalog_before();
        if !edit(&mut self.catalog, &id) {
            return false;
        }
        self.catalog.invalidate_queries();
        self.record_catalog_and_photos(before, label, [], group);
        self.catalog_dirty = true;
        self.save_now(cx);
        cx.notify();
        true
    }

    pub(super) fn selected_album_photos(&self) -> Vec<PhotoId> {
        self.active_album()
            .into_iter()
            .flat_map(|album| album.cells.iter())
            .map(|cell| cell.photo)
            .filter(|&photo| self.is_selected(photo))
            .collect()
    }

    pub(super) fn click_album_card(
        &mut self,
        id: PhotoId,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let Some(album) = self.active_album() else {
            return;
        };
        let order: Vec<_> = album
            .cells
            .iter()
            .filter(|cell| cell.placed)
            .map(|cell| cell.photo)
            .collect();
        self.click_photo_in_order(id, modifiers, &order, cx);
    }

    pub(crate) fn album_has_placed_selection(&self) -> bool {
        self.active_album().is_some_and(|album| {
            album
                .cells
                .iter()
                .any(|cell| cell.placed && self.is_selected(cell.photo))
        })
    }

    pub(crate) fn album_has_unplaced_selection(&self) -> bool {
        self.active_album().is_some_and(|album| {
            album
                .cells
                .iter()
                .any(|cell| !cell.placed && self.is_selected(cell.photo))
        })
    }

    pub(crate) fn place_album_selection(&mut self, cx: &mut Context<Self>) {
        if !self.can_arrange_album() {
            return;
        }
        let Some(album) = self.active_album() else {
            return;
        };
        let photos: Vec<_> = album
            .cells
            .iter()
            .filter(|cell| !cell.placed && self.is_selected(cell.photo))
            .map(|cell| cell.photo)
            .collect();
        self.place_album_block(&photos, album.placed_count(), cx);
    }

    pub(crate) fn move_album_selection(&mut self, later: bool, cx: &mut Context<Self>) {
        if !self.can_arrange_album() {
            return;
        }
        let Some(album) = self.active_album() else {
            return;
        };
        let placed: Vec<_> = album
            .cells
            .iter()
            .filter(|cell| cell.placed)
            .map(|cell| cell.photo)
            .collect();
        let photos: Vec<_> = placed
            .iter()
            .copied()
            .filter(|&photo| self.is_selected(photo))
            .collect();
        let selected: HashSet<_> = photos.iter().copied().collect();
        let boundary = if later {
            placed
                .iter()
                .rposition(|photo| selected.contains(photo))
                .map(|index| index + 1)
        } else {
            placed
                .iter()
                .position(|photo| selected.contains(photo))
                .and_then(|index| index.checked_sub(1))
        };
        if let Some(boundary) = boundary.filter(|&index| index < placed.len()) {
            let index = placed[..boundary]
                .iter()
                .filter(|photo| !selected.contains(photo))
                .count()
                + usize::from(later);
            self.place_album_block(&photos, index, cx);
        }
    }

    pub(crate) fn unplace_album_selection(&mut self, cx: &mut Context<Self>) {
        if !self.can_arrange_album() {
            return;
        }
        let photos = self.selected_album_photos();
        self.edit_album("unplace album photos", cx, |catalog, id| {
            let album = catalog.albums.get_mut(id).unwrap();
            photos
                .iter()
                .fold(false, |changed, &photo| album.unplace(photo) || changed)
        });
    }

    pub(crate) fn remove_album_selection(&mut self, cx: &mut Context<Self>) {
        if !self.can_arrange_album() {
            return;
        }
        let photos = self.selected_album_photos();
        if self.edit_album("remove photos from album", cx, |catalog, id| {
            catalog.remove_from_collection(id, &photos) > 0
        }) {
            self.reconcile_album_selection(cx);
        }
    }

    pub(crate) fn resize_album_selection(&mut self, x: i32, y: i32, cx: &mut Context<Self>) {
        if !self.can_arrange_album() {
            return;
        }
        let photos = self.selected_album_photos();
        self.edit_album("resize album photos", cx, |catalog, id| {
            let album = catalog.albums.get_mut(id).unwrap();
            let grid = album.grid.clamped();
            let columns = grid.columns;
            let mut changed = false;
            for photo in photos {
                if let Some(cell) = album.cell(photo).filter(|cell| cell.placed) {
                    let original = album.span_for(cell);
                    let (w, h) = original.on(columns, columns);
                    let width = (i32::from(w) + x).clamp(1, i32::from(columns)) as u8;
                    let height = (i32::from(h) + y).clamp(1, i32::from(MAX_ROWS)) as u8;
                    let span = desktop_span(original, columns, (width, height));
                    if span != original {
                        changed |= album.set_span(photo, span);
                    }
                }
            }
            changed
        });
    }

    /// Move to the closest card in the requested direction. If the active photo is
    /// unplaced, or there is no card in that direction, the caller can use tray order.
    pub(crate) fn navigate_album(&mut self, x: i32, y: i32, cx: &mut Context<Self>) -> bool {
        if self.module != Module::Album || self.album_workspace.filter == TrayFilter::MissingAlt {
            return false;
        }
        let Some(geometry) = self.album_workspace.canvas.geometry() else {
            return false;
        };
        let Some((_, active)) = geometry.cells.iter().find(|(id, _)| *id == self.selected) else {
            return false;
        };
        let center = |r: &Rect| (r.x + r.width / 2.0, r.y + r.height / 2.0);
        let origin = center(active);
        let next = geometry
            .cells
            .iter()
            .filter_map(|(id, rect)| {
                let at = center(rect);
                let (dx, dy) = (at.0 - origin.0, at.1 - origin.1);
                let (forward, across) = if x != 0 {
                    (dx * x as f32, dy)
                } else {
                    (dy * y as f32, dx)
                };
                let overlaps = if x != 0 {
                    active.y < rect.y + rect.height && rect.y < active.y + active.height
                } else {
                    active.x < rect.x + rect.width && rect.x < active.x + active.width
                };
                (forward > 0.01).then_some((*id, !overlaps, forward.hypot(across)))
            })
            .min_by(|a, b| a.1.cmp(&b.1).then(a.2.total_cmp(&b.2)));
        if let Some((id, _, _)) = next {
            self.select(id, cx);
            self.reveal_album_card(id);
            true
        } else {
            false
        }
    }

    fn reveal_album_card(&mut self, id: PhotoId) {
        let canvas = &mut self.album_workspace.canvas;
        let (Some(geometry), Some(frame)) = (canvas.geometry(), canvas.measured.get()) else {
            return;
        };
        let Some((_, tile)) = geometry.cells.iter().find(|(photo, _)| *photo == id) else {
            return;
        };
        let bounds = canvas.scroll.bounds();
        let offset = canvas.scroll.offset();
        let x = frame.bounds.left() + px(tile.x * frame.scale);
        let y = frame.bounds.top() + px(tile.y * frame.scale);
        let nearest = |start: Pixels, length: Pixels, left: Pixels, right: Pixels| {
            if start < left {
                left - start
            } else if start + length > right {
                (right - start - length).max(left - start)
            } else {
                px(0.0)
            }
        };
        let horizontal = if geometry.scrolls_sideways {
            let viewport = canvas.filmstrip.bounds();
            let offset = canvas.filmstrip.offset();
            canvas.filmstrip.set_offset(
                offset
                    + point(
                        nearest(
                            x,
                            px(tile.width * frame.scale),
                            viewport.left(),
                            viewport.right(),
                        ),
                        px(0.0),
                    ),
            );
            px(0.0)
        } else {
            nearest(
                x,
                px(tile.width * frame.scale),
                bounds.left(),
                bounds.right(),
            )
        };
        canvas.scroll.set_offset(
            offset
                + point(
                    horizontal,
                    nearest(
                        y,
                        px(tile.height * frame.scale),
                        bounds.top(),
                        bounds.bottom(),
                    ),
                ),
        );
    }
}

fn overlay(album: &Album, catalog: &Catalog, photos: &[PhotoId], resizing: bool, cx: &gpui_pre::App) -> Overlay {
    let layout = album.layout(catalog, Breakpoint::Desktop);
    let width = STUDIO.content_width(Breakpoint::Desktop);
    let items = album.items(catalog);
    let story = (!album.story.is_empty()).then(|| super::canvas::desktop_story_geometry(album, &items, cx));
    let cells = photos.iter().filter_map(|&id| match &story {
        Some(geometry) => geometry.cells.iter().find(|(photo, _)| *photo == id).map(|(_, rect)| *rect),
        None => layout.find(id).map(|item| layout.rect(item, width)),
    }).collect();
    let badge = resizing
        .then(|| {
            let item = layout.find(photos[0])?;
            let rect = layout.rect(item, width);
            Some(format!(
                "{} × {} · {:.0} × {:.0}",
                item.columns, item.rows, rect.width, rect.height
            ))
        })
        .flatten();
    Overlay { cells, badge }
}

fn insertion_index(
    cells: &[(PhotoId, Rect)],
    height: f32,
    photos: &[PhotoId],
    at: (f32, f32),
) -> usize {
    if at.1 >= height {
        return cells.iter().filter(|(id, _)| !photos.contains(id)).count();
    }
    let distance = |rect: Rect| {
        let dx = (rect.x - at.0).max(at.0 - rect.x - rect.width).max(0.0);
        let dy = (rect.y - at.1).max(at.1 - rect.y - rect.height).max(0.0);
        dx * dx + dy * dy
    };
    let Some((nearest, (_, tile))) = cells
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| distance(a.1).total_cmp(&distance(b.1)))
    else {
        return 0;
    };
    let after =
        at.1 >= tile.y + tile.height || (at.1 >= tile.y && at.0 >= tile.x + tile.width * 0.5);
    cells[..nearest + usize::from(after)]
        .iter()
        .filter(|(id, _)| !photos.contains(id))
        .count()
}

fn resize_span(
    grid: Grid,
    original: Span,
    aspect: f32,
    moved: bool,
    delta: (f32, f32),
    lock: bool,
) -> Span {
    if !moved {
        return original;
    }
    let grid = grid.clamped();
    let columns = grid.columns;
    let width = STUDIO.content_width(Breakpoint::Desktop);
    let col = (width - f32::from(columns - 1) * grid.gutter) / f32::from(columns);
    let pitch = (col + grid.gutter, col * grid.row_ratio + grid.gutter);
    let (start_w, start_h) = original.on(columns, columns);
    let snap =
        |value: f32, pitch: f32, max: u8| (value / pitch).round().clamp(1.0, f32::from(max)) as u8;
    let mut wanted = (
        snap(f32::from(start_w) * pitch.0 + delta.0, pitch.0, columns),
        snap(f32::from(start_h) * pitch.1 + delta.1, pitch.1, MAX_ROWS),
    );
    if lock && aspect.is_finite() && aspect > 0.0 && wanted != (start_w, start_h) {
        // Keep the dominant adjustment and infer the other axis from the developed
        // photo's aspect. Quantize again because spans always occupy whole cells.
        let desired_w = f32::from(wanted.0) * pitch.0 - grid.gutter;
        let desired_h = f32::from(wanted.1) * pitch.1 - grid.gutter;
        let max_w = f32::from(columns) * pitch.0 - grid.gutter;
        let max_h = f32::from(MAX_ROWS) * pitch.1 - grid.gutter;
        let adjusted_w = if delta.0.abs() / pitch.0 >= delta.1.abs() / pitch.1 {
            desired_w
        } else {
            desired_h * aspect
        };
        let adjusted_w = adjusted_w.min(max_w).min(max_h * aspect);
        wanted = (
            snap(adjusted_w + grid.gutter, pitch.0, columns),
            snap(adjusted_w / aspect + grid.gutter, pitch.1, MAX_ROWS),
        );
    }
    desktop_span(original, columns, wanted)
}

fn desktop_span(base: Span, columns: u8, (width, height): (u8, u8)) -> Span {
    if base.on(columns, columns) == (width, height) {
        base
    } else if base.width == Width::Full && width == columns {
        Span::full(height)
    } else {
        Span::new(width, height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_uses_the_nearest_card_and_excludes_the_moving_block() {
        let card = |x, y| Rect {
            x,
            y,
            width: 100.0,
            height: 100.0,
        };
        let cells = [
            (1, card(0.0, 0.0)),
            (2, card(110.0, 0.0)),
            (3, card(0.0, 110.0)),
            (4, card(110.0, 110.0)),
        ];
        assert_eq!(insertion_index(&cells, 210.0, &[1], (200.0, 140.0)), 3);
        assert_eq!(insertion_index(&cells, 210.0, &[4], (25.0, 25.0)), 0);
        assert_eq!(insertion_index(&cells, 210.0, &[2, 3], (50.0, 250.0)), 2);
    }

    #[test]
    fn resize_snaps_to_spans_and_shift_follows_the_photo_aspect() {
        let grid = Grid::default();
        assert_eq!(
            resize_span(grid, Span::ONE, 1.0, true, (400.0, 0.0), false),
            Span::new(2, 1)
        );
        assert_eq!(
            resize_span(grid, Span::ONE, 1.0, true, (400.0, 0.0), true),
            Span::new(2, 2)
        );
        assert_eq!(
            resize_span(grid, Span::ONE, 2.0, true, (400.0, 0.0), true),
            Span::new(2, 1)
        );
        assert_eq!(desktop_span(Span::full(1), 3, (3, 2)), Span::full(2));
        assert_eq!(desktop_span(Span::new(6, 2), 3, (3, 2)), Span::new(6, 2));
    }
}
