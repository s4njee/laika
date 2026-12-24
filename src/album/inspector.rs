//! Per-photo controls for the Album workspace.

use std::{
    cell::Cell as LocalCell,
    collections::{BTreeMap, HashSet},
    rc::Rc,
    sync::Arc,
};

use gpui_pre::{
    AnyElement, App, BorderStyle, Bounds, ClickEvent, Context, CursorStyle, Entity, Focusable,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, RenderImage,
    Subscription, Window, canvas, div, fill, outline, point, prelude::*, px, rgb, rgba, size,
};
use mkit::{
    button::{Button, Size, Variant},
    context_menu::MenuItem,
    switch::{ChangeRequested, Switch},
    text_area::{self, TextArea},
    text_field::{self, TextField},
    toggle_group::{Item, ToggleGroup, ValueChanged},
};

use super::{
    Cell, Fit,
    layout::{self, Rect, Span, Width},
    page::{PageStyle, STUDIO, image_rect},
};
use crate::{
    app::{Laika, Module},
    catalog::PhotoId,
    history::MenuTarget,
    photo_metadata::Field,
    ui::{self, palette, theme},
    undo::Group,
};

const SPANS: [(&str, &str, Span); 5] = [
    ("one", "1×1", Span::ONE),
    (
        "wide",
        "2×1",
        Span {
            width: Width::Columns(2),
            rows: 1,
        },
    ),
    (
        "large",
        "2×2",
        Span {
            width: Width::Columns(2),
            rows: 2,
        },
    ),
    (
        "full",
        "Full",
        Span {
            width: Width::Full,
            rows: 1,
        },
    ),
    ("tall", "1×2", Span { width: Width::Columns(1), rows: 2 }),
];
const CENTER: (f32, f32) = (0.5, 0.5);
const OPEN_FULL: &str = "Open full size on click";
const DECORATIVE: &str = "Decorative photo";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextFieldKind {
    Caption,
    Alt,
}

type Focal = (f32, f32);

struct FocalDrag {
    album: String,
    photos: HashSet<PhotoId>,
    image: Bounds<Pixels>,
    focal: Focal,
}

pub(super) struct PhotoInspector {
    span: Entity<ToggleGroup>,
    fit: Entity<ToggleGroup>,
    caption: Entity<TextArea>,
    alt: Entity<TextField>,
    decorative: Entity<Switch>,
    open_full: Entity<Switch>,
    drag: Option<FocalDrag>,
    _subscriptions: Vec<Subscription>,
}

