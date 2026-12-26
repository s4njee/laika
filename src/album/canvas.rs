//! The Album page and its viewport. The layout is in CSS pixels; zoom only affects
//! the projection into the workspace.

use std::{cell::Cell, collections::HashMap, rc::Rc, sync::Arc, time::Duration};

use gpui_pre::{
    Animation, AnimationExt, AnyElement, App, AppContext, AvailableSpace, BorderStyle, Bounds,
    ClickEvent, Context, CursorStyle, DragMoveEvent, MouseButton, MouseDownEvent, PathBuilder,
    Pixels, RenderImage, ScrollHandle, WeakEntity, canvas, div, fill, outline, point, prelude::*,
    px, rgb, size,
};

use super::{
    Album,
    inspector::{bounds_rect, focal_at, window_rect},
    interaction::{Corner, Gesture, GridFrame, Overlay},
    layout::{Breakpoint, Flow, Grid, Item, Rect},
    page::{PageStyle, display_meta, image_rect},
    page_editor::Field,
    story::{Block, Kind, Part},
    theme::HOVER_SCALE,
};
use crate::{
    app::{Laika, Module},
    catalog::PhotoId,
    collections::DraggedPhotos,
    thumbs::THUMB_EDGE,
    ui::{self, theme},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Zoom {
    #[default]
    Fit,
    Half,
    Actual,
}

impl Zoom {
    pub const ALL: [Self; 3] = [Self::Fit, Self::Half, Self::Actual];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fit => "Fit",
            Self::Half => "50%",
            Self::Actual => "100%",
        }
    }

    fn scale(self, width: f32, page: f32) -> f32 {
        match self {
            Self::Fit => (width / page).clamp(0.01, 1.0),
            Self::Half => 0.5,
            Self::Actual => 1.0,
        }
    }
}

pub(super) struct GridGeometry {
    width: f32,
    pub height: f32,
    flow: Flow,
    pub(super) scrolls_sideways: bool,
    caption_bands: HashMap<PhotoId, f32>,
    pub cells: Vec<(PhotoId, Rect)>,
    story: Vec<(Block, Rect)>,
}

struct CachedGrid {
    breakpoint: Breakpoint,
    grid: Grid,
    columns: u8,
    flow: Flow,
    items: Vec<Item>,
    story: Vec<(usize, Block)>,
    font: &'static str,
    heading_weight: gpui_pre::FontWeight,
    geometry: Rc<GridGeometry>,
}

struct CachedMeta {
    album: String,
    revision: u64,
    raw: String,
    display: String,
}

#[derive(Default)]
pub(crate) struct CanvasState {
    pub zoom: Zoom,
    pub(super) scroll: ScrollHandle,
    pub(super) filmstrip: ScrollHandle,
    pub(super) measured: Rc<Cell<Option<GridFrame>>>,
    pub(super) gesture: Gesture,
    scope: Option<(String, Breakpoint, Flow)>,
    scale: Option<f32>,
    cached: Option<CachedGrid>,
    meta: Option<CachedMeta>,
    #[cfg(test)]
    pub(crate) visible: Vec<PhotoId>,
}

impl CanvasState {
    pub(super) fn geometry(&self) -> Option<&GridGeometry> {
        self.cached.as_ref().map(|cached| cached.geometry.as_ref())
    }

    fn grid(
        &mut self,
        album: &Album,
        catalog: &crate::catalog::Catalog,
        breakpoint: Breakpoint,
        cx: &App,
    ) -> Rc<GridGeometry> {
        let flow = album.layout_template().flow();
        let style = album.theme.page();
        let items = album.items(catalog);
        let (grid, columns, items) = album.layout_inputs(breakpoint, &items);
        let parts = album.story_parts(&items);
        let mut photos = 0;
        let story: Vec<_> = parts.iter().filter_map(|part| match part {
            Part::Photos(range) => { photos = range.end; None }
            Part::Text(block) => Some((photos, (*block).clone())),
        }).collect();
        if let Some(cached) = &self.cached
            && cached.breakpoint == breakpoint
            && cached.grid == grid
            && cached.columns == columns
            && cached.flow == flow
            && cached.items == items.as_ref()
            && cached.story == story
            && cached.font == style.font
            && cached.heading_weight == style.title_weight
        {
            return cached.geometry.clone();
        }
        let geometry = Rc::new(page_grid(album, breakpoint, &items, (grid, columns), &parts, cx));
        self.cached = Some(CachedGrid {
            breakpoint,
            grid,
            columns,
            flow,
            items: items.into_owned(),
            story,
            font: style.font,
            heading_weight: style.title_weight,
            geometry: geometry.clone(),
        });
        geometry
    }

