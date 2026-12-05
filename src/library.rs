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

use crate::app::{LibraryView, Module, Laika};
use crate::assets::Icon;
use crate::catalog::{Flag, Source};
use crate::histogram::static_histogram;
use crate::host;
use crate::imaging::Param;
use crate::metadata::{self, Status};
use crate::ui::{self, MONO, icon, layout, list_row, numeric, palette, section_title, theme};

impl Laika {
    pub fn render_library(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let view = self.library_view;
        if view == LibraryView::Gallery {
            return self.render_gallery(window, cx).into_any_element();
        }
        let lights = self.review.lights.chrome_opacity();
        let left = div().flex().flex_none().opacity(lights).child(self.render_library_left(cx)).into_any_element();
        let body = match view {
            LibraryView::Timeline => self.render_timeline_body(window, cx),
            LibraryView::Loupe | LibraryView::Compare | LibraryView::Survey => self.render_review_body(cx),
            _ => {
                if std::mem::take(&mut self.reveal_pending) {
                    self.reveal_selection();
                }
                self.grid_body(cx)
            }
        };
        let main = self.library_main(body, cx).into_any_element();
        // The timeline's scrubber takes the inspector's place on the right.
        let right = (view != LibraryView::Timeline)
            .then(|| div().flex().flex_none().opacity(lights).child(self.render_library_right(cx)).into_any_element());
        div().flex_1().min_h(px(0.0)).flex().child(left).child(main).children(right).into_any_element()
    }