impl PhotoInspector {
    fn new(window: &mut Window, cx: &mut Context<Laika>) -> Self {
        let span = cx.new(|_| {
            ToggleGroup::controlled(
                "Span",
                SPANS.map(|(id, label, _)| Item::new(id, label)).into(),
                None,
            )
        });
        let fit = cx.new(|_| {
            ToggleGroup::controlled(
                "Crop mode",
                vec![Item::new("fill", "Fill"), Item::new("fit", "Fit")],
                None,
            )
        });
        let caption = cx.new(|cx| TextArea::new(cx).with_label("Caption"));
        let alt = cx.new(|cx| {
            TextField::new(cx)
                .with_label("Alt text")
                .with_placeholder("Describe this photo for screen readers…")
        });
        let open_full = cx.new(|_| Switch::controlled(OPEN_FULL, true));
        let decorative = cx.new(|_| Switch::controlled(DECORATIVE, false));
        let subscriptions = vec![
            cx.subscribe(&span, |app, _, event: &ValueChanged, cx| {
                let breakpoint = app.album_workspace.breakpoint;
                let responsive = breakpoint.override_index().filter(|_| {
                    app.active_album().is_some_and(|album| album.grid_override(breakpoint).is_some())
                });
                if !app.can_arrange_album() && responsive.is_none() {
                    return;
                }
                if let Some(&(_, _, span)) = SPANS
                    .iter()
                    .find(|(id, _, _)| Some(*id) == event.0.as_deref())
                {
                    let photos = app.selected_album_photos();
                    app.edit_album("change album photo span", cx, |catalog, id| {
                        let album = catalog.albums.get_mut(id).expect("active album");
                        let mut changed = false;
                        for photo in photos {
                            if let Some(index) = responsive {
                                if let Some(cell) = album.cells.iter_mut().find(|cell| cell.photo == photo)
                                    && cell.responsive_spans[index] != Some(span)
                                {
                                    cell.responsive_spans[index] = Some(span);
                                    changed = true;
                                }
                            } else if album.cell(photo).is_some_and(|cell| album.span_for(cell) != span) {
                                changed |= album.set_span(photo, span);
                            }
                        }
                        album.changed |= changed;
                        changed
                    });
                }
            }),
            cx.subscribe(&fit, |app, _, event: &ValueChanged, cx| {
                if let Some(fit) = event.0.as_deref() {
                    let fit = Fit::from_id(fit);
                    app.edit_inspected_cells("change album photo crop mode", None, cx, |cell| {
                        replace(&mut cell.fit, fit)
                    });
                }
            }),
            cx.subscribe(&caption, |app, _, event: &text_area::InputChanged, cx| {
                app.edit_inspector_text(TextFieldKind::Caption, &event.0, cx)
            }),
            cx.subscribe(&alt, |app, _, event: &text_field::InputChanged, cx| {
                app.edit_inspector_text(TextFieldKind::Alt, &event.0, cx)
            }),
            cx.subscribe(&decorative, |app, _, event: &ChangeRequested, cx| {
                app.edit_inspected_cells("change album decorative photos", None, cx, |cell| {
                    replace(&mut cell.decorative, event.0)
                });
            }),
            cx.subscribe(&open_full, |app, _, event: &ChangeRequested, cx| {
                app.edit_inspected_cells("change album full-size photos", None, cx, |cell| {
                    replace(&mut cell.open_full, event.0)
                });
            }),
            cx.on_blur(&caption.read(cx).focus_handle(cx), window, |app, _, _| {
                app.undo_log.end_text_edit();
            }),
            cx.on_blur(&alt.read(cx).focus_handle(cx), window, |app, _, _| {
                app.undo_log.end_text_edit();
            }),
        ];
        Self {
            span,
            fit,
            caption,
            alt,
            decorative,
            open_full,
            drag: None,
            _subscriptions: subscriptions,
        }
    }
}