    #[cfg(test)]
    pub(crate) fn displayed_meta(&self) -> Option<&str> {
        self.meta.as_ref().map(|meta| meta.display.as_str())
    }

    fn meta(&mut self, album: &Album, catalog: &crate::catalog::Catalog) -> String {
        let revision = catalog.revision();
        if let Some(meta) = &self.meta
            && meta.revision == revision
            && meta.album == album.collection
            && meta.raw == album.page.meta
        {
            return meta.display.clone();
        }
        let display = display_meta(album, catalog);
        self.meta = Some(CachedMeta {
            album: album.collection.clone(),
            revision,
            raw: album.page.meta.clone(),
            display: display.clone(),
        });
        display
    }

    fn position(
        &mut self,
        album: &str,
        breakpoint: Breakpoint,
        flow: Flow,
        scale: f32,
    ) -> ScrollHandle {
        if self
            .scope
            .as_ref()
            .is_none_or(|scope| scope.0 != album || scope.1 != breakpoint || scope.2 != flow)
        {
            self.scope = Some((album.to_owned(), breakpoint, flow));
            self.filmstrip.set_offset(point(px(0.0), px(0.0)));
            self.scroll.set_offset(point(px(0.0), px(0.0)));
            self.measured.take();
            self.gesture = Gesture::default();
        } else if let Some(previous) = self.scale
            && previous != scale
        {
            let offset = self.scroll.offset();
            self.scroll.set_offset(point(
                offset.x * (scale / previous),
                offset.y * (scale / previous),
            ));
            self.filmstrip
                .set_offset(self.filmstrip.offset() * (scale / previous));
            self.measured.take();
            self.gesture = Gesture::default();
        }
        self.scale = Some(scale);
        self.scroll.clone()
    }
}

fn page_grid(
    album: &Album,
    breakpoint: Breakpoint,
    items: &[Item],
    (grid, columns): (Grid, u8),
    parts: &[Part<'_>],
    cx: &App,
) -> GridGeometry {
    let flow = album.layout_template().flow();
    let style = album.theme.page();
    let width = style.content_width(breakpoint);
    let mut result = GridGeometry {
        width,
        height: 0.0,
        flow,
        scrolls_sideways: flow.scrolls_sideways(breakpoint),
        caption_bands: HashMap::new(),
        cells: Vec::new(),
        story: Vec::new(),
    };
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            result.height += style.spacing;
        }
        match part {
            Part::Photos(range) => {
                let layout = super::layout::arrange_columns(grid, columns, &items[range.clone()], breakpoint, flow);
                for placed in &layout.placed {
                    let mut rect = layout.rect(placed, width);
                    rect.y += result.height;
                    result.cells.push((placed.photo, rect));
                    if layout.caption_band > 0.0 {
                        result.caption_bands.insert(placed.photo, layout.caption_band);
                    }
                }
                result.height += layout.height(width);
            }
            Part::Text(block) => {
                let (size, line) = block.kind.metrics(style);
                let mut font = gpui_pre::font(style.font);
                if block.kind != Kind::Paragraph {
                    font.weight = style.title_weight;
                }
                let mut wrapper = cx.text_system().line_wrapper(font, px(size));
                let lines: usize = block.text.trim().split('\n').map(|text| {
                    wrapper.wrap_line(&[gpui_pre::LineFragment::text(text)], px(width)).count() + 1
                }).sum();
                let height = line * lines as f32;
                result.story.push(((*block).clone(), Rect { x: 0.0, y: result.height, width, height }));
                result.height += height;
            }
        }
    }
    result
}

