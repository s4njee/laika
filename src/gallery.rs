//! Gallery: the Library without chrome. Photos fill the window edge to edge in justified rows that
//! keep each photo's shape. Esc returns to the grid; `=` and `-` change the row height.

use std::collections::HashMap;
use std::{rc::Rc, sync::Arc};

use gpui_pre::{
    ClickEvent, Context, Div, IntoElement, ObjectFit, RenderImage, Stateful, Window, div, img, prelude::*, px,
    uniform_list,
};

use crate::shortcuts::Command;
use crate::app::Laika;
use crate::catalog::PhotoId;
use crate::ui::{self, palette, rgba, theme};

/// The gutter between gallery photos.
pub const GAP: f32 = 2.0;
pub const MIN_ROW_HEIGHT: f32 = 120.0;
pub const MAX_ROW_HEIGHT: f32 = 480.0;

/// Justified rows: each row is `(photo, width)` pairs at a common height.
pub struct GalleryLayout {
    key: u64,
    pub rows: Rc<Vec<Vec<(PhotoId, f32)>>>,
    pub row_of: HashMap<PhotoId, usize>,
}

/// Lay out photos (with their aspect ratios) in rows of `height` that fill `width` exactly, except
/// the last row, which keeps natural widths. Rows close as soon as they reach the width, so
/// photos are only ever narrowed (cropped slightly at the sides), never stretched.
pub fn justify(photos: &[(PhotoId, f32)], width: f32, height: f32, gap: f32) -> Vec<Vec<(PhotoId, f32)>> {
    let mut rows = Vec::new();
    let mut row: Vec<(PhotoId, f32)> = Vec::new();
    let mut natural = 0.0;
    for &(id, aspect) in photos {
        let w = (aspect.clamp(0.25, 4.0) * height).min(width);
        row.push((id, w));
        natural += w;
        let gaps = gap * (row.len() - 1) as f32;
        if natural + gaps >= width {
            let scale = (width - gaps) / natural;
            rows.push(row.drain(..).map(|(id, w)| (id, w * scale)).collect());
            natural = 0.0;
        }
    }
    if !row.is_empty() {
        rows.push(row);
    }
    rows
}

/// Aspect ratio from the catalog's "W × H" dimensions, 3:2 when unknown.

fn hash_ids(ids: &[PhotoId], extra: [u64; 2]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for v in ids.iter().map(|&id| id as u64).chain(extra) {
        h = (h ^ v).wrapping_mul(0x0100_0000_01b3);
    }
    h
}

impl Laika {
    /// The justified layout for the visible photos at `width`, cached until either changes.
    pub fn gallery_layout(&mut self, visible: &[PhotoId], width: f32) -> &GalleryLayout {
        let height = self.gallery_row_height;
        let key = hash_ids(visible, [width.round() as u64, height.round() as u64]);
        if self.gallery.as_ref().is_none_or(|g| g.key != key) {
            let photos: Vec<(PhotoId, f32)> =
                visible.iter().map(|&id| (id, self.catalog.photo(id).display_aspect())).collect();
            let rows = justify(&photos, width, height, GAP);
            let row_of = rows
                .iter()
                .enumerate()
                .flat_map(|(r, row)| row.iter().map(move |&(id, _)| (id, r)))
                .collect();
            self.gallery = Some(GalleryLayout { key, rows: Rc::new(rows), row_of });
        }
        self.gallery.as_ref().expect("layout just built")
    }

    pub fn render_gallery(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let visible = self.visible_photos();
        let width = f32::from(window.viewport_size().width);
        let rows = self.gallery_layout(&visible, width).rows.clone();
        if std::mem::take(&mut self.reveal_pending) {
            self.reveal_selection();
        }
        let height = self.gallery_row_height;
        let list = uniform_list(
            "gallery-rows",
            rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                range
                    .map(|r| {
                        let tiles: Vec<_> = rows[r]
                            .iter()
                            .map(|&(id, w)| this.photo_tile(id, cx).w(px(w)).h(px(height)).flex_none())
                            .collect();
                        div().flex().gap(px(GAP)).pb(px(GAP)).children(tiles)
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.gallery_scroll)
        .size_full();
        div()
            .id("gallery")
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .bg(ui::PHOTO_SURROUND)
            .child(list)
            .when(self.gallery_hint, |e| {
                e.child(
                    div()
                        .absolute()
                        .bottom(px(t.spacing.xlarge))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(t.spacing.medium))
                                .py(px(t.spacing.small))
                                .rounded(px(t.radii.pill))
                                .bg(rgba(0x0a0a0a, 0.8))
                                .text_size(px(t.typography.caption))
                                .text_color(ui::PHOTO_TEXT)
                                .child(format!("Gallery · {} to exit · {} full screen · {} and {} resize", Command::ExitGallery.label(cx),
                                    Command::FullScreenPreview.label(cx), Command::LargerPhotos.label(cx), Command::SmallerPhotos.label(cx))),
                        ),
                )
            })
    }