impl Laika {
    pub(super) fn render_album_photo_inspector(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = self.selected;
        let thumbnail = self.thumb(id, cx);
        self.album_workspace
            .inspector
            .get_or_insert_with(|| PhotoInspector::new(window, cx));
        let inspector = self
            .album_workspace
            .inspector
            .as_ref()
            .expect("Photo inspector");
        let album = self
            .album_workspace
            .active_in(&self.catalog)
            .expect("active album");
        let photo = self.catalog.photo(id);
        let active = album.cell(id).expect("selected album photo");
        let cells: Vec<_> = album
            .cells
            .iter()
            .filter(|cell| cell.photo == id || self.selection.contains(cell.photo))
            .collect();

        let bp = self.album_workspace.breakpoint;
        let can_arrange = self.can_arrange_album() || album.grid_override(bp).is_some();
        let span = common(&cells, |cell| album.span_at(cell, bp));
        let fit = common(&cells, |cell| cell.fit);
        let focal = common(&cells, |cell| cell.focal);
        let caption = common(&cells, |cell| {
            album.caption(cell, self.catalog.photo(cell.photo))
        });
        let alt = common(&cells, |cell| cell.alt.as_str());
        let decorative = common(&cells, |cell| cell.decorative);
        let open_full = common(&cells, |cell| cell.open_full);
        let span_choice = span.and_then(|span| {
            SPANS
                .iter()
                .find(|(_, _, choice)| *choice == span)
                .map(|(id, _, _)| *id)
        });
        update_toggle(&inspector.span, span_choice, cx);
        update_toggle(&inspector.fit, fit.map(Fit::id), cx);
        inspector.caption.update(cx, |input, cx| {
            input.set_value(caption.unwrap_or_default(), cx)
        });
        inspector.alt.update(cx, |input, cx| {
            input.set_value(alt.unwrap_or_default(), cx);
        });
        update_switch(&inspector.decorative, decorative, cx);
        update_switch(&inspector.open_full, open_full, cx);

        let p = palette(cx);
        let t = theme(cx);
        let dimensions = &photo.exif.dimensions;
        let file = div()
            .flex()
            .items_center()
            .gap(px(t.spacing.small))
            .child(
                div()
                    .size(px(t.controls.medium))
                    .flex_none()
                    .overflow_hidden()
                    .rounded_sm()
                    .bg(ui::PHOTO_SURROUND)
                    .children(thumbnail.clone().map(|image| {
                        gpui_pre::img(image)
                            .size_full()
                            .object_fit(gpui_pre::ObjectFit::Cover)
                    })),
            )
            .child(
                div()
                    .min_w(px(0.))
                    .flex_1()
                    .flex()
                    .flex_col()
                    .font_family(ui::MONO)
                    .text_size(px(t.typography.caption))
                    .child(div().truncate().child(photo.name.clone()))
                    .child(
                        div().text_color(p.text_muted).child(
                            [
                                (!dimensions.is_empty()).then(|| dimensions.clone()),
                                photo.file_size.map(file_size),
                            ]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>()
                            .join(" · "),
                        ),
                    ),
            );
        let album_layout = album.layout(&self.catalog, bp);
        let item = [album.item(active, photo, 0)];
        let (grid, columns, items) = album.layout_inputs(bp, &item);
        let preview_layout = layout::arrange_columns(grid, columns, &items, bp, album.layout_template().flow());
        let (geometry, placed) = album_layout
            .find(id)
            .map_or((&preview_layout, &preview_layout.placed[0]), |placed| {
                (&album_layout, placed)
            });
        let mut frame = geometry.rect(placed, STUDIO.content_width(bp));
        frame.height -= geometry.flow.caption_space(
            frame.height,
            !album.visible_caption(active, photo).trim().is_empty(),
            geometry.caption_band,
        );
        let drag = inspector
            .drag
            .as_ref()
            .filter(|drag| drag.album == album.collection && drag.photos.contains(&id));
        let crop_selector = crop_preview(
            thumbnail,
            photo.display_aspect(),
            frame,
            active.fit,
            drag.map_or(active.focal, |drag| drag.focal),
            album.theme.page(),
            cx,
        );
        let focal_mixed = drag.is_none() && focal.is_none();
        let app = cx.weak_entity();
        let reset = Button::new("Reset")
            .id(ui::id("album-focal-reset"))
            .size(Size::Small)
            .variant(Variant::Ghost)
            .on_click(move |_, _, cx| {
                app.update(cx, |app, cx| app.reset_album_focal(cx)).ok();
            });
        let app = cx.weak_entity();
        let caption_menu = Button::new("…")
            .id(ui::id("album-caption-options"))
            .aria_label("Caption options")
            .size(Size::Small)
            .variant(Variant::Ghost)
            .on_click(move |event: &ClickEvent, window, cx| {
                app.update(cx, |app, cx| {
                    app.open_menu(MenuTarget::AlbumCaption, event.position(), window, cx);
                })
                .ok();
            });
        let group = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex()
                .flex_col()
                .gap(px(t.spacing.xsmall))
        };
        div()
            .id("album-photo-inspector")
            .debug_selector(|| "album-photo-inspector".into())
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            .child(file)
            .child(
                group("album-photo-span")
                    .child(row_label("Span", span.is_none(), cx))
                    .when(can_arrange, |group| {
                        group.child(
                            div()
                                .debug_selector(|| "album-span-options".into())
                                .child(inspector.span.clone()),
                        )
                    })
                    .children(bp.override_index()
                        .filter(|&index| album.grid_override(bp).is_some()
                            && cells.iter().any(|cell| cell.responsive_spans[index].is_some()))
                        .map(|index| Button::new("Use layout span")
                            .id(ui::id("album-span-reset"))
                            .size(Size::Small).variant(Variant::Ghost)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if app.album_workspace.breakpoint == bp {
                                    app.edit_inspected_cells("reset breakpoint photo span", None, cx, |cell| {
                                        cell.responsive_spans[index].take().is_some()
                                    });
                                }
                            }))))
                    .children(
                        span.filter(|_| !can_arrange || span_choice.is_none())
                            .map(|span| {
                                let label = match span.width {
                                    Width::Columns(columns) => format!("{columns}×{}", span.rows),
                                    Width::Full => format!("Full × {}", span.rows),
                                };
                                ui::numeric(label, cx)
                            }),
                    ),
            )
            .child(
                group("album-photo-crop")
                    .child(row_label("Crop & focal point", focal_mixed, cx))
                    .child(crop_selector)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .debug_selector(|| "album-fit-options".into())
                                    .child(inspector.fit.clone()),
                            )
                            .child(
                                div()
                                    .id("album-focal-reset")
                                    .debug_selector(|| "album-focal-reset".into())
                                    .child(reset),
                            ),
                    )
                    .when(fit.is_none(), |body| {
                        body.child(row_label("Crop mode", true, cx))
                    }),
            )
            .child(
                group("album-photo-caption")
                    .when(caption.is_none(), |body| {
                        body.child(
                            ui::numeric("Mixed", cx)
                                .debug_selector(|| "album-caption-mixed".into()),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .child(inspector.caption.clone()),
                            )
                            .child(
                                div()
                                    .id("album-caption-options")
                                    .debug_selector(|| "album-caption-options".into())
                                    .child(caption_menu),
                            ),
                    ),
            )
            .child(
                group("album-photo-alt")
                    .when(decorative != Some(true), |body| {
                        body.when(alt.is_none(), |body| body.child(ui::numeric("Mixed", cx)))
                            .child(inspector.alt.clone())
                    })
                    .child(
                        div()
                            .debug_selector(|| "album-photo-decorative".into())
                            .child(inspector.decorative.clone())
                            .when(decorative.is_none(), |body| {
                                body.child(ui::numeric("Mixed", cx))
                            }),
                    ),
            )
            .child(
                group("album-photo-open-full").child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(inspector.open_full.clone())
                        .when(open_full.is_none(), |row| {
                            row.child(ui::numeric("Mixed", cx))
                        }),
                ),
            )
            .into_any_element()
    }

    fn edit_inspected_cells(
        &mut self,
        label: &'static str,
        group: Option<Group>,
        cx: &mut Context<Self>,
        edit: impl FnMut(&mut Cell) -> bool,
    ) {
        let ids = self.selected_album_photos().into_iter().collect();
        self.edit_album_grouped(label, group, cx, |catalog, id| {
            edit_cells(
                catalog.albums.get_mut(id).expect("active album"),
                &ids,
                edit,
            )
        });
    }

    fn edit_inspector_text(&mut self, field: TextFieldKind, text: &str, cx: &mut Context<Self>) {
        let Some(album) = self.active_album() else {
            return;
        };
        let group = Some(Group::AlbumText(
            album.collection.clone(),
            field,
            self.selected_album_photos(),
        ));
        let label = match field {
            TextFieldKind::Caption => "edit album caption",
            TextFieldKind::Alt => "edit album alt text",
        };
        self.edit_inspected_cells(label, group, cx, |cell| match field {
            TextFieldKind::Caption => replace(&mut cell.caption, Some(text.to_owned())),
            TextFieldKind::Alt => !cell.decorative && replace(&mut cell.alt, text.to_owned()),
        });
    }

    pub(crate) fn album_caption_menu(&self) -> Vec<MenuItem> {
        let can_reset = self.active_album().is_some_and(|album| {
            album
                .cells
                .iter()
                .any(|cell| self.is_selected(cell.photo) && cell.caption.is_some())
        });
        vec![
            MenuItem::new("save-to-photo", "Save to photo"),
            MenuItem::new("use-photo-caption", "Use photo caption").disabled(!can_reset),
        ]
    }

    pub(crate) fn album_caption_menu_chosen(&mut self, item: &str, cx: &mut Context<Self>) {
        if self.module != Module::Album {
            return;
        }
        if item == "use-photo-caption" {
            self.edit_inspected_cells("use photo captions in album", None, cx, |cell| {
                replace(&mut cell.caption, None)
            });
        } else if item == "save-to-photo" {
            let Some(album) = self.active_album() else {
                return;
            };
            let captions: BTreeMap<_, _> = album
                .cells
                .iter()
                .filter(|cell| self.is_selected(cell.photo))
                .filter_map(|cell| {
                    let photo = self.catalog.photo(cell.photo);
                    let caption = Field::Caption.normalize(cell.caption_for(photo));
                    Field::Caption
                        .differs(photo, &caption)
                        .then_some((cell.photo, caption))
                })
                .collect();
            if !captions.is_empty() {
                let ids: Vec<_> = captions.keys().copied().collect();
                self.mark_photos(&ids, "save album caption to photo", None, cx, |photo| {
                    Field::Caption.set_on_photo(photo, captions[&photo.id].clone())
                });
            }
        }
    }

    fn reset_album_focal(&mut self, cx: &mut Context<Self>) {
        self.edit_inspected_cells("set album focal point", None, cx, |cell| {
            replace(&mut cell.focal, CENTER)
        });
    }

    fn nudge_album_focal(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        self.edit_inspected_cells("set album focal point", None, cx, |cell| {
            let (x, y) = cell.focal;
            let focal = ((x + dx).clamp(0., 1.), (y + dy).clamp(0., 1.));
            replace(&mut cell.focal, focal)
        });
    }

    pub(super) fn set_album_photo_focal(
        &mut self,
        id: PhotoId,
        focal: Focal,
        cx: &mut Context<Self>,
    ) {
        self.edit_album("set album focal point", cx, |catalog, album| {
            edit_cells(
                catalog.albums.get_mut(album).expect("active album"),
                &HashSet::from([id]),
                |cell| replace(&mut cell.focal, focal),
            )
        });
    }

    fn begin_album_focal(
        &mut self,
        position: Point<Pixels>,
        image: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(album) = self.active_album().map(|album| album.collection.clone()) else {
            return;
        };
        let photos = self.selected_album_photos().into_iter().collect();
        if let Some(inspector) = &mut self.album_workspace.inspector {
            inspector.drag = Some(FocalDrag {
                album,
                photos,
                image,
                focal: focal_at(position, image),
            });
            cx.notify();
        }
    }

    fn focal_drag(&self) -> Option<&FocalDrag> {
        self.album_workspace.inspector.as_ref()?.drag.as_ref()
    }

    pub(crate) fn album_focal(&self, album: &str, photo: PhotoId, saved: Focal) -> Focal {
        self.focal_drag()
            .filter(|drag| drag.album == album && drag.photos.contains(&photo))
            .map_or(saved, |drag| drag.focal)
    }

    pub(crate) fn album_focal_active(&self) -> bool {
        self.focal_drag().is_some()
    }

    pub(crate) fn drag_album_focal(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(drag) = self
            .album_workspace
            .inspector
            .as_mut()
            .and_then(|inspector| inspector.drag.as_mut())
        {
            let focal = focal_at(position, drag.image);
            if replace(&mut drag.focal, focal) {
                cx.notify();
            }
        }
    }

    pub(crate) fn cancel_album_focal(&mut self, cx: &mut Context<Self>) -> bool {
        let changed = self.take_focal_drag().is_some();
        if changed {
            cx.notify();
        }
        changed
    }

    pub(crate) fn finish_album_focal(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.take_focal_drag() else {
            return;
        };
        let focal = focal_at(position, drag.image);
        self.edit_album("set album focal point", cx, |catalog, album| {
            album == drag.album
                && edit_cells(
                    catalog.albums.get_mut(album).expect("active album"),
                    &drag.photos,
                    |cell| replace(&mut cell.focal, focal),
                )
        });
        cx.notify();
    }

    fn take_focal_drag(&mut self) -> Option<FocalDrag> {
        self.album_workspace.inspector.as_mut()?.drag.take()
    }
}