pub(super) fn desktop_story_geometry(album: &Album, items: &[Item], cx: &App) -> GridGeometry {
    let parts = album.story_parts(items);
    page_grid(album, Breakpoint::Desktop, items, (album.grid, album.grid.columns_at(Breakpoint::Desktop)), &parts, cx)
}

impl Laika {
    pub(crate) fn render_album_page(&mut self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(album) = self.album_workspace.active_in(&self.catalog) else {
            return canvas_surface()
                .bg(ui::palette(cx).background)
                .child(self.render_no_albums(cx))
                .into_any_element();
        };
        let album_id = album.collection.clone();
        let breakpoint = self.album_workspace.breakpoint;
        let page_width = breakpoint.preview_width();
        let outside_padding = theme(cx).spacing.large;
        let state = &mut self.album_workspace.canvas;
        let scale = state.zoom.scale(width - 2.0 * outside_padding, page_width);
        let flow = album.layout_template().flow();
        let scroll = state.position(&album_id, breakpoint, flow, scale);
        let filmstrip = state.filmstrip.clone();
        let grid = state.grid(album, &self.catalog, breakpoint, cx);
        let gallery_width = grid.width;
        let measured = state.measured.clone();
        let overlay = state.gesture.overlay.clone();
        let meta = state.meta(album, &self.catalog);
        let text = &album.page;
        let style = album.theme.page();
        let title = super::module::album_title(album, self).to_owned();
        let masthead = [
            (Field::Eyebrow, text.eyebrow.clone()),
            (Field::Title, title),
            (Field::Lede, text.lede.clone()),
            (Field::Meta, meta),
        ]
        .into_iter()
        .filter_map(|(field, display)| {
            self.canvas_page_text(album, field, display, (gallery_width, scale), cx)
        })
        .collect::<Vec<_>>();
        let empty = grid.cells.is_empty() && grid.story.is_empty();
        let contents: Vec<_> = grid.story.iter()
            .filter(|(block, _)| block.kind == Kind::Section)
            .map(|(block, rect)| (block.id, block.text.trim().to_owned(), rect.y))
            .collect();
        let show_drop_hint = overlay.is_none();
        let gallery = album_grid(
            grid,
            scale,
            measured,
            overlay,
            album_id,
            (self.generation, self.frame),
            style,
            cx,
        );
        let gallery = if empty {
            let hint = if self.can_arrange_album() {
                "Drag photos here from the filmstrip"
            } else {
                "No photos placed"
            };
            div()
                .debug_selector(|| "album-empty-drop-target".into())
                .relative()
                .min_h(px(208.0 * scale))
                .child(gallery)
                .when(show_drop_hint, |target| {
                    target.child(
                        div()
                            .debug_selector(move || hint.into())
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_dashed()
                            .border_color(rgb(style.secondary_ink))
                            .text_color(rgb(style.secondary_ink))
                            .text_center()
                            .child(hint),
                    )
                })
                .into_any_element()
        } else if flow.scrolls_sideways(breakpoint) {
            div()
                .id("album-page-filmstrip")
                .debug_selector(|| "album-page-filmstrip".into())
                .w(px(gallery_width * scale))
                .overflow_x_scroll()
                .track_scroll(&filmstrip)
                .child(gallery)
                .into_any_element()
        } else {
            gallery.into_any_element()
        };
        let page = div()
            .id("album-page")
            .debug_selector(|| "album-page".into())
            .w(px(page_width * scale))
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(style.background))
            .text_color(rgb(style.ink))
            .font_family(style.font)
            .p(px(style.padding * scale))
            .gap(px(style.spacing * scale))
            .text_size(px(style.body_size * scale))
            .line_height(px(style.body_line * scale))
            .when(
                !text.site_name.is_empty() || !text.back_label.is_empty(),
                |page| {
                    page.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_between()
                            .text_color(rgb(style.secondary_ink))
                            .children((!text.site_name.is_empty()).then(|| {
                                div()
                                    .min_w(px(0.0))
                                    .max_w_full()
                                    .child(text.site_name.clone())
                            }))
                            .children((!text.back_label.is_empty()).then(|| {
                                div()
                                    .ml_auto()
                                    .min_w(px(0.0))
                                    .max_w_full()
                                    .child(text.back_label.clone())
                            })),
                    )
                },
            )
            .children(masthead)
            .when(!contents.is_empty(), |page| {
                page.child(div().flex().flex_col().gap(px(4.0 * scale))
                    .child(div().font_weight(style.title_weight).child("Contents"))
                    .children(contents.into_iter().map(|(id, label, y)| {
                        div().id(("album-section-link", id))
                            .role(gpui_pre::accesskit::Role::Link).focusable().tab_stop(true)
                            .cursor_pointer().text_color(rgb(style.accent)).underline()
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let canvas = &app.album_workspace.canvas;
                                if let Some(frame) = canvas.measured.get() {
                                    let delta = canvas.scroll.bounds().top() - frame.bounds.top() - px(y * frame.scale);
                                    canvas.scroll.set_offset(canvas.scroll.offset() + point(px(0.0), delta));
                                    cx.notify();
                                }
                            }))
                            .child(label)
                    })))
            })
            .child(gallery);
        canvas_surface()
            .bg(rgb(style.surround))
            .overflow_scroll()
            .track_scroll(&scroll)
            .when(self.can_arrange_album(), |canvas| {
                canvas
                    .on_drag_move(cx.listener(
                        |app, event: &DragMoveEvent<DraggedPhotos>, _, cx| {
                            let photos = event.drag(cx).ids.clone();
                            let at = event.event.position;
                            app.preview_album_drop(photos, at, event.bounds.contains(&at), cx);
                        },
                    ))
                    .on_drop(cx.listener(|app, photos: &DraggedPhotos, window, cx| {
                        app.finish_album_drop(&photos.ids, window.mouse_position(), cx);
                    }))
            })
            .child(
                div()
                    .min_w(px(page_width * scale + 2.0 * outside_padding))
                    .p(px(outside_padding))
                    .flex()
                    .justify_center()
                    .child(page),
            )
            .into_any_element()
    }
}

