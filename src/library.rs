//! The Library module: catalog sources on the left, the filterable photo grid in the middle, and
//! quick develop, keywords and metadata for the selected photo on the right.

use gpui_pre::{
    AnyElement, ClickEvent, Context, Div, FontWeight, IntoElement, ObjectFit, SharedString, Window,
    div, img, prelude::*, px, uniform_list,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::empty_state::EmptyState;
use mkit::icon_button::{IconButton, Size as IconSize, Variant as IconVariant};
use mkit::tooltip::Tooltip;

use crate::shortcuts::Command;
use crate::app::{LibraryView, Module, Laika};
use crate::assets::Icon;
use crate::catalog::{Flag, Source};
use crate::histogram::static_histogram;
use crate::host;
use crate::imaging::Param;
use crate::metadata::{self, Status};
use crate::workspace::{Edge, Section, Side, workspace_header};
use crate::ui::{self, MONO, icon, layout, list_row, numeric, palette, section_title, theme};

impl Laika {
    pub(crate) fn open_library_photo(&mut self, target: crate::library_behavior::OpenPhoto, cx: &mut Context<Self>) {
        match target {
            crate::library_behavior::OpenPhoto::Loupe => self.set_library_view(LibraryView::Loupe, cx),
            crate::library_behavior::OpenPhoto::Develop => self.set_module(Module::Develop, cx),
        }
    }

    pub fn render_library(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let view = self.library_view;
        if view == LibraryView::Gallery {
            return self.render_gallery(window, cx).into_any_element();
        }
        let lights = self.review.lights.chrome_opacity();
        let (left, right) = self.workspace_widths(window);
        let left_panel = (left > 0.0).then(|| self.render_library_left(left, cx));
        let body = match view {
            LibraryView::Timeline => self.render_timeline_body(window, left, cx),
            LibraryView::Map => self.render_map(cx),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            LibraryView::People => self.render_people(cx),
            view if view.is_review() && self.date_limited() && self.visible_order().is_empty() => {
                div().flex_1().p(px(theme(cx).spacing.large)).child(
                    EmptyState::new("No photos match").id(ui::id("review-empty"))
                        .icon(icon(Icon::Search, 24.0, palette(cx).text_muted)),
                ).into_any_element()
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            LibraryView::Loupe if self.photo().exif.video.is_some() => self.render_video_loupe(cx),
            LibraryView::Loupe | LibraryView::Compare | LibraryView::Survey => self.render_review_body(cx),
            _ => {
                if std::mem::take(&mut self.reveal_pending) {
                    self.reveal_selection();
                }
                self.grid_body(cx)
            }
        };
        let main = self.library_main(body, cx);
        // The timeline's scrubber takes the inspector's place on the right.
        let right_panel = (right > 0.0).then(|| self.render_library_right(right, cx));
        div().flex_1().min_h(px(0.0)).flex().flex_col()
            .child(div().flex_1().min_h(px(0.0)).flex()
                .children(left_panel.map(|panel| div().flex_none().flex().opacity(lights).child(panel)))
                .when(left > 0.0 && crate::workspace::SUPPORTED, |body| {
                    body.child(self.workspace_divider(Edge::Left, left, cx).opacity(lights))
                })
                .child(main)
                .when(right > 0.0 && crate::workspace::SUPPORTED, |body| {
                    body.child(self.workspace_divider(Edge::Right, right, cx).opacity(lights))
                })
                .children(right_panel.map(|panel| div().flex_none().flex().opacity(lights).child(panel))))
            .children(self.render_workspace_filmstrip(window, cx).map(|strip| div().flex_none().opacity(lights).child(strip)))
            .into_any_element()
    }

    fn source_row(&mut self, source: Source, leading: Option<Icon>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let selected = self.source == source;
        let count = self.source_count(&source);
        let name = self.source_title(&source);
        let indent = leading.is_some();
        // A collection you can add to (not a smart one) offers that on hover.
        let addable = match &source {
            Source::Collection(id) => {
                self.catalog.collections.iter().any(|c| c.id == *id && c.smart.is_none()).then(|| id.clone())
            }
            _ => None,
        };
        let add_button = addable.map(|id| {
            let n = self.selected_count();
            let tip = if n == 1 { "Add the selected photo".to_string() } else { format!("Add the {n} selected photos") };
            let tip_id = ui::id(&format!("add-to-{id}-tip"));
            div().invisible().group_hover("source-row", |s| s.visible()).child(Tooltip::new(
                tip,
                div()
                    .id(gpui_pre::ElementId::Name(format!("add-to-{id}").into()))
                    .size(px(16.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(t.radii.small))
                    .hover(move |s| s.bg(p.elevated))
                    .child(icon(Icon::Plus, layout::ICON_SMALL, p.text))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Don't also switch to the collection.
                        cx.stop_propagation();
                        this.add_selection_to_collection(&id, cx);
                    })),
            ).id(tip_id))
        });
        list_row(format!("source-{source:?}"), selected, cx)
            .when(source == Source::OnThisDay, |row| row.debug_selector(|| "source-on-this-day".into()))
            .group("source-row")
            .when(indent, |e| e.pl(px(24.0)))
            .when(selected, |e| e.font_weight(FontWeight::MEDIUM))
            .when_some(leading, |e, glyph| e.child(icon(glyph, layout::ICON_SMALL, p.text_muted)))
            .child(div().flex_1().min_w(px(0.0)).truncate().child(name))
            .children(add_button)
            .child(numeric(count.to_string(), cx))
            .gap(px(t.spacing.small))
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.set_source(source.clone(), cx)
            }))
    }

    fn render_library_left(&mut self, width: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let section = || {
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .p(px(t.spacing.small))
                .border_b_1()
                .border_color(p.border)
        };
        let title = |name: &'static str, cx: &mut Context<Self>| {
            section_title(name, cx).h(px(t.controls.small)).px(px(t.spacing.xsmall))
        };
        let catalog_rows = vec![
            self.source_row(Source::All, None, cx).into_any_element(),
            self.source_row(Source::QuickCollection, None, cx).into_any_element(),
            self.source_row(Source::PreviousImport, None, cx).into_any_element(),
        ];
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let similar_row = self.has_similarity_result()
            .then(|| self.source_row(Source::Similar, Some(Icon::Search), cx).into_any_element());
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let similar_row = None::<AnyElement>;
        // Photos whose files weren't found on disk, while there are any.
        let missing_row = self.has_missing().then(|| self.source_row(Source::Missing, None, cx).into_any_element());
        let folder_tree = if host::FILES { self.render_folder_tree(cx) } else { None };
        // Folders with no directory on disk (the sample shoot, Apple Photos albums), by name.
        let folders: Vec<_> = self
            .named_folders()
            .iter()
            .map(|(name, _)| self.source_row(Source::Folder(name.clone()), Some(Icon::Folder), cx).into_any_element())
            .collect();
        // Collections, with imported ones (e.g. Apple Photos albums) under their own heading.
        let mut groups: Vec<Option<String>> = Vec::new();
        for c in &self.catalog.collections {
            if !groups.contains(&c.group) {
                groups.push(c.group.clone());
            }
        }
        groups.sort_by_key(|g| g.is_some());
        let mut collections = vec![self.source_row(Source::OnThisDay, None, cx).into_any_element()];
        for group in groups {
            if let Some(name) = &group {
                collections.push(
                    div()
                        .h(px(t.controls.xsmall))
                        .flex()
                        .items_center()
                        .px(px(t.spacing.small))
                        .text_size(px(t.typography.caption))
                        .text_color(p.text_muted)
                        .child(name.clone())
                        .into_any_element(),
                );
            }
            // Sets first and unfolded, each collection under the set it is in.
            collections.extend(self.render_collection_rows(None, &group, 0, cx));
        }
        let new_collection = self.render_new_collection_button(cx);
        // Without files there are no disks, no folders on them and nothing to import: the
        // section is only the photos that came under a name (the sample shoot), if there are any.
        let folders_section = (host::FILES || !folders.is_empty()).then(|| {
            section()
                .child(workspace_header(Side::LibraryLeft, Section::Folders, title("Folders", cx).when(host::FILES, |e| {
                    e.child(Tooltip::new(
                        ui::shortcut_hint("Import photos", Command::Import, cx),
                        IconButton::new("Add folder", icon(Icon::Plus, layout::ICON, p.text_muted))
                            .id(ui::id("add-folder"))
                            .variant(IconVariant::Ghost)
                            .size(IconSize::Small)
                            .on_click(cx.listener(|this, _, window, cx| this.open_import(window, cx))),
                    ).id(ui::id("add-folder-tip")))
                }), cx))
                // The disks and their folders, as a tree.
                .children(folder_tree)
                // Then the photos that have no folder on disk, by the name they came under.
                .when(host::FILES && !folders.is_empty(), |e| {
                    e.child(
                        div()
                            .h(px(t.controls.xsmall))
                            .flex()
                            .items_center()
                            .gap(px(t.spacing.small))
                            .px(px(t.spacing.small))
                            .text_size(px(t.typography.caption))
                            .text_color(p.text_muted)
                            .child(icon(Icon::HardDrive, layout::ICON_SMALL, p.text_muted))
                            .child("Not in a folder on disk"),
                    )
                })
                .children(folders)
        });
        let catalog = section()
            .child(workspace_header(Side::LibraryLeft, Section::Catalog, title("Catalog", cx), cx))
            .children(catalog_rows).children(similar_row).children(missing_row).into_any_element();
        // A collection dropped on the title leaves its set for the top level.
        let collection_title = title("Collections", cx)
            .id("collections-title").debug_selector(|| "collections-title".into())
            .drag_over::<crate::collections::DraggedCollection>(move |style, _, _, _| style.bg(p.muted))
            .on_drop(cx.listener(|this, dragged: &crate::collections::DraggedCollection, _, cx| {
                this.move_collection(&dragged.id, None, cx);
            }))
            .child(new_collection);
        let collections = section()
            .child(workspace_header(Side::LibraryLeft, Section::Collections, collection_title, cx))
            .children(collections).into_any_element();
        let dates = section().border_b_0().debug_selector(|| "dates-section".into())
            .child(workspace_header(Side::LibraryLeft, Section::Dates, title("Dates", cx), cx))
            .child(self.dates_tree(cx)).into_any_element();
        let places = crate::map::SUPPORTED.then(|| self.render_places_panel(cx));
        let sections = self.workspace_ordered(Side::LibraryLeft, [
            (Section::Catalog, Some(catalog)),
            (Section::Folders, folders_section.map(IntoElement::into_any_element)),
            (Section::Collections, Some(collections)),
            (Section::Dates, Some(dates)),
        ], cx);
        div()
            .id("library-sources").debug_selector(|| "workspace-left".into())
            .w(px(width)).flex_none().overflow_y_scroll().bg(p.surface)
            .border_r_1().border_color(p.border)
            .children(sections).children(places)
    }

    fn grid_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let t = theme(cx);
        let visible = self.visible_order();
        let columns = self.columns.max(1);
        let row_count = visible.len().div_ceil(columns);
        let empty = visible.is_empty();
        let gap = t.spacing.medium;
        // Only the rows on screen are built, so the grid stays fast at any catalog size.
        let rows = uniform_list(
            "grid-rows",
            row_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let start = (range.start * columns).min(visible.len());
                let end = (range.end * columns).min(visible.len());
                this.request_visible_thumbs(&visible[start..end], cx);
                range
                    .map(|row| {
                        let start = row * columns;
                        let ids = &visible[start..(start + columns).min(visible.len())];
                        let mut cells: Vec<_> =
                            ids.iter().map(|&id| this.grid_cell(id, cx).into_any_element()).collect();
                        while cells.len() < columns {
                            cells.push(div().flex_1().into_any_element());
                        }
                        div().w_full().flex().gap(px(gap)).pb(px(gap)).children(cells)
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.grid_scroll)
        .size_full();
        div()
            .id("grid")
            .debug_selector(|| "grid-viewport".into())
            .flex_1()
            .min_h(px(0.0))
            .px(px(t.spacing.large))
            .pt(px(t.spacing.large))
            .when(!empty, |e| e.child(rows))
            .when(empty, |e| {
                e.child(
                    EmptyState::new("No photos match")
                        .id(ui::id("grid-empty"))
                        .icon(icon(Icon::Search, 24.0, p.text_muted))
                        .description(if host::FILES {
                            "Try another filter, search or source, or import photos."
                        } else {
                            "Try another filter, search or source."
                        }),
                )
            })
            .into_any_element()
    }

    /// The Library's middle column: filter bar, the current view's body, and the toolbar.
    fn library_main(&mut self, body: AnyElement, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        if self.workspace.clear_view(self.module) {
            return div().flex_1().min_w(px(0.0)).flex().flex_col().bg(p.background).child(body);
        }
        let t = theme(cx);
        let shown = self.visible_order().len();
        let total = self.source_count(&self.source);
        let count_label = format!("{shown} of {total} photos · {} selected", self.selected_count());
        let view = self.library_view;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let video_status = (view == LibraryView::Grid
            && self.video_availability.missing(crate::video::Tool::Ffmpeg)
            && self.catalog.contains(self.selected)
            && self.scrub_clip_for(self.selected).is_some())
            .then(|| self.video_availability.notice(
                cx.weak_entity(), &[crate::video::Tool::Ffmpeg], false,
            )).flatten()
            .map(|row| row.p(px(t.spacing.small)).bg(p.surface));
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let video_status: Option<gpui_pre::Div> = None;
        let view_button = |target: LibraryView, glyph: Icon, label: &'static str, command: Command, cx: &mut Context<Self>| {
            Tooltip::new(
                ui::shortcut_hint(label, command, cx),
                IconButton::new(label, icon(glyph, layout::ICON, p.text))
                    .id(ui::id(label))
                    .variant(if view == target { IconVariant::Secondary } else { IconVariant::Ghost })
                    .size(IconSize::Small)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_library_view(target, cx);
                        if target == LibraryView::Map { this.show_map_filmstrip(window, cx); }
                    })),
            )
            .id(ui::id(&format!("{label}-tip")))
        };
        let mut views: Vec<AnyElement> = vec![
            view_button(LibraryView::Grid, Icon::Grid, "Grid view", Command::ShowLibrary, cx).into_any_element(),
            view_button(LibraryView::Gallery, Icon::Gallery, "Gallery view", Command::ShowGallery, cx).into_any_element(),
            view_button(LibraryView::Timeline, Icon::Timeline, "Timeline view", Command::ShowTimeline, cx).into_any_element(),
        ];
        if crate::map::SUPPORTED {
            views.push(div().id("map-view-target").child(view_button(LibraryView::Map, Icon::MapPin, "Map view", Command::ShowMap, cx))
                .on_drag_move(cx.listener(|app, drag: &gpui_pre::DragMoveEvent<crate::collections::DraggedPhotos>, window, cx| {
                    if app.library_view != LibraryView::Map && drag.bounds.contains(&drag.event.position) {
                        app.set_library_view(LibraryView::Map, cx);
                        app.show_map_filmstrip(window, cx);
                    }
                })).into_any_element());
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        views.push(div().debug_selector(|| "library-people".into()).child(
            mkit::button::Button::new("People").id(ui::id("people-view-button"))
                .size(mkit::button::Size::Small)
                .variant(if view == LibraryView::People { mkit::button::Variant::Secondary } else { mkit::button::Variant::Ghost })
                .on_click(cx.listener(|app, _, _, cx| app.set_library_view(LibraryView::People, cx))),
        ).into_any_element());
        let review_views: Vec<_> = self
            .review_view_buttons()
            .into_iter()
            .map(|(target, glyph, label, tip)| view_button(target, glyph, label, tip, cx))
            .collect();
        let lights = self.review.lights.chrome_opacity();
        let filter_modes = self.render_filter_modes(cx);
        let filter_rows = self.render_filter_rows(cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let similarity = self.similarity_toolbar(cx);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let similarity = None::<AnyElement>;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let display_status = Some(self.display_status(cx));
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let display_status = None::<AnyElement>;
        div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .bg(p.background)
            .child(
                div()
                    .opacity(lights)
                    .min_h(ui::scaled(layout::TOOLBAR, cx))
                    .flex_none()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(t.spacing.small))
                    .px(px(t.spacing.medium))
                    .py(px(t.spacing.xsmall))
                    .bg(p.surface)
                    .border_b_1()
                    .border_color(p.border)
                    .child(filter_modes)
                    .children(display_status),
            )
            .children(filter_rows.into_iter().map(|row| row.opacity(lights)))
            .children(similarity)
            .children(video_status)
            .child(body)
            .child(
                div()
                    .min_h(ui::scaled(layout::TOOLBAR, cx))
                    .flex_none()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(t.spacing.small))
                    .px(px(t.spacing.medium))
                    .py(px(t.spacing.xsmall))
                    .bg(p.surface)
                    .border_t_1()
                    .border_color(p.border)
                    .opacity(lights)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(t.spacing.xsmall))
                            .children(views)
                            .child(div().mx(px(t.spacing.xsmall)).child(ui::vertical_rule(cx)))
                            .children(review_views)
                            .child(div().mx(px(t.spacing.xsmall)).child(ui::vertical_rule(cx)))
                            .child(Tooltip::new(
                                ui::shortcut_hint("Develop", Command::ShowDevelop, cx),
                                IconButton::new("Open in Develop", icon(Icon::Sliders, layout::ICON, p.text))
                                    .id(ui::id("open-develop"))
                                    .variant(IconVariant::Ghost)
                                    .size(IconSize::Small)
                                    .on_click(cx.listener(|this, _, _, cx| this.set_module(Module::Develop, cx))),
                            ).id(ui::id("open-develop-tip"))),
                    )
                    .child(
                        div().flex().items_center().gap(px(t.spacing.xsmall))
                            .when(self.source == Source::Similar, |sort| sort.child("Ranked by similarity"))
                            .when(self.source != Source::Similar, |sort| sort
                                .child(div().text_size(px(t.typography.caption)).text_color(p.text_muted).child("Sort"))
                                .child(div().w(ui::scaled(130.0, cx)).child(self.sort_select.clone()))),
                    )
                    .child(
                        div()
                            .text_size(px(t.typography.caption))
                            .text_color(p.text_muted)
                            .truncate()
                            .child(count_label),
                    )
                    .child(
                        div()
                            .w(px(180.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(t.spacing.small))
                            .child(div().text_size(px(t.typography.caption)).text_color(p.text_muted).child("Thumbnails"))
                            .child(div().flex_1().child(self.thumb_size.clone())),
                    ),
            )
    }

    fn grid_cell(&mut self, id: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        // The active photo gets the bright frame; the rest of a multi-selection a quieter one.
        let active = id == self.selected;
        let selected = self.is_selected(id);
        let image = self.thumb_image(id);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let scrub = self.grid_scrub_image(id);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let image = scrub.as_ref().map(|(_, image)| image.clone()).or(image);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let clip = self.scrub_clip_for(id);
        let failed = self.thumb_failed.get(&id).cloned();
        use crate::settings::*;
        let expanded = self.prefs.value(&GRID_CELLS) == crate::appearance::GridCells::Expanded;
        let stack_badge = self.prefs.value(&GRID_STACK).then(|| self.stack_badge(id, cx)).flatten();
        let show_name = self.prefs.value(&GRID_NAME);
        let show_rating = self.prefs.value(&GRID_RATING);
        let show_label = self.prefs.value(&GRID_LABEL);
        let show_dimensions = self.prefs.value(&GRID_DIMENSIONS);
        let show_status = self.prefs.value(&GRID_STATUS);
        let photo = self.catalog.photo(id);
        let stars: SharedString = "★".repeat(photo.rating as usize).into();
        let rejected = photo.rejected();
        let label = self.catalog.label_index(&photo.label);
        let color = label.filter(|_| self.prefs.value(&GRID_TINT));
        let tint = |base| color.map_or(base, |index| ui::label_tint(index, base));
        let background = tint(if selected { p.muted } else { p.surface });
        let hover = tint(p.muted);
        let edited = self.prefs.value(&GRID_EDITED).then(|| photo.is_edited()).unwrap_or(false);
        let keywords = self.prefs.value(&GRID_KEYWORDS).then_some(photo.keywords.len()).filter(|count| *count > 0);
        let copy_badge = show_status.then(|| crate::copies::copy_badge(photo, false)).flatten();
        let missing = show_status && self.catalog.is_missing(id);
        let duration = show_status.then_some(photo.exif.video).flatten().map(crate::video::Info::duration_label);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let duration = if let Some((position, _)) = &scrub {
            Some(format!("{}.{:01}", crate::video::time_label(position / 1000), position % 1000 / 100))
        } else if show_status {
            duration.or_else(|| clip.and_then(|clip| self.catalog.photo(clip).exif.video).map(crate::video::Info::duration_label))
        } else {
            None
        };
        let xmp_badge = (show_status && (photo.xmp.file_changed || photo.xmp.error.is_some())).then(|| self.metadata_status(photo))
            .and_then(|status| match status {
                Status::FileNewer => Some("Metadata changed in another app"),
                Status::Conflict => Some("Metadata changed here and in another app"),
                Status::Failed => Some("Couldn't save metadata to the file"),
                _ => None,
            });
        let dimensions = photo.exif.dimensions.clone();
        let row_height = px(if expanded { t.typography.body + 5.0 } else { t.typography.caption + 4.0 });
        let file_line = show_name || show_label || show_rating;
        let details_line = show_dimensions || self.prefs.value(&GRID_EDITED) || self.prefs.value(&GRID_KEYWORDS);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let scrub_target = clip.map(|clip| crate::video::scrub::target(id, clip, cx));
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let scrub_target: Option<gpui_pre::AnyElement> = None;
        let tile = div()
            .id(("grid-cell", id))
            .debug_selector(|| format!("grid-cell-{id}"))
            .flex_1()
            .min_w(px(0.0))
            .p(px(if expanded { t.spacing.medium } else { t.spacing.small }))
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .rounded(px(t.radii.large))
            .cursor_pointer()
            .bg(background)
            .border_2()
            .border_color(if active {
                p.text
            } else if selected {
                p.text_muted
            } else {
                gpui_pre::transparent_black().into()
            })
            .hover(move |s| s.bg(hover))
            .child(
                div()
                    .relative()
                    .w_full()
                    .aspect_ratio(if expanded { 1.25 } else { 1.5 })
                    .debug_selector(move || format!("grid-image-{}-{id}", if expanded { "expanded" } else { "compact" }))
                    .rounded(px(t.radii.small))
                    .overflow_hidden()
                    .bg(p.elevated)
                    .when_some(image, |e, image| {
                        e.child(
                            img(image)
                                .size_full()
                                .object_fit(if expanded { ObjectFit::Contain } else { ObjectFit::Cover })
                                .when(rejected, |i| i.opacity(ui::REJECTED_OPACITY)),
                        )
                    })
                    .children(scrub_target)
                    .when_some(failed, |e, message| {
                        e.child(
                            div().size_full().child(Tooltip::new(
                                message,
                                div()
                                    .size_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(t.typography.caption))
                                    .text_color(p.text_muted)
                                    .child("Can't read this file"),
                            ).id(ui::id(&format!("unreadable-{id}-tip")))),
                        )
                    })
                    .when(self.prefs.value(&GRID_FLAG) && photo.flag != Flag::Unflagged, |e| {
                        e.child(
                            div()
                                .absolute()
                                .debug_selector(move || format!("grid-flag-{id}"))
                                .top(px(5.0))
                                .left(px(5.0))
                                .size(px(18.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(t.radii.small))
                                .bg(ui::rgba(0x0a0a0a, 0.75))
                                .child(icon(if rejected { Icon::FlagRejected } else { Icon::FlagFilled }, 11.0, ui::PHOTO_TEXT)),
                        )
                    })
                    .when_some(copy_badge, |e, badge| e.child(div().absolute().left(px(5.0)).bottom(px(5.0)).child(badge)))
                    .when_some(duration, |e, time| e.child(div().absolute().top(px(5.0)).right(px(5.0))
                        .debug_selector(move || format!("video-duration-{id}"))
                        .px(px(t.spacing.small)).rounded(px(t.radii.small))
                        .bg(ui::rgba(0x0a0a0a, 0.8)).text_color(ui::PHOTO_TEXT)
                        .text_size(px(t.typography.caption)).child(time)))
                    // A file that isn't on disk.
                    .when(missing, |e| {
                        e.child(div().absolute().right(px(5.0)).bottom(px(5.0)).debug_selector(move || format!("missing-badge-{id}")).child(crate::folders_panel::missing_badge(cx)))
                    })
                    .children(stack_badge)
                    .when_some(xmp_badge, |e, tip| {
                        e.child(
                            div().absolute().bottom(px(5.0)).right(px(5.0)).child(Tooltip::new(
                                tip,
                                div()
                                    .size(px(18.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(t.radii.small))
                                    .bg(ui::rgba(0x0a0a0a, 0.75))
                                    .child(icon(Icon::Download, 11.0, ui::PHOTO_TEXT)),
                            ).id(ui::id(&format!("xmp-badge-{id}-tip")))),
                        )
                    }),
            )
            .when(file_line, |tile| tile.child(
                div().h(row_height).flex().items_center().justify_between().gap(px(t.spacing.xsmall))
                    .child(div().min_w(px(0.0)).flex().items_center().gap(px(t.spacing.xsmall))
                        .children(label.filter(|_| show_label).map(|index| ui::label_dot(index, 8.0)
                            .debug_selector(move || format!("grid-label-{id}"))))
                        .when(show_name, |line| line.child(
                            div().min_w(px(0.0)).truncate().font_family(MONO)
                                .debug_selector(move || format!("grid-name-{id}"))
                                .text_size(px(if expanded { t.typography.body } else { t.typography.caption }))
                                .text_color(p.text_muted).child(photo.name.clone()),
                        )))
                    .when(show_rating && photo.rating > 0, |line| line.child(
                        div().flex_none().debug_selector(move || format!("grid-rating-{id}"))
                            .text_size(px(t.typography.caption)).child(stars),
                    )),
            ))
            .when(details_line, |tile| tile.child(
                div().h(row_height).flex().items_center().gap(px(t.spacing.xsmall))
                    .text_size(px(t.typography.caption)).text_color(p.text_muted)
                    .when(show_dimensions && !dimensions.is_empty(), |row| row.child(
                        div().min_w(px(0.0)).truncate()
                            .debug_selector(move || format!("grid-dimensions-{id}")).child(dimensions),
                    ))
                    .when(edited, |row| row.child(
                        div().flex_none().debug_selector(move || format!("grid-edited-{id}")).child("Edited"),
                    ))
                    .children(keywords.map(|count| {
                        div().min_w(px(0.0)).truncate().debug_selector(move || format!("grid-keywords-{id}"))
                            .child(if count == 1 { "1 keyword".into() } else { format!("{count} keywords") })
                    })),
            ))
            // Dragged onto a collection, the photo takes the rest of the selection with it.
            .when(!self.painting_keywords(), |tile| {
                let mut tile = tile.on_drag(self.dragged_from(id), |dragged, _, _, cx| cx.new(|_| dragged.label()));
                #[cfg(not(target_family = "wasm"))]
                {
                    let app = cx.entity().downgrade();
                    let generation = self.generation;
                    tile.interactivity().external_drag_payload(
                        move |_: &crate::collections::DraggedPhotos, window, cx| {
                            app.update(cx, |app, cx| {
                                if app.generation == generation {
                                    app.drag_photo_out(id, window.modifiers().alt, cx)
                                } else {
                                    None
                                }
                            }).ok().flatten()
                        },
                    );
                }
                tile
            })
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                if this.painting_keywords() { return; }
                let modifiers = e.modifiers();
                this.click_photo(id, modifiers, cx);
                // A double-click opens the photo; ⌘- and ⇧-clicks in quick succession don't.
                if e.click_count() >= 2 && !modifiers.secondary() && !modifiers.shift {
                    this.open_library_photo(this.prefs.value(&crate::settings::DOUBLE_CLICK_OPENS), cx);
                }
            }))
            .on_mouse_down(
                gpui_pre::MouseButton::Right,
                cx.listener(move |this, e: &gpui_pre::MouseDownEvent, window, cx| {
                    this.photo_context_menu(id, e.position, window, cx)
                }),
            );
        self.keyword_paint_tile(tile, id, cx)
    }

    fn render_library_right(&mut self, width: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let photo = self.photo().clone();
        self.thumb(self.selected, cx);
        let histogram = self.thumbs.get(&self.selected).map(|t| t.histogram.clone()).unwrap_or_default();
        let section = |section: Section, cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_col()
                .gap(px(t.spacing.small))
                .p(px(t.spacing.medium))
                .border_b_1()
                .border_color(p.border)
                .child(workspace_header(Side::LibraryRight, section, section_title(section.title(), cx), cx))
        };
        let quick = [
            (Param::Exposure, "Exposure", 1.0, 1.0 / 3.0),
            (Param::Contrast, "Contrast", 20.0, 5.0),
            (Param::Clarity, "Clarity", 20.0, 5.0),
            (Param::Vibrance, "Vibrance", 20.0, 5.0),
        ];
        let quick_rows: Vec<_> = quick
            .into_iter()
            .map(|(param, name, big, small)| {
                let lower = name.to_lowercase();
                let steps = [
                    (Icon::ChevronsLeft, format!("Decrease {lower} a lot"), -big),
                    (Icon::ChevronLeft, format!("Decrease {lower}"), -small),
                    (Icon::ChevronRight, format!("Increase {lower}"), small),
                    (Icon::ChevronsRight, format!("Increase {lower} a lot"), big),
                ];
                div()
                    .h(px(t.controls.small))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_color(p.text_muted).child(name))
                    .child(div().flex().gap(px(2.0)).children(steps.into_iter().map(|(glyph, label, delta)| {
                        IconButton::new(label.clone(), icon(glyph, layout::ICON, p.text))
                            .id(ui::id(&label))
                            .variant(IconVariant::Secondary)
                            .size(IconSize::Small)
                            .on_click(cx.listener(move |this, _, _, cx| this.adjust(param, delta, cx)))
                    })))
            })
            .collect();
        let label_width = ui::scaled(layout::LABEL, cx);
        let meta = |label: &str, value: String, mono: bool| {
            div()
                .flex()
                .gap(px(t.spacing.small))
                .child(div().w(label_width).flex_none().text_color(p.text_muted).child(label.to_owned()))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .when(mono, |e| e.font_family(MONO).text_size(px(t.typography.caption)))
                        .child(value),
                )
        };
        let exposure = match (photo.exif.shutter.is_empty(), photo.exif.aperture.is_empty()) {
            (false, false) => format!("{} at {}", photo.exif.shutter, photo.exif.aperture),
            _ => "Unknown".into(),
        };
        let iso = photo.exif.iso.strip_prefix("ISO ").unwrap_or("Unknown").to_string();
        let captured = photo.capture_label(self.prefs.region());
        let location = photo.gps().map(|gps| {
            let (lat, lon) = (gps.lat, gps.lon);
            format!(
                "{:.4}° {}, {:.4}° {}",
                lat.abs(),
                if lat < 0.0 { "S" } else { "N" },
                lon.abs(),
                if lon < 0.0 { "W" } else { "E" }
            )
        });
        let altitude = photo.gps().and_then(|gps| gps.altitude).map(|height| self.prefs.region().altitude_label(height));
        let xmp_status = self.render_xmp_status(&photo, cx);
        let several = self.selected_count() > 1;

        let histogram = section(Section::Histogram, cx).child(static_histogram(&histogram, 68.0, cx));
        let quick_develop = section(Section::QuickDevelop, cx)
                    .child(labelled("Preset", cx).child(div().flex_1().min_w(px(0.0)).child(self.quick_preset.clone())))
                    .children(quick_rows)
                    .when(several, |e| {
                        e.child(
                            Button::new("Sync settings…")
                                .id(ui::id("library-sync-settings"))
                                .variant(ButtonVariant::Secondary)
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| this.open_sync_settings(cx))),
                        )
                    });
        let keywording = section(Section::Keywording, cx).child(self.keywords.clone())
            .when(crate::keywords::SUPPORTED, |panel| panel.child(self.render_keyword_list(cx)));
        use crate::photo_metadata::View as MetadataView;
        let view = self.metadata_panel.view;
        let camera_view = matches!(view, MetadataView::Default | MetadataView::Exif);
        let video = photo.exif.video;
        let metadata = section(Section::Metadata, cx)
            .border_b_0()
            .child(self.render_metadata_fields(cx))
            .when(view == MetadataView::Default, |panel| {
                panel.children(photo.plugin_fields.iter().map(|(id, (label, value))| {
                    let selector = format!("metadata-plugin-{id}");
                    meta(label, value.clone(), false).debug_selector(move || selector.clone())
                }))
            })
            .when(view == MetadataView::Default, |panel| {
                panel.child(labelled("Label", cx).child(div().flex_1().min_w(px(0.0)).child(self.render_label_swatches(cx))))
            })
            .child(div().mt(px(t.spacing.xsmall)).flex().flex_col().gap(px(t.spacing.small))
                .when(camera_view || view == MetadataView::Minimal, |rows| rows
                    .child(meta("File name", photo.name.clone(), true))
                    .when(photo.is_virtual_copy(), |rows| rows.child(meta("Copy name", photo.copy_name.clone(), false))))
                .when(camera_view, |rows| rows
                    .child(meta("Captured", captured.clone(), true)
                        .debug_selector(move || format!("metadata-captured-{captured}")))
                    .children(altitude.map(|height| meta("Altitude", height, true)))
                    .child(meta("Dimensions", photo.exif.dimensions.clone(), true))
                    .when_some(video, |rows, video| rows.child(meta("Duration", video.duration_label(), true)))
                    .when(video.is_none(), |rows| rows.child(meta("Exposure", exposure, true))
                        .child(meta("ISO", iso, true))
                        .when(!photo.exif.camera.is_empty(), |rows| rows.child(meta("Camera", photo.exif.camera.clone(), false)))
                        .child(meta("Lens", photo.exif.lens.clone(), false))
                        .when(view == MetadataView::Exif, |rows| rows.child(meta("Focal length", photo.exif.focal.clone(), true)))))
                .when(matches!(view, MetadataView::Default | MetadataView::Location), |rows| {
                    if let Some(location) = location {
                        let id = photo.id;
                        let gps = photo.gps().unwrap();
                        let names = crate::places::names_of(&photo).join(" › ");
                        rows.child(meta("GPS", location, true))
                            .when(!names.is_empty(), |rows| rows.child(meta("Suggested place", names, false)))
                            .when(crate::map::SUPPORTED, |rows| rows.child(div().id("metadata-mini-map")
                                .debug_selector(|| "metadata-mini-map".into()).overflow_hidden().cursor_pointer()
                                .child(crate::map::mini_map(gps))
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    app.show_on_map(id, cx);
                                    app.show_map_filmstrip(window, cx);
                                }))))
                            .when(view == MetadataView::Location && crate::map::SUPPORTED, |rows| rows.child(
                                Button::new("Use suggested place names").id(ui::id("accept-place-names")).size(ButtonSize::Small)
                                    .on_click(cx.listener(move |app, _, _, cx| app.accept_suggested_names(&[id], cx)))))
                    } else if view == MetadataView::Location {
                        rows.child(meta("GPS", "Unavailable".to_string(), false))
                    } else {
                        rows
                    }
                }))
            .children(xmp_status);
        let sections = self.workspace_ordered(Side::LibraryRight, [
            (Section::Histogram, video.is_none().then(|| histogram.into_any_element())),
            (Section::QuickDevelop, video.is_none().then(|| quick_develop.into_any_element())),
            (Section::Keywording, Some(keywording.into_any_element())),
            (Section::Metadata, Some(metadata.into_any_element())),
        ], cx);
        div()
            .id("library-inspector").debug_selector(|| "workspace-right".into())
            .w(px(width)).flex_none().overflow_y_scroll().bg(p.surface)
            .border_l_1().border_color(p.border)
            .children(sections)
    }

    /// How the selected photo's metadata stands against its file, with the actions that apply.
    fn render_xmp_status(&mut self, photo: &crate::catalog::Photo, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        let t = theme(cx);
        if photo.is_virtual_copy() {
            let id = photo.id;
            return Some(
                div()
                    .id("copy-status")
                    .mt(px(t.spacing.small))
                    .flex()
                    .flex_col()
                    .gap(px(t.spacing.small))
                    .child(
                        div()
                            .text_color(p.text_muted)
                            .child("A virtual copy: its settings and metadata are kept in the catalog, not in the file."),
                    )
                    .child(
                        div().flex().child(
                            Button::new("Set copy as master")
                                .id(ui::id("copy-set-master"))
                                .variant(ButtonVariant::Secondary)
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(move |this, _, _, cx| this.set_copy_as_master(id, cx))),
                        ),
                    )
                    .into_any_element(),
            );
        }
        // The rest is about the photo's file: what of the catalog's metadata is in it.
        if !host::FILES {
            return None;
        }
        let path = metadata::writable_path(photo)?;
        let file = match crate::metadata_policy::WritePolicy::for_app(self).store(path) {
            metadata::Store::Sidecar(sidecar) => sidecar.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
            _ => "the file".into(),
        };
        let button = |label: &'static str, id: &str, primary: bool| {
            Button::new(label)
                .id(ui::id(id))
                .variant(if primary { ButtonVariant::Secondary } else { ButtonVariant::Ghost })
                .size(ButtonSize::Small)
        };
        let read = button("Read from file", "xmp-read", true)
            .on_click(cx.listener(|this, _, _, cx| this.read_selected_metadata(cx)));
        let (text, actions, warn): (String, Vec<AnyElement>, bool) = match self.metadata_status(photo) {
            Status::CatalogOnly => return None,
            Status::InSync => match metadata::store_for(path) {
                metadata::Store::Sidecar(sidecar) if !sidecar.exists() => ("Nothing to save yet".into(), vec![], false),
                _ => (format!("Up to date in {file}"), vec![], false),
            },
            Status::CatalogNewer => (
                format!("Changes not saved to {file}"),
                vec![
                    button("Save to file", "xmp-save", true)
                        .on_click(cx.listener(|this, _, _, cx| this.save_selected_metadata(cx)))
                        .into_any_element(),
                ],
                false,
            ),
            Status::FileNewer | Status::Conflict => (
                if self.metadata_status(photo) == Status::Conflict {
                    "Changed here and in another app".into()
                } else {
                    "Changed in another app".into()
                },
                vec![
                    button("Review differences", "xmp-review", true)
                        .on_click(cx.listener(|this, _, _, cx| this.review_xmp_differences(cx)))
                        .into_any_element(),
                    read.into_any_element(),
                    button("Overwrite file", "xmp-overwrite", false)
                        .on_click(cx.listener(|this, _, _, cx| this.save_selected_metadata(cx)))
                        .into_any_element(),
                ],
                true,
            ),
            Status::Failed => (
                format!("Couldn't save to {file}: {}", photo.xmp.error.clone().unwrap_or_default()),
                vec![
                    button("Try again", "xmp-retry", true)
                        .on_click(cx.listener(|this, _, _, cx| this.save_selected_metadata(cx)))
                        .into_any_element(),
                ],
                true,
            ),
        };
        Some(
            div()
                .id("xmp-status")
                .mt(px(t.spacing.small))
                .p(px(t.spacing.small))
                .rounded(px(t.radii.medium))
                .when(warn, |e| e.bg(p.muted))
                .flex()
                .flex_col()
                .gap(px(t.spacing.small))
                .child(
                    div()
                        .flex()
                        .gap(px(t.spacing.small))
                        .child(div().w(ui::scaled(layout::LABEL, cx)).flex_none().text_color(p.text_muted).child("XMP"))
                        .child(div().flex_1().min_w(px(0.0)).text_color(if warn { p.text } else { p.text_muted }).child(text)),
                )
                .when(!actions.is_empty(), |e| e.child(div().flex().gap(px(t.spacing.small)).children(actions)))
                .into_any_element(),
        )
    }
}

