//! Horizontally virtualized filmstrip with a continuous scroll extent.

use std::{ops::Range, rc::Rc};

use gpui_pre::{
    AnyElement, ClickEvent, Context, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ObjectFit, ScrollWheelEvent, Window, div, img, prelude::*, px,
};

use crate::app::{Laika, LibraryView, Module};
use crate::catalog::{Flag, PhotoId, Source};
use crate::develop_help as help;
use crate::ui::{self, MONO, layout, palette, theme};
use crate::workspace::Edge;

#[derive(Default)]
pub(crate) struct Filmstrip {
    offset: f32,
    selection: Option<(Rc<[PhotoId]>, PhotoId, Option<usize>)>,
    scope: Option<(u64, Module, Source)>,
    geometry: Geometry,
    grab: Option<f32>,
}

#[derive(Clone, Copy, Default)]
struct Geometry {
    width: f32,
    pitch: f32,
    pad: f32,
    count: usize,
}

impl Geometry {
    fn extent(self) -> f32 {
        self.count as f32 * self.pitch + 2.0 * self.pad
    }

    fn limit(self) -> f32 {
        (self.extent() - self.width).max(0.0)
    }

    fn range(self, offset: f32) -> Range<usize> {
        // One extra cell on either edge covers clips and fractionally sized display pixels.
        let start = (((offset - self.pad).max(0.0) / self.pitch) as usize).saturating_sub(1);
        let end = (((offset + self.width - self.pad).max(0.0) / self.pitch).ceil() as usize + 1)
            .min(self.count);
        start.min(end)..end
    }

    fn reveal(self, offset: f32, index: usize) -> f32 {
        let left = index as f32 * self.pitch;
        let right = left + self.pitch + 2.0 * self.pad;
        if left < offset {
            left
        } else if right > offset + self.width {
            right - self.width
        } else {
            offset
        }
    }

    fn thumb_width(self) -> f32 {
        (self.width * self.width / self.extent())
            .clamp(0.0, self.width)
            .max(26.0_f32.min(self.width))
    }

    fn thumb_start(self, offset: f32) -> f32 {
        offset / self.limit() * (self.width - self.thumb_width())
    }
}

impl Filmstrip {
    fn set_offset(&mut self, offset: f32) -> bool {
        let next = offset.clamp(0.0, self.geometry.limit());
        if next == self.offset {
            return false;
        }
        self.offset = next;
        true
    }

    fn seek(&mut self, at: f32, cx: &mut Context<Laika>) {
        let geo = self.geometry;
        let travel = geo.width - geo.thumb_width();
        if travel > 0.0
            && let Some(grab) = self.grab
        {
            if self.set_offset((at - grab) / travel * geo.limit()) {
                cx.notify();
            }
        }
    }
}

impl Laika {
    pub(crate) fn render_workspace_filmstrip(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.workspace.shown(self.module, Edge::Bottom) {
            return None;
        }
        let height = self.filmstrip_height(window);
        Some(
            div()
                .when(crate::workspace::SUPPORTED, |e| {
                    e.child(self.workspace_divider(Edge::Bottom, height, cx))
                })
                .child(self.render_filmstrip(height, window.viewport_size().width.as_f32(), cx))
                .into_any_element(),
        )
    }