fn canvas_surface() -> gpui_pre::Stateful<gpui_pre::Div> {
    div()
        .id("album-canvas")
        .debug_selector(|| "album-canvas".into())
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .bg(ui::PHOTO_SURROUND)
}

struct VisibleGrid {
    tiles: Vec<AnyElement>,
    thumbs: Vec<PhotoId>,
    previews: Vec<PhotoId>,
    badge: Option<AnyElement>,
}

enum TilePreview {
    Image(Arc<RenderImage>),
    Loading,
    Paused,
    Unavailable,
}

fn album_grid(
    grid: Rc<GridGeometry>,
    scale: f32,
    measured: Rc<Cell<Option<GridFrame>>>,
    overlay: Option<Overlay>,
    album: String,
    (generation, frame): (u64, u64),
    style: PageStyle,
    cx: &Context<Laika>,
) -> impl IntoElement + use<> {
    let height = overlay
        .as_ref()
        .into_iter()
        .flat_map(|overlay| overlay.cells.iter())
        .map(|cell| cell.y + cell.height)
        .fold(grid.height, f32::max);
    let width = grid
        .cells
        .iter()
        .map(|(_, cell)| cell.x + cell.width)
        .chain(
            overlay
                .iter()
                .flat_map(|overlay| overlay.cells.iter())
                .map(|cell| cell.x + cell.width),
        )
        .fold(grid.width, f32::max);
    let size = size(px(width * scale), px(height * scale));
    let app = cx.weak_entity();
    let paint_app = app.clone();
    let badge = overlay
        .as_ref()
        .and_then(|overlay| Some((*overlay.cells.first()?, overlay.badge.clone()?)));
    canvas(
        move |bounds, window, cx| {
            measured.set(Some(GridFrame { bounds, scale }));
            let mut visible = VisibleGrid {
                tiles: Vec::new(),
                thumbs: Vec::new(),
                previews: Vec::new(),
                badge: None,
            };
            let clip = window.content_mask().bounds.intersect(&bounds);
            if clip.size.width <= px(0.0) || clip.size.height <= px(0.0) {
                return visible;
            }
            let Some(entity) = app.upgrade() else {
                return visible;
            };
            let view = entity.read(cx);
            let Some(album) = view.catalog.albums.get(&album) else {
                return visible;
            };
            let viewport = Rect {
                x: (clip.left() - bounds.left()).as_f32() / scale,
                y: (clip.top() - bounds.top()).as_f32() / scale,
                width: clip.size.width.as_f32() / scale,
                height: clip.size.height.as_f32() / scale,
            };
            let density = scale * window.scale_factor();
            let mut cards = Vec::new();
            for &(id, tile) in &grid.cells {
                if !tile.intersects(viewport) || !view.catalog.contains(id) {
                    continue;
                }
                let Some(cell) = album.cell(id) else { continue };
                let photo = view.catalog.photo(id);
                let caption = album.visible_caption(cell, photo).trim();
                let photo_height = tile.height
                    - grid
                        .flow
                        .caption_space(tile.height, !caption.is_empty(), grid.caption_bands.get(&id).copied().unwrap_or(0.0));
                let photo_rect = Rect {
                    height: photo_height,
                    ..tile
                };
                let focal = view.album_focal(&album.collection, id, cell.focal);
                let preview = photo_rect.intersects(viewport).then(|| {
                    let thumb = view.current_thumb_image(id);
                    let pixels = thumb.as_ref().map(|image| {
                        let pixels = image.size(0);
                        (pixels.width.0 as f32, pixels.height.0 as f32)
                    });
                    let needs_preview = if let Some(pixels) = pixels {
                        let object = image_rect(photo_rect, pixels, cell.fit, focal);
                        object.width * density > pixels.0 * 1.05
                            || object.height * density > pixels.1 * 1.05
                    } else {
                        photo_rect.width.max(photo_rect.height) * density > THUMB_EDGE as f32
                    };
                    visible.thumbs.push(id);
                    let request_preview =
                        needs_preview && visible.previews.len() < crate::review::MAX_PREVIEWS;
                    let image = if request_preview {
                        visible.previews.push(id);
                        view.cached_review_image(id).or(thumb)
                    } else {
                        thumb.or_else(|| view.cached_review_image(id))
                    };
                    if let Some(image) = image {
                        TilePreview::Image(image)
                    } else if request_preview && !view.review_preview_failed(id) {
                        TilePreview::Loading
                    } else if view.thumb_failed.contains_key(&id) {
                        TilePreview::Unavailable
                    } else if view.activity.thumbnails_paused {
                        TilePreview::Paused
                    } else {
                        TilePreview::Loading
                    }
                });
                let card = album_card(
                    view,
                    app.clone(),
                    cell,
                    caption,
                    preview,
                    to_window(tile, bounds, scale),
                    to_window(photo_rect, bounds, scale),
                    scale,
                    focal,
                    style,
                    cx,
                );
                let origin = bounds.origin + point(px(tile.x * scale), px(tile.y * scale));
                let available = gpui_pre::size(
                    AvailableSpace::Definite(px(tile.width * scale)),
                    AvailableSpace::Definite(px(tile.height * scale)),
                );
                cards.push((card, origin, available));
            }
            for (block, tile) in &grid.story {
                if !tile.intersects(viewport) {
                    continue;
                }
                let (size, line) = block.kind.metrics(style);
                let element = div()
                    .debug_selector({ let id = block.id; move || format!("album-story-block-{id}") })
                    .font_family(style.font)
                    .font_weight(if block.kind == Kind::Paragraph { gpui_pre::FontWeight::NORMAL } else { style.title_weight })
                    .text_color(rgb(style.ink))
                    .text_size(px(size * scale))
                    .line_height(px(line * scale))
                    .w(px(tile.width * scale))
                    .child(block.text.trim().to_owned())
                    .into_any_element();
                cards.push((element, to_window(*tile, bounds, scale).origin,
                    gpui_pre::size(AvailableSpace::Definite(px(tile.width * scale)),
                        AvailableSpace::Definite(px(tile.height * scale)))));
            }
            for (mut card, origin, available) in cards {
                card.prepaint_as_root(origin, available, window, cx);
                visible.tiles.push(card);
            }
            if let Some((cell, badge)) = badge {
                let skin = ui::palette(cx);
                let rect = to_window(cell, bounds, scale);
                let at = point(
                    rect.left()
                        .max(clip.left() + px(6.0))
                        .min((clip.right() - px(150.0)).max(clip.left())),
                    (rect.bottom() - px(28.0))
                        .max(clip.top() + px(6.0))
                        .min((clip.bottom() - px(28.0)).max(clip.top())),
                );
                let mut badge = div()
                    .debug_selector(|| "album-size-badge".into())
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .bg(skin.elevated)
                    .text_color(skin.text)
                    .font_family(ui::MONO)
                    .text_size(px(ui::theme(cx).typography.caption))
                    .child(badge)
                    .into_any_element();
                badge.prepaint_as_root(
                    at,
                    gpui_pre::size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                    window,
                    cx,
                );
                visible.badge = Some(badge);
            }
            visible
        },
        move |bounds, visible, window, cx| {
            let VisibleGrid {
                mut tiles,
                thumbs,
                previews,
                badge,
            } = visible;
            for tile in &mut tiles {
                tile.paint(window, cx);
            }
            if let Some(overlay) = overlay {
                let line = rgb(style.ink);
                for cell in overlay.cells {
                    let rect = to_window(cell, bounds, scale);
                    for x in [rect.left(), rect.right()] {
                        window.paint_quad(fill(
                            Bounds::new(
                                point(x, bounds.top()),
                                gpui_pre::size(px(1.0), bounds.size.height),
                            ),
                            line.opacity(0.5),
                        ));
                    }
                    for y in [rect.top(), rect.bottom()] {
                        window.paint_quad(fill(
                            Bounds::new(
                                point(bounds.left(), y),
                                gpui_pre::size(bounds.size.width, px(1.0)),
                            ),
                            line.opacity(0.5),
                        ));
                    }
                    window.paint_quad(fill(rect, line.opacity(0.18)));
                    window.paint_quad(outline(rect, line, BorderStyle::Dashed));
                }
            }
            if let Some(mut badge) = badge {
                badge.paint(window, cx);
            }
            cx.defer(move |cx| {
                paint_app
                    .update(cx, |app, cx| {
                        if app.generation == generation
                            && app.frame == frame
                            && app.module == Module::Album
                        {
                            #[cfg(test)]
                            {
                                app.album_workspace.canvas.visible.clone_from(&thumbs);
                            }
                            if !thumbs.is_empty() {
                                app.request_visible_thumbs(&thumbs, cx);
                            }
                            for id in previews {
                                app.request_visible_review(id, cx);
                            }
                        }
                    })
                    .ok();
            });
        },
    )
    .w(size.width)
    .h(size.height)
    .flex_none()
}