    /// A chromeless photo: just the image, an outline when selected, and click handling.
    pub fn photo_tile(&mut self, id: PhotoId, cx: &mut Context<Self>) -> Stateful<Div> {
        let image = self.thumb(id, cx);
        self.photo_tile_with_image(id, image, cx)
    }

    pub(crate) fn photo_tile_with_image(&mut self, id: PhotoId, image: Option<Arc<RenderImage>>, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = palette(cx);
        let t = theme(cx);
        let failed = self.thumb_failed.contains_key(&id);
        let stack_badge = self.stack_badge(id, cx);
        let active = id == self.selected;
        let selected = self.is_selected(id);
        let (rejected, label) = {
            let photo = self.catalog.photo(id);
            (photo.rejected(), self.catalog.label_index(&photo.label))
        };
        let tile = div()
            .id(("tile", id))
            .relative()
            .overflow_hidden()
            .bg(ui::PHOTO_SURROUND)
            .cursor_pointer()
            .when_some(image, |e, image| {
                e.child(
                    img(image)
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .when(rejected, |i| i.opacity(crate::ui::REJECTED_OPACITY)),
                )
            })
            .when_some(label, |e, index| {
                e.child(div().absolute().left(px(6.0)).bottom(px(6.0)).child(crate::ui::label_dot(index, 9.0)))
            })
            .when(failed, |e| {
                e.child(
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(t.typography.caption))
                        .text_color(p.text_muted)
                        .child("Can't read this file"),
                )
            })
            .when(selected, |e| {
                // The active photo gets the bright frame; the rest of a multi-selection a
                // quieter one over a light wash.
                e.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_2()
                        .border_color(if active { p.text } else { p.text_muted })
                        .when(!active, |e| e.bg(rgba(0xffffff, 0.14))),
                )
            })
            .children(stack_badge)
            .on_mouse_down(gpui_pre::MouseButton::Right, cx.listener(move |this, e: &gpui_pre::MouseDownEvent, window, cx| {
                this.photo_context_menu(id, e.position, window, cx);
            }))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                if this.painting_keywords() { return; }
                let modifiers = e.modifiers();
                this.click_photo(id, modifiers, cx);
                if e.click_count() >= 2 && !modifiers.secondary() && !modifiers.shift {
                    this.open_library_photo(this.prefs.value(&crate::settings::DOUBLE_CLICK_OPENS), cx);
                }
            }));
        self.keyword_paint_tile(tile, id, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_fill_the_width_and_the_last_row_keeps_natural_widths() {
        let photos: Vec<(PhotoId, f32)> = (0..10).map(|i| (i, if i % 3 == 0 { 0.75 } else { 1.5 })).collect();
        let rows = justify(&photos, 1000.0, 200.0, 2.0);
        assert_eq!(rows.iter().map(Vec::len).sum::<usize>(), 10);
        for row in &rows[..rows.len() - 1] {
            let total: f32 = row.iter().map(|(_, w)| w).sum::<f32>() + 2.0 * (row.len() - 1) as f32;
            assert!((total - 1000.0).abs() < 0.01, "row width {total}");
            // Never stretched past natural width.
            assert!(row.iter().all(|&(id, w)| w <= photos[id].1 * 200.0 + 0.01));
        }
        let last = rows.last().unwrap();
        assert!(last.iter().all(|&(id, w)| (w - photos[id].1 * 200.0).abs() < 0.01));
    }

    #[test]
    fn a_panorama_never_overflows_the_window() {
        let rows = justify(&[(0, 1.5), (1, 8.0), (2, 1.5)], 600.0, 200.0, 2.0);
        assert!(rows.iter().flatten().all(|&(_, w)| w <= 600.0));
        let first: f32 = rows[0].iter().map(|(_, w)| w).sum::<f32>() + 2.0 * (rows[0].len() - 1) as f32;
        assert!((first - 600.0).abs() < 0.01);
    }

}