    fn render_filmstrip(
        &mut self,
        height: f32,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let album = self.module == Module::Album;
        let bar = ui::scaled(if album { 32.0 } else { layout::FILMSTRIP_BAR }, cx);
        let cell_height = (height - bar.as_f32() - t.spacing.small - 2.0).max(32.0);
        let scale = cell_height / layout::FILMSTRIP_CELL.1;
        let cell_width = layout::FILMSTRIP_CELL.0 * scale;
        let (order, source) = if album {
            let source = self.active_album().map_or(Source::All, |album| Source::Collection(album.collection.clone()));
            (self.album_tray_order(), source)
        } else {
            let order = self.visible_order();
            let order = if self.module == Module::Library && self.library_view == LibraryView::Map && self.map.untagged {
                self.untagged_filmstrip(&order)
            } else { order };
            (order, self.source.clone())
        };
        let selected = self.selected;
        let photo_name = self.catalog.contains(selected).then(|| self.photo().name.clone()).unwrap_or_default();
        let source_name = self.source_title(&self.source);
        let scope = (self.generation, self.module, source);
        if self.filmstrip.scope.as_ref() != Some(&scope) {
            self.filmstrip = Filmstrip {
                scope: Some(scope),
                ..Default::default()
            };
        }
        let geometry = Geometry {
            width,
            pitch: cell_width + t.spacing.xsmall,
            pad: t.spacing.large,
            count: order.len(),
        };
        let old = self.filmstrip.geometry;
        if old.pitch > 0.0 && old.pitch != geometry.pitch {
            self.filmstrip.offset *= geometry.pitch / old.pitch;
        }
        self.filmstrip.geometry = geometry;

        let previous = self.filmstrip.selection.as_ref();
        let previous_position = previous.and_then(|(_, id, index)| index.map(|index| (*id, index)));
        if previous.is_none_or(|(ids, id, _)| *id != selected || !Rc::ptr_eq(ids, &order)) {
            let position = order.iter().position(|&id| id == selected);
            self.filmstrip.selection = Some((order.clone(), selected, position));
        }
        let mut offset = self.filmstrip.offset;
        let position = self
            .filmstrip
            .selection
            .as_ref()
            .and_then(|(_, id, index)| index.map(|index| (*id, index)));
        if (geometry.width != old.width
            || geometry.pitch != old.pitch
            || position != previous_position)
            && let Some((_, index)) = position
        {
            offset = geometry.reveal(offset, index);
        }
        self.filmstrip.set_offset(offset);
        let offset = self.filmstrip.offset;
        let range = geometry.range(offset);
        let first = range.start as f32 * geometry.pitch + geometry.pad - offset;
        self.request_visible_thumbs(&order[range.clone()], cx);
        let cells: Vec<_> = order[range]
            .iter()
            .map(|&id| self.filmstrip_cell(id, cell_height, scale, cx))
            .collect();
        let overflow = geometry.limit() > 0.0;
        let sep = || div().child("/");
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let display_status =
            (self.module == crate::app::Module::Develop).then(|| self.display_status(cx));
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let display_status = None::<gpui_pre::AnyElement>;
        div()
            .id("workspace-filmstrip")
            .debug_selector(|| "workspace-filmstrip".into())
            .h(px(height))
            .flex_none()
            .flex()
            .flex_col()
            .bg(p.surface)
            .border_t_1()
            .border_color(p.border)
            .child(
                div()
                    .h(bar)
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.small))
                    .px(px(t.spacing.large))
                    .text_size(px(t.typography.caption))
                    .text_color(p.text_muted)
                    .when(album, |bar| bar.child(self.album_tray_toolbar(cx)))
                    .when(!album, |bar| bar
                        .child(div().text_color(p.text).child(source_name))
                        .children((self.module == Module::Develop).then(|| self.date_filter_chip(cx)).flatten())
                        .child(sep())
                        .child(format!("{} photos", order.len()))
                        .child(sep())
                        .child(format!("{} selected", self.selected_count()))
                        .child(sep())
                        .child(div().min_w(px(0.0)).truncate().font_family(MONO).child(photo_name))
                        .children(display_status.map(|status| div().ml_auto().flex_none().child(status)))),
            )
            .child(
                div()
                    .id("filmstrip")
                    .debug_selector(|| "filmstrip".into())
                    .flex_1()
                    .relative()
                    .overflow_hidden()
                    .on_scroll_wheel(cx.listener(move |app, event: &ScrollWheelEvent, _, cx| {
                        let delta = event.delta.pixel_delta(px(geometry.pitch));
                        let distance = if delta.x != px(0.0) { delta.x } else { delta.y };
                        if app
                            .filmstrip
                            .set_offset(app.filmstrip.offset - distance.as_f32())
                        {
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .absolute()
                            .left(px(first))
                            .top_0()
                            .flex()
                            .gap(px(t.spacing.xsmall))
                            .children(cells),
                    )
                    .when(album && order.is_empty() && self.album_unplaced_empty(), |view| {
                        const EMPTY: &str = "Every photo is on the page.";
                        view.child(div()
                            .debug_selector(|| EMPTY.into())
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(p.text_muted)
                            .child(EMPTY))
                    })
                    .when(overflow, |view| {
                        let start = geometry.thumb_start(offset);
                        let thumb = geometry.thumb_width();
                        view.child(
                            div()
                                .id("filmstrip-scrollbar")
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(px(7.0))
                                .role(gpui_pre::accesskit::Role::ScrollBar)
                                .aria_label("Scroll filmstrip")
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(start))
                                        .bottom(px(2.0))
                                        .w(px(thumb))
                                        .h(px(3.0))
                                        .rounded(px(2.0))
                                        .bg(p.text_muted),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                                        let at = event.position.x.as_f32();
                                        app.filmstrip.grab =
                                            Some(if (start..=start + thumb).contains(&at) {
                                                at - start
                                            } else {
                                                thumb / 2.0
                                            });
                                        app.filmstrip.seek(at, cx);
                                        cx.stop_propagation();
                                    }),
                                ),
                        )
                    }),
            )
    }

    pub(crate) fn drag_filmstrip(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.filmstrip.grab = None;
        }
        if self.filmstrip.grab.is_some() {
            self.filmstrip.seek(event.position.x.as_f32(), cx);
            cx.stop_propagation();
        }
    }

    pub(crate) fn finish_filmstrip_drag(&mut self) {
        self.filmstrip.grab = None;
    }

    fn filmstrip_cell(
        &mut self,
        id: PhotoId,
        cell_height: f32,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let selected = self.selected;
        let image = self.thumb_image(id);
        let photo = self.catalog.photo(id);
        let show_badges = self.prefs.value(&crate::settings::FILMSTRIP_BADGES);
        let edited = show_badges && photo.is_edited();
        let copy_badge = show_badges.then(|| crate::copies::copy_badge(photo, true)).flatten();
        let (rejected, label) = (photo.rejected(), self.catalog.label_index(&photo.label).filter(|_| show_badges));
        let flagged = show_badges && photo.flag != Flag::Unflagged;
        let rating = self.prefs.value(&crate::settings::FILMSTRIP_RATING).then_some(photo.rating).filter(|rating| *rating > 0);
        let stack_count = self.prefs.value(&crate::settings::FILMSTRIP_STACK).then(|| {
            if self.stack_view() {
                self.stack_tile(id).filter(|stack| stack.cover == id).map(|stack| stack.count)
            } else {
                self.catalog.stacks.containing(id)
                    .filter(|stack| stack.members.first() == Some(&id)).map(|stack| stack.members.len())
            }
        }).flatten();
        let is_active = id == selected;
        let is_selected = self.is_selected(id);
        let name = photo.name.clone();
        let album = self.module == Module::Album;
        let cell = div()
            .id(("filmstrip", id))
            .debug_selector(|| format!("filmstrip-{id}"))
            .when(album, |cell| {
                cell.role(gpui_pre::accesskit::Role::Button)
                    .aria_label(name.clone())
                    .aria_selected(is_selected)
                    .focusable()
                    .tab_stop(is_active)
                    .focus_visible(move |style| style.border_2().border_color(t.colors.accent))
                    .when(is_active, |cell| cell.aria_active_descendant())
            })
            .w(px(layout::FILMSTRIP_CELL.0 * scale))
            .h(px(cell_height))
            .flex_none()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(t.radii.small))
            .cursor_pointer()
            .when(is_selected, |e| {
                e.bg(p.muted)
                    .border_2()
                    .border_color(if is_active { p.text } else { p.text_muted })
            })
            .hover(move |s| s.bg(p.muted))
            .child(
                div()
                    .w(px(layout::FILMSTRIP_THUMB.0 * scale))
                    .h(px(layout::FILMSTRIP_THUMB.1 * scale))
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
                e.child(
                    div()
                        .absolute()
                        .left(px(8.0))
                        .bottom(px(7.0))
                        .child(ui::label_dot(index, 6.0)),
                )
            })
            .when_some(copy_badge, |e, badge| {
                e.child(div().absolute().left(px(6.0)).top(px(5.0)).child(badge))
            })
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
            .when(flagged, |e| {
                e.child(div().absolute().top(px(6.0)).right(px(if stack_count.is_some() { 25.0 } else { 7.0 }))
                    .debug_selector(move || format!("filmstrip-flag-{id}"))
                    .rounded(px(t.radii.small)).bg(ui::rgba(0x000000, 0.75))
                    .child(ui::icon(if rejected { crate::assets::Icon::FlagRejected } else { crate::assets::Icon::FlagFilled }, 11.0, ui::PHOTO_TEXT)))
            })
            .children(rating.map(|rating| {
                div().absolute().left(px(8.0)).bottom(px(if label.is_some() { 14.0 } else { 7.0 }))
                    .debug_selector(move || format!("filmstrip-rating-{id}"))
                    .rounded(px(t.radii.small)).px(px(3.0)).bg(ui::rgba(0x000000, 0.75))
                    .text_size(px(t.typography.caption)).text_color(ui::PHOTO_TEXT).child(format!("★{rating}"))
            }))
            .children(stack_count.map(|count| {
                crate::stacks::stack_count_badge(count, cx)
                    .debug_selector(move || format!("filmstrip-stack-{id}"))
            }))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                let modifiers = e.modifiers();
                this.click_photo(id, modifiers, cx);
                if this.module == Module::Library && e.click_count() >= 2 && !modifiers.secondary() && !modifiers.shift {
                    this.open_library_photo(this.prefs.value(&crate::settings::DOUBLE_CLICK_OPENS), cx);
                }
            }))
            // Onto the reference pane, to pin it there.
            .on_drag(self.dragged_from(id), |dragged, _, _, cx| {
                cx.new(|_| dragged.label())
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    this.photo_context_menu(id, e.position, window, cx)
                }),
            );
        if self.module == crate::app::Module::Develop {
            help::on(
                cell,
                &name,
                "Select this photo or drag it into Reference view.",
                "Click to select · Right-click for more actions",
            )
        } else {
            cell
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_are_bounded_and_reach_both_ends() {
        let list = Geometry {
            width: 1000.0,
            pitch: 75.0,
            pad: 12.0,
            count: 50_000,
        };
        let max_cells = (list.width / list.pitch).ceil() as usize + 3;
        assert_eq!(list.range(0.0).start, 0);
        assert!(list.range(0.0).len() <= max_cells);
        assert_eq!(list.range(list.limit()).end, 50_000);
        let at = list.reveal(0.0, 40_000);
        assert!(list.range(at).contains(&40_000));
        assert!(list.range(at).len() <= max_cells);
        assert_eq!(list.reveal(at, 40_000), at);
        assert_eq!(list.reveal(at, 0), 0.0);
    }
}