fn to_window(cell: Rect, bounds: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    Bounds::new(
        bounds.origin + point(px(cell.x * scale), px(cell.y * scale)),
        size(px(cell.width * scale), px(cell.height * scale)),
    )
}

fn album_card(
    view: &Laika,
    app: WeakEntity<Laika>,
    cell: &super::Cell,
    caption: &str,
    preview: Option<TilePreview>,
    tile: Bounds<Pixels>,
    photo_bounds: Bounds<Pixels>,
    scale: f32,
    focal: (f32, f32),
    style: PageStyle,
    cx: &App,
) -> AnyElement {
    let id = cell.photo;
    let photo = view.catalog.photo(id);
    let name = if cell.decorative || cell.alt.trim().is_empty() {
        photo.name.clone()
    } else {
        cell.alt.clone()
    };
    let radius = px(style.radius * scale);
    let fit = cell.fit;
    let (image, placeholder) = match preview {
        Some(TilePreview::Image(image)) => (Some(image), None),
        other => (None, other),
    };
    let source = image
        .as_ref()
        .map_or((photo.display_aspect(), 1.), |image| {
            let size = image.size(0);
            (size.width.0 as f32, size.height.0 as f32)
        });
    let menu_app = app.clone();
    let can_arrange = view.can_arrange_album();
    let hover_app = app.clone();
    let picture = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let Some(image) = image else { return };
            window.paint_quad(fill(bounds, rgb(style.letterbox)).corner_radii(radius));
            let mouse = window.mouse_position();
            let hovered = style.hover_zoom
                && bounds.contains(&mouse)
                && window.content_mask().bounds.contains(&mouse);
            let rect = photo_object(bounds, source, fit, focal, hovered);
            let _ = window.paint_image(bounds, rect, radius.into(), image, 0, false);
        },
    )
    .w_full()
    .h(photo_bounds.size.height)
    .flex_none();
    div()
        .id(("album-card", id))
        .debug_selector(move || format!("album-card-{id}"))
        .role(gpui_pre::accesskit::Role::Button)
        .aria_label(name)
        .focusable()
        .tab_stop(true)
        .focus_visible(move |focus| focus.border_2().border_color(rgb(style.accent)))
        .aria_description(if cell.open_full {
            "Opens full size in the exported album"
        } else {
            "Full-size viewing disabled in the exported album"
        })
        .w(tile.size.width)
        .h(tile.size.height)
        .relative()
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .id(("album-photo", id))
                .debug_selector(move || format!("album-photo-{id}"))
                .relative()
                .when(style.hover_zoom, |photo| {
                    photo.on_hover(move |_, _, cx| {
                        hover_app.update(cx, |_, cx| cx.notify()).ok();
                    })
                })
                .child(if let Some(state) = placeholder {
                    preview_placeholder(id, state, photo_bounds.size.height, style, radius, cx.reduce_motion())
                        .into_any_element()
                } else {
                    picture.into_any_element()
                })
                .when(view.is_missing(id), |photo| {
                    photo.child(
                        div()
                            .id(("album-missing-badge", id))
                            .debug_selector(move || format!("album-missing-badge-{id}"))
                            .role(gpui_pre::accesskit::Role::Status)
                            .aria_label("Original is missing")
                            .absolute()
                            .right(px(5.0))
                            .bottom(px(5.0))
                            .child(crate::folders_panel::missing_badge(cx)),
                    )
                }),
        )
        .when(!caption.is_empty(), |card| {
            card.child(
                div()
                    .debug_selector(move || format!("album-caption-{id}"))
                    .pt(px(style.caption_gap * scale))
                    .text_color(rgb(style.secondary_ink))
                    .font_family(style.caption_font)
                    .text_size(px(style.caption_size * scale))
                    .line_height(px(style.caption_line * scale))
                    .line_clamp(style.caption_lines)
                    .child(caption.to_owned()),
            )
        })
        .when(view.is_selected(id), |card| {
            card.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(photo_bounds.size.height)
                    .rounded(radius)
                    .border_2()
                    .border_color(rgb(style.ink)),
            )
        })
        .when(can_arrange && view.selected == id, |card| {
            card.children(Corner::ALL.map(|corner| {
                resize_handle(id, corner, photo_bounds.size.height, style, app.clone())
            }))
        })
        .when(can_arrange, |card| {
            let dragged = DraggedPhotos {
                ids: if view.is_selected(id) {
                    view.selected_album_photos().into()
                } else {
                    Rc::from([id])
                },
            };
            card.on_drag(dragged, |photos, _, _, cx| cx.new(|_| photos.label()))
        })
        .on_mouse_down(
            MouseButton::Right,
            move |event: &MouseDownEvent, window, cx| {
                menu_app
                    .update(cx, |app, cx| {
                        app.photo_context_menu(id, event.position, window, cx)
                    })
                    .ok();
            },
        )
        .on_click(move |event: &ClickEvent, window, cx| {
            app.update(cx, |app, cx| {
                window.focus(&app.focus, cx);
                app.click_album_card(id, event.modifiers(), cx);
                let position = event.position();
                if event.click_count() == 2 && photo_bounds.contains(&position) {
                    let object = photo_object(photo_bounds, source, fit, focal, style.hover_zoom);
                    if object.contains(&position) {
                        app.set_album_photo_focal(id, focal_at(position, object), cx);
                    }
                }
            })
            .ok();
        })
        .into_any_element()
}