fn edit_cells(
    album: &mut super::Album,
    ids: &HashSet<PhotoId>,
    mut edit: impl FnMut(&mut Cell) -> bool,
) -> bool {
    let mut changed = false;
    for cell in &mut album.cells {
        if ids.contains(&cell.photo) {
            changed |= edit(cell);
        }
    }
    album.changed |= changed;
    changed
}

fn replace<T: PartialEq>(slot: &mut T, value: T) -> bool {
    if *slot == value {
        return false;
    }
    *slot = value;
    true
}

fn common<'a, T: PartialEq>(cells: &[&'a Cell], value: impl Fn(&'a Cell) -> T) -> Option<T> {
    let (first, rest) = cells.split_first()?;
    let first = value(first);
    rest.iter()
        .all(|cell| value(cell) == first)
        .then_some(first)
}

fn update_toggle(group: &Entity<ToggleGroup>, choice: Option<&str>, cx: &mut Context<Laika>) {
    group.update(cx, |group, cx| {
        if group.value() != choice {
            group.set_value(choice.map(str::to_owned), cx);
        }
    });
}

fn update_switch(switch: &Entity<Switch>, checked: Option<bool>, cx: &mut Context<Laika>) {
    switch.update(cx, |switch, cx| {
        let checked = checked.unwrap_or(false);
        if switch.is_checked() != checked {
            switch.set_checked(checked);
            cx.notify();
        }
    });
}