    fn source_row(&mut self, source: Source, leading: Option<Icon>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let selected = self.source == source;
        let count = self.catalog.count(&source);
        let name = self.catalog.source_name(&source);
        let indent = leading.is_some();
        // A collection you can add to (not a smart one) offers that on hover.
        let addable = match &source {
            Source::Collection(id) => {
                self.catalog.collections.iter().any(|c| c.id == *id && c.smart.is_none()).then(|| id.clone())
            }
            _ => None,
        };
        let add_button = addable.map(|id| {
            let n = self.selected_photos().len();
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

    fn render_library_left(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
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
        // Photos whose files weren't found on disk, while there are any.
        let missing_row = self.has_missing().then(|| self.source_row(Source::Missing, None, cx).into_any_element());
        let folder_tree = if host::FILES { self.render_folder_tree(cx) } else { None };
        // Folders with no directory on disk (the sample shoot, Apple Photos albums), by name.
        let folders: Vec<_> = self
            .catalog
            .named_folders()
            .into_iter()
            .map(|(name, _)| self.source_row(Source::Folder(name), Some(Icon::Folder), cx).into_any_element())
            .collect();
        // Collections, with imported ones (e.g. Apple Photos albums) under their own heading.
        let mut groups: Vec<Option<String>> = Vec::new();
        for c in &self.catalog.collections {
            if !groups.contains(&c.group) {
                groups.push(c.group.clone());
            }
        }
        groups.sort_by_key(|g| g.is_some());
        let mut collections = Vec::new();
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
                .child(title("Folders", cx).when(host::FILES, |e| {
                    e.child(Tooltip::new(
                        "Import photos  ⌘⇧I",
                        IconButton::new("Add folder", icon(Icon::Plus, layout::ICON, p.text_muted))
                            .id(ui::id("add-folder"))
                            .variant(IconVariant::Ghost)
                            .size(IconSize::Small)
                            .on_click(cx.listener(|this, _, window, cx| this.open_import(window, cx))),
                    ).id(ui::id("add-folder-tip")))
                }))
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
        div()
            .id("library-sources")
            .w(px(layout::LEFT_PANEL))
            .flex_none()
            .overflow_y_scroll()
            .bg(p.surface)
            .border_r_1()
            .border_color(p.border)
            .child(section().child(title("Catalog", cx)).children(catalog_rows).children(missing_row))
            .children(folders_section)
            .child(
                section()
                    .border_b_0()
                    .child(
                        // A collection dropped on the title leaves its set for the top level.
                        title("Collections", cx)
                            .id("collections-title")
                            .debug_selector(|| "collections-title".into())
                            .drag_over::<crate::collections::DraggedCollection>(move |style, _, _, _| style.bg(p.muted))
                            .on_drop(cx.listener(|this, dragged: &crate::collections::DraggedCollection, _, cx| {
                                this.move_collection(&dragged.id, None, cx);
                            }))
                            .child(new_collection),
                    )
                    .children(collections),
            )
    }

    fn grid_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let t = theme(cx);
        let visible = self.visible_photos();
        let columns = self.columns.max(1);
        let row_count = visible.len().div_ceil(columns);
        let empty = visible.is_empty();
        let gap = t.spacing.medium;
        // Only the rows on screen are built, so the grid stays fast at any catalog size.
        let rows = uniform_list(
            "grid-rows",
            row_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                range
                    .map(|row| {
                        let start = row * columns;
                        let ids: Vec<usize> = visible[start..(start + columns).min(visible.len())].to_vec();
                        let mut cells: Vec<_> =
                            ids.into_iter().map(|id| this.grid_cell(id, cx).into_any_element()).collect();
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
        let t = theme(cx);
        let shown = self.visible_photos().len();
        let total = self.catalog.count(&self.source);
        let count_label = format!("{shown} of {total} photos · {} selected", self.selected_photos().len());
        let view = self.library_view;
        let view_button = |target: LibraryView, glyph: Icon, label: &'static str, tip: &'static str, cx: &mut Context<Self>| {
            Tooltip::new(
                tip,
                IconButton::new(label, icon(glyph, layout::ICON, p.text))
                    .id(ui::id(label))
                    .variant(if view == target { IconVariant::Secondary } else { IconVariant::Ghost })
                    .size(IconSize::Small)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_library_view(target, cx))),
            )
            .id(ui::id(&format!("{label}-tip")))
        };
        let views = [
            view_button(LibraryView::Grid, Icon::Grid, "Grid view", "Grid  G", cx),
            view_button(LibraryView::Gallery, Icon::Gallery, "Gallery view", "Gallery  ⇧G", cx),
            view_button(LibraryView::Timeline, Icon::Timeline, "Timeline view", "Timeline  T", cx),
        ];
        let review_views: Vec<_> = self
            .review_view_buttons()
            .into_iter()
            .map(|(target, glyph, label, tip)| view_button(target, glyph, label, tip, cx))
            .collect();
        let lights = self.review.lights.chrome_opacity();
        let filter_modes = self.render_filter_modes(cx);
        let filter_rows = self.render_filter_rows(cx);
        div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .bg(p.background)
            .child(
                div()
                    .opacity(lights)
                    .h(px(layout::TOOLBAR))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(t.spacing.medium))
                    .px(px(t.spacing.large))
                    .bg(p.surface)
                    .border_b_1()
                    .border_color(p.border)
                    .child(filter_modes),
            )
            .children(filter_rows.into_iter().map(|row| row.opacity(lights)))
            .child(body)
            .child(
                div()
                    .h(px(layout::TOOLBAR))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(t.spacing.medium))
                    .px(px(t.spacing.large))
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
                                "Develop  D",
                                IconButton::new("Open in Develop", icon(Icon::Sliders, layout::ICON, p.text))
                                    .id(ui::id("open-develop"))
                                    .variant(IconVariant::Ghost)
                                    .size(IconSize::Small)
                                    .on_click(cx.listener(|this, _, _, cx| this.set_module(Module::Develop, cx))),
                            ).id(ui::id("open-develop-tip")))
                            .child(div().mx(px(t.spacing.small)).child(ui::vertical_rule(cx)))
                            .child(div().text_size(px(t.typography.caption)).text_color(p.text_muted).child("Sort"))
                            .child(div().w(px(130.0)).child(self.sort_select.clone())),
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
        let image = self.thumb(id, cx);
        let failed = self.thumb_failed.get(&id).cloned();
        let photo = self.catalog.photo(id);
        let stars: SharedString = "★".repeat(photo.rating as usize).into();
        let rejected = photo.rejected();
        let label = self.catalog.label_index(&photo.label);
        let copy_badge = crate::copies::copy_badge(photo, false);
        let missing = self.catalog.is_missing(id);
        let xmp_badge = match metadata::status(photo) {
            Status::FileNewer => Some("Metadata changed in another app"),
            Status::Conflict => Some("Metadata changed here and in another app"),
            Status::Failed => Some("Couldn't save metadata to the file"),
            _ => None,
        };
        div()
            .id(("grid-cell", id))
            .debug_selector(|| format!("grid-cell-{id}"))
            .flex_1()
            .min_w(px(0.0))
            .p(px(t.spacing.small))
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .rounded(px(t.radii.large))
            .cursor_pointer()
            .bg(if selected { p.muted } else { p.surface })
            .border_2()
            .border_color(if active {
                p.text
            } else if selected {
                p.text_muted
            } else {
                gpui_pre::transparent_black().into()
            })
            .hover(move |s| s.bg(p.muted))
            .child(
                div()
                    .relative()
                    .w_full()
                    .aspect_ratio(1.5)
                    .rounded(px(t.radii.small))
                    .overflow_hidden()
                    .bg(p.elevated)
                    .when_some(image, |e, image| {
                        e.child(
                            img(image)
                                .size_full()
                                .object_fit(ObjectFit::Cover)
                                .when(rejected, |i| i.opacity(ui::REJECTED_OPACITY)),
                        )
                    })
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
                    .when(photo.flag != Flag::Unflagged, |e| {
                        e.child(
                            div()
                                .absolute()
                                .top(px(5.0))
                                .left(px(5.0))
                                .size(px(18.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(t.radii.small))
                                .bg(ui::rgba(0x0a0a0a, 0.75))
                                .child(icon(if rejected { Icon::FlagRejected } else { Icon::FlagFilled }, 11.0, p.text)),
                        )
                    })
                    .when_some(copy_badge, |e, badge| e.child(div().absolute().left(px(5.0)).bottom(px(5.0)).child(badge)))
                    // A file that isn't on disk.
                    .when(missing, |e| {
                        e.child(div().absolute().right(px(5.0)).bottom(px(5.0)).debug_selector(move || format!("missing-badge-{id}")).child(crate::folders_panel::missing_badge(cx)))
                    })
                    .when_some(xmp_badge, |e, tip| {
                        e.child(
                            div().absolute().top(px(5.0)).right(px(5.0)).child(Tooltip::new(
                                tip,
                                div()
                                    .size(px(18.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(t.radii.small))
                                    .bg(ui::rgba(0x0a0a0a, 0.75))
                                    .child(icon(Icon::Download, 11.0, p.text)),
                            ).id(ui::id(&format!("xmp-badge-{id}-tip")))),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(t.spacing.xsmall))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .flex()
                            .items_center()
                            .gap(px(t.spacing.xsmall))
                            .children(label.map(|index| ui::label_dot(index, 8.0)))
                            .child(
                                div()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .font_family(MONO)
                                    .text_size(px(t.typography.caption))
                                    .text_color(p.text_muted)
                                    .child(photo.name.clone()),
                            ),
                    )
                    .child(div().flex_none().text_size(px(t.typography.caption)).child(stars)),
            )
            // Dragged onto a collection, the photo takes the rest of the selection with it.
            .on_drag(self.dragged_from(id), |dragged, _, _, cx| cx.new(|_| dragged.label()))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                let modifiers = e.modifiers();
                this.click_photo(id, modifiers, cx);
                // A double-click opens the photo; ⌘- and ⇧-clicks in quick succession don't.
                if e.click_count() >= 2 && !modifiers.platform && !modifiers.shift {
                    this.set_library_view(LibraryView::Loupe, cx);
                }
            }))
            .on_mouse_down(
                gpui_pre::MouseButton::Right,
                cx.listener(move |this, e: &gpui_pre::MouseDownEvent, window, cx| {
                    this.photo_context_menu(id, e.position, window, cx)
                }),
            )
    }