fn preview_placeholder(
    id: PhotoId,
    state: TilePreview,
    height: Pixels,
    style: PageStyle,
    radius: Pixels,
    reduce_motion: bool,
) -> impl IntoElement {
    let label = match state {
        TilePreview::Loading => "Loading preview…",
        TilePreview::Paused => "Preview paused",
        TilePreview::Unavailable => "Preview unavailable",
        TilePreview::Image(_) => unreachable!("An image is drawn instead of a placeholder"),
    };
    let ink = rgb(style.secondary_ink);
    div()
        .id(("album-preview-status", id))
        .role(gpui_pre::accesskit::Role::Status)
        .aria_label(label)
        .debug_selector(move || format!("{label} {id}"))
        .w_full()
        .h(height)
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .rounded(radius)
        .bg(rgb(style.background))
        .text_color(ink)
        .text_size(px(12.0))
        .when(matches!(state, TilePreview::Loading) && !reduce_motion, |status| {
            status.child(
                div().size(px(18.0)).with_animation(
                    "album-preview-spinner",
                    Animation::new(Duration::from_millis(900))
                        .repeat_synced()
                        .with_max_fps(24.0),
                    move |spinner, phase| {
                        spinner.child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, (), window, _| {
                                    let radius = px(7.0);
                                    let angle = phase * std::f32::consts::TAU;
                                    let at = |theta: f32| {
                                        bounds.center()
                                            + point(radius * theta.cos(), radius * theta.sin())
                                    };
                                    let mut arc = PathBuilder::stroke(px(2.0));
                                    arc.move_to(at(angle));
                                    arc.arc_to(
                                        point(radius, radius),
                                        px(0.0),
                                        true,
                                        true,
                                        at(angle + 0.75 * std::f32::consts::TAU),
                                    );
                                    if let Ok(arc) = arc.build() {
                                        window.paint_path(arc, ink);
                                    }
                                },
                            )
                            .size_full(),
                        )
                    },
                ),
            )
        })
        .child(div().max_w_full().truncate().child(label))
}