fn row_label(label: &'static str, mixed: bool, cx: &App) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .text_size(px(theme(cx).typography.caption))
        .child(label)
        .when(mixed, |row| row.child(ui::numeric("Mixed", cx)))
}

fn file_size(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

pub(super) fn bounds_rect(bounds: Bounds<Pixels>) -> Rect {
    Rect {
        x: bounds.left().as_f32(),
        y: bounds.top().as_f32(),
        width: bounds.size.width.as_f32(),
        height: bounds.size.height.as_f32(),
    }
}

pub(super) fn window_rect(rect: Rect) -> Bounds<Pixels> {
    Bounds::new(
        point(px(rect.x), px(rect.y)),
        size(px(rect.width), px(rect.height)),
    )
}

pub(super) fn focal_at(position: Point<Pixels>, image: Bounds<Pixels>) -> Focal {
    (
        ((position.x - image.left()).as_f32() / image.size.width.as_f32()).clamp(0., 1.),
        ((position.y - image.top()).as_f32() / image.size.height.as_f32()).clamp(0., 1.),
    )
}

fn crop_preview(
    image: Option<Arc<RenderImage>>,
    aspect: f32,
    frame: Rect,
    fit: Fit,
    focal: Focal,
    style: PageStyle,
    cx: &mut Context<Laika>,
) -> AnyElement {
    let source = image.as_ref().map_or((aspect, 1.0), |image| {
        let size = image.size(0);
        (size.width.0 as f32, size.height.0 as f32)
    });
    let image_bounds = Rc::new(LocalCell::new(None::<Bounds<Pixels>>));
    let measured = image_bounds.clone();
    let app = cx.weak_entity();
    let style_accent = rgb(style.accent);
    let preview = canvas(
        move |bounds, _, _| {
            let inset = Bounds::new(
                bounds.origin + point(px(6.), px(6.)),
                size(
                    (bounds.size.width - px(12.)).max(px(1.)),
                    (bounds.size.height - px(12.)).max(px(1.)),
                ),
            );
            let photo = window_rect(image_rect(bounds_rect(inset), source, Fit::Fit, CENTER));
            measured.set(Some(photo));
            photo
        },
        move |bounds, photo, window, _| {
            window.paint_quad(fill(bounds, rgb(style.letterbox)));
            window.paint_quad(fill(photo, ui::PHOTO_SURROUND));
            if let Some(image) = image {
                let _ = window.paint_image(photo, photo, Default::default(), image, 0, false);
            }
            for fraction in [1.0 / 3.0, 2.0 / 3.0] {
                let x = photo.left() + photo.size.width * fraction;
                let y = photo.top() + photo.size.height * fraction;
                let guide = rgba(0xffffff99);
                window.paint_quad(fill(
                    Bounds::new(point(x, photo.top()), size(px(1.), photo.size.height)),
                    guide,
                ));
                window.paint_quad(fill(
                    Bounds::new(point(photo.left(), y), size(photo.size.width, px(1.))),
                    guide,
                ));
            }
            if fit == Fit::Fill {
                let object = image_rect(frame, source, fit, focal);
                let crop = Bounds::new(
                    point(
                        photo.left() + photo.size.width * ((frame.x - object.x) / object.width),
                        photo.top() + photo.size.height * ((frame.y - object.y) / object.height),
                    ),
                    size(
                        photo.size.width * (frame.width / object.width),
                        photo.size.height * (frame.height / object.height),
                    ),
                );
                window.paint_quad(outline(crop, rgb(style.accent), BorderStyle::Solid));
            }
            let center = point(
                photo.left() + photo.size.width * focal.0,
                photo.top() + photo.size.height * focal.1,
            );
            for (r, color) in [(6., rgb(style.letterbox)), (4., rgb(style.ink))] {
                let handle =
                    Bounds::new(center - point(px(r), px(r)), size(px(r * 2.), px(r * 2.)));
                window.paint_quad(fill(handle, color).corner_radii(px(r)));
            }
        },
    )
    .size_full();
    div()
        .id("album-focal-preview")
        .debug_selector(|| "album-focal-preview".into())
        .role(gpui_pre::accesskit::Role::Group)
        .aria_label("Focal point")
        .aria_description(format!(
            "{:.0}% from the left, {:.0}% from the top. Use the arrow keys to move the focal point.",
            focal.0 * 100., focal.1 * 100.,
        ))
        .key_context("AlbumFocalPoint")
        .focusable()
        .tab_stop(true)
        .focus_visible(move |style| style.border_2().border_color(style_accent))
        .w_full()
        .h(px(112.))
        .relative()
        .overflow_hidden()
        .rounded_sm()
        .cursor(CursorStyle::Crosshair)
        .child(preview)
        .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
            if event.keystroke.modifiers.modified() {
                return;
            }
            let (dx, dy) = match event.keystroke.key.as_str() {
                "left" => (-0.05, 0.),
                "right" => (0.05, 0.),
                "up" => (0., -0.05),
                "down" => (0., 0.05),
                _ => return,
            };
            app.nudge_album_focal(dx, dy, cx);
            window.prevent_default();
            cx.stop_propagation();
        }))
        .on_mouse_down(
            MouseButton::Left,
            move |event: &MouseDownEvent, window, cx| {
                if let Some(bounds) = image_bounds.get() {
                    app.update(cx, |app, cx| {
                        window.focus(&app.focus, cx);
                        app.begin_album_focal(event.position, bounds, cx);
                    })
                    .ok();
                    cx.stop_propagation();
                }
            },
        )
        .into_any_element()
}