fn labelled(label: &'static str, cx: &mut Context<Laika>) -> Div {
    let p = palette(cx);
    let t = theme(cx);
    div()
        .flex()
        .items_center()
        .gap(px(t.spacing.small))
        .child(div().w(ui::scaled(layout::LABEL, cx)).flex_none().text_color(p.text_muted).child(label.to_owned()))
}

impl Laika {
    fn render_places_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let open = self.map.places_tree_open;
        let rows = if open { self.places_rows() } else { Vec::new() };
        let saved = self.catalog.saved_places.clone();
        let p = palette(cx);
        div().px(px(9.0)).py(px(6.0)).border_t_1().border_color(p.border)
            .child(list_row("places-toggle", false, cx)
                .child(icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }, layout::ICON_SMALL, p.text_muted))
                .child("Places").on_click(cx.listener(|app, _, _, cx| {
                    app.map.places_tree_open = !app.map.places_tree_open;
                    cx.notify();
                })))
            .children(rows.into_iter().map(|(row, has_children)| {
                let expanded = self.map.place_branches.contains(&row.path);
                let selected = self.source == Source::Place(row.path.clone());
                let select = row.path.clone();
                list_row(format!("place-{}", row.path), selected, cx).pl(px(5.0 + row.depth as f32 * 14.0))
                    .when(has_children, |line| line.child(div().id(ui::id(&format!("expand-{}", row.path)))
                        .child(icon(if expanded { Icon::ChevronDown } else { Icon::ChevronRight }, layout::ICON_SMALL, p.text_muted))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            cx.stop_propagation();
                            if !app.map.place_branches.remove(&row.path) { app.map.place_branches.insert(row.path.clone()); }
                            cx.notify();
                        }))))
                    .child(div().flex_1().truncate().child(row.title))
                    .child(numeric(row.count.to_string(), cx))
                    .on_click(cx.listener(move |app, _, _, cx| app.set_source(Source::Place(select.clone()), cx)))
            }))
            .children(saved.into_iter().enumerate().map(|(index, place)| {
                let name = if place.private { format!("{} · Private", place.name) } else { place.name.clone() };
                list_row(format!("saved-place-{index}"), false, cx)
                    .child(icon(Icon::MapPin, layout::ICON_SMALL, p.text_muted)).child(name)
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.set_library_view(LibraryView::Map, cx);
                        app.go_to_saved_place(place.at, cx);
                        app.show_map_filmstrip(window, cx);
                    }))
                    .on_mouse_down(gpui_pre::MouseButton::Right, cx.listener(move |app, event: &gpui_pre::MouseDownEvent, window, cx| {
                        app.open_menu(crate::history::MenuTarget::SavedPlace(index), event.position, window, cx);
                    }))
            })).into_any_element()
    }
}