    fn render_library_right(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let photo = self.photo().clone();
        self.thumb(self.selected, cx);
        let histogram = self.thumbs.get(&self.selected).map(|t| t.histogram.clone()).unwrap_or_default();
        let section = |title: &'static str, cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_col()
                .gap(px(t.spacing.small))
                .p(px(t.spacing.medium))
                .border_b_1()
                .border_color(p.border)
                .child(section_title(title, cx))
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
        let meta = |label: &'static str, value: String, mono: bool| {
            div()
                .flex()
                .gap(px(t.spacing.small))
                .child(div().w(px(layout::LABEL)).flex_none().text_color(p.text_muted).child(label))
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
        let location = photo.exif.location.map(|(lat, lon)| {
            format!(
                "{:.4}° {}, {:.4}° {}",
                lat.abs(),
                if lat < 0.0 { "S" } else { "N" },
                lon.abs(),
                if lon < 0.0 { "W" } else { "E" }
            )
        });
        let xmp_status = self.render_xmp_status(&photo, cx);
        let several = self.selected_photos().len() > 1;

        div()
            .id("library-inspector")
            .w(px(layout::RIGHT_PANEL))
            .flex_none()
            .overflow_y_scroll()
            .bg(p.surface)
            .border_l_1()
            .border_color(p.border)
            .child(section("Histogram", cx).child(static_histogram(&histogram, 68.0, cx)))
            .child(
                section("Quick develop", cx)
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
                    }),
            )
            .child(section("Keywording", cx).child(self.keywords.clone()))
            .child(
                section("Metadata", cx)
                    .border_b_0()
                    .child(labelled("Title", cx).child(div().flex_1().min_w(px(0.0)).child(self.title_field.clone())))
                    .child(labelled("Caption", cx).child(div().flex_1().min_w(px(0.0)).child(self.caption_field.clone())))
                    .child(labelled("Label", cx).child(self.render_label_swatches(cx)))
                    .child(
                        div()
                            .mt(px(t.spacing.xsmall))
                            .flex()
                            .flex_col()
                            .gap(px(t.spacing.small))
                            .child(meta("File name", photo.name.clone(), true))
                            .when(photo.is_virtual_copy(), |e| e.child(meta("Copy name", photo.copy_name.clone(), false)))
                            .child(meta("Captured", photo.captured.clone(), true))
                            .child(meta("Dimensions", photo.exif.dimensions.clone(), true))
                            .child(meta("Exposure", exposure, true))
                            .child(meta("ISO", iso, true))
                            .when(!photo.exif.camera.is_empty(), |e| e.child(meta("Camera", photo.exif.camera.clone(), false)))
                            .child(meta("Lens", photo.exif.lens.clone(), false))
                            .when_some(location, |e, location| e.child(meta("Location", location, true))),
                    )
                    .children(xmp_status),
            )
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
        let file = match metadata::store_for(path) {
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
        let (text, actions, warn): (String, Vec<AnyElement>, bool) = match metadata::status(photo) {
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
                if metadata::status(photo) == Status::Conflict {
                    "Changed here and in another app".into()
                } else {
                    "Changed in another app".into()
                },
                vec![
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
                        .child(div().w(px(layout::LABEL)).flex_none().text_color(p.text_muted).child("XMP"))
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
        .child(div().w(px(layout::LABEL)).flex_none().text_color(p.text_muted).child(label))
}