fn photo_object(
    bounds: Bounds<Pixels>,
    source: (f32, f32),
    fit: super::Fit,
    focal: (f32, f32),
    hovered: bool,
) -> Bounds<Pixels> {
    let rect = window_rect(image_rect(bounds_rect(bounds), source, fit, focal));
    if !hovered {
        return rect;
    }
    let center = bounds.center();
    Bounds::new(
        center + (rect.origin - center) * HOVER_SCALE,
        size(
            rect.size.width * HOVER_SCALE,
            rect.size.height * HOVER_SCALE,
        ),
    )
}

fn resize_handle(
    id: PhotoId,
    corner: Corner,
    height: Pixels,
    style: PageStyle,
    app: WeakEntity<Laika>,
) -> impl IntoElement {
    let grip = px(12.0);
    div()
        .id((corner.id(), id))
        .debug_selector(move || format!("album-resize-{id}-{}", corner.id()))
        .role(gpui_pre::accesskit::Role::Group)
        .aria_label(corner.accessible_name())
        .aria_description("Use Alt or Option and the arrow keys to resize the selected photo.")
        .absolute()
        .size(grip)
        .top(if corner.top() {
            px(0.0)
        } else {
            (height - grip).max(px(0.0))
        })
        .when(corner.left(), |handle| handle.left_0())
        .when(!corner.left(), |handle| handle.right_0())
        .cursor(if corner.left() == corner.top() {
            CursorStyle::ResizeUpLeftDownRight
        } else {
            CursorStyle::ResizeUpRightDownLeft
        })
        .bg(rgb(style.ink))
        .border_1()
        .border_color(rgb(style.letterbox))
        .rounded(px(2.0))
        .on_mouse_down(
            MouseButton::Left,
            move |event: &MouseDownEvent, window, cx| {
                app.update(cx, |app, cx| {
                    window.focus(&app.focus, cx);
                    app.begin_album_resize(id, corner, event.position, cx);
                    cx.stop_propagation();
                })
                .ok();
            },
        )
}
