//! The desktop Album workspace and its catalog-specific session state.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_pre::{
    AnyElement, ClickEvent, Context, IntoElement, MouseButton, MouseDownEvent, Window, div,
    prelude::*, px,
};
use mkit::button::{Button, Size, Variant};
use mkit::empty_state::EmptyState;
use serde_json::{Value, json};

use super::{
    Album,
    canvas::{CanvasState, Zoom},
    inspector::PhotoInspector,
    layout::Breakpoint,
    page_editor::{CanvasEditor, PageInspector},
    templates::LayoutFields,
};
use crate::app::{Laika, Module};
use crate::assets::Icon;
use crate::catalog::{Catalog, Flag, PhotoId, Source};
use crate::history::MenuTarget;
use crate::ui::{self, palette, theme};
use crate::workspace::{Edge, Section, Side, workspace_header};

pub(crate) const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));

const DEFAULT_EXPANDED: &[Section] = &[Section::Albums, Section::AlbumLayouts, Section::AlbumPhoto];

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) enum TrayFilter {
    #[default]
    All,
    Unplaced,
    Picks,
    MissingAlt,
}

impl TrayFilter {
    const ALL: [Self; 3] = [Self::All, Self::Unplaced, Self::Picks];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Unplaced => "Unplaced",
            Self::Picks => "Picks",
            Self::MissingAlt => "Missing Alt Text",
        }
    }
}

struct TrayOrder {
    revision: u64,
    album: String,
    filter: TrayFilter,
    ids: Rc<[PhotoId]>,
}

pub(crate) struct AlbumWorkspace {
    recent: Vec<String>,
    pub(crate) filter: TrayFilter,
    pub(crate) breakpoint: Breakpoint,
    pub(crate) canvas: CanvasState,
    pub(super) inspector: Option<PhotoInspector>,
    pub(super) layout_fields: Option<LayoutFields>,
    pub(super) page_inspector: Option<PageInspector>,
    pub(super) story_panel: super::story::Panel,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(super) saved_templates: Option<super::saved_templates::Panel>,
    pub(super) canvas_page_editor: Option<CanvasEditor>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(super) output_panel: Option<gpui_pre::Entity<super::output::Panel>>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(super) theme_panel: Option<gpui_pre::Entity<super::theme::Panel>>,
    expanded: Vec<Section>,
    solo: bool,
    tray_order: RefCell<Option<TrayOrder>>,
}

impl Default for AlbumWorkspace {
    fn default() -> Self {
        Self {
            recent: Vec::new(),
            filter: TrayFilter::All,
            breakpoint: Breakpoint::Desktop,
            canvas: CanvasState::default(),
            inspector: None,
            layout_fields: None,
            page_inspector: None,
            story_panel: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            saved_templates: None,
            canvas_page_editor: None,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            output_panel: None,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            theme_panel: None,
            expanded: DEFAULT_EXPANDED.to_vec(),
            solo: false,
            tray_order: RefCell::default(),
        }
    }
}

impl AlbumWorkspace {
    pub(crate) fn to_json(&self) -> Value {
        json!({
            "recent": self.recent,
            "expanded": self.expanded.iter().map(|section| section.id()).collect::<Vec<_>>(),
            "solo": self.solo,
        })
    }

    pub(crate) fn restore(&mut self, value: &Value) {
        *self = Self::default();
        if let Some(recent) = value["recent"].as_array() {
            self.recent = recent
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
        }
        if let Some(expanded) = value["expanded"].as_array() {
            self.expanded = Side::AlbumLeft
                .sections()
                .iter()
                .chain(Side::AlbumRight.sections())
                .copied()
                .filter(|section| expanded.iter().any(|id| id.as_str() == Some(section.id())))
                .collect();
        }
        self.solo = value["solo"].as_bool().unwrap_or(false);
    }

    pub(crate) fn solo(&self) -> bool {
        self.solo
    }

    #[cfg(test)]
    pub(crate) fn photo_open(&self) -> bool {
        self.expanded.contains(&Section::AlbumPhoto)
    }

    pub(crate) fn active_in<'a>(&self, catalog: &'a Catalog) -> Option<&'a Album> {
        self.recent
            .iter()
            .find_map(|id| catalog.albums.get(id))
            .or_else(|| catalog.albums.iter().last())
    }
}

impl Laika {
    pub(super) fn render_no_albums(&self, cx: &mut Context<Self>) -> AnyElement {
        const DESCRIPTION: &str = "Make an album from photos you've picked";
        let has_selection = self.has_photos();
        let has_picks = self.catalog.photos().iter().any(|photo| photo.picked());
        let muted = palette(cx).text_muted;
        let create = div()
            .debug_selector(|| "album-empty-selection".into())
            .child(Button::new("New Album from Selection")
                .id(ui::id("album-empty-selection"))
                .size(Size::Small)
                .disabled(!has_selection)
                .on_click(cx.listener(|app, _, _, cx| app.new_album_from_selection(cx))));
        let picks = div()
            .debug_selector(|| "album-empty-picks".into())
            .child(Button::new("New Album from Picks")
                .id(ui::id("album-empty-picks"))
                .size(Size::Small)
                .variant(Variant::Outline)
                .disabled(!has_picks)
                .on_click(cx.listener(|app, _, _, cx| app.new_album_from_picks(cx))));
        div()
            .debug_selector(|| DESCRIPTION.into())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(EmptyState::new("No albums")
                .id(ui::id("empty-albums"))
                .description(DESCRIPTION)
                .icon(ui::icon(Icon::Gallery, 24.0, muted))
                .action(div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex().flex_wrap().justify_center().gap(px(8.0))
                        .child(create).child(picks))
                    .when(!has_selection, |actions| {
                        const REASON: &str = "Select photos in Library to create an album from the selection.";
                        actions.child(div().debug_selector(|| REASON.into())
                            .text_color(muted).text_center().child(REASON))
                    })
                    .when(has_selection && !has_picks, |actions| {
                        actions.child(div().text_color(muted).text_center()
                            .child("Flag photos as picks to create an album from picks."))
                    })))
            .into_any_element()
    }

    pub(crate) fn album_unplaced_empty(&self) -> bool {
        self.album_workspace.filter == TrayFilter::Unplaced
            && self.active_album().is_some_and(|album| !album.cells.is_empty()
                && album.cells.iter().all(|cell| cell.placed))
    }

    pub(crate) fn active_album(&self) -> Option<&Album> {
        self.album_workspace.active_in(&self.catalog)
    }

    pub(crate) fn album_photo_selected(&self) -> bool {
        self.catalog.contains(self.selected) && self.active_album()
            .is_some_and(|album| album.cell(self.selected).is_some())
    }

    pub(crate) fn remember_album(&mut self, id: &str) {
        let recent = &mut self.album_workspace.recent;
        recent.retain(|other| other != id && self.catalog.albums.get(other).is_some());
        recent.insert(0, id.to_owned());
    }

    pub(crate) fn open_album_module(&mut self, cx: &mut Context<Self>) {
        if self.module != Module::Album
            && let Source::Collection(id) = &self.source
            && self.catalog.albums.get(id).is_some()
        {
            self.remember_album(&id.clone());
        }
        self.set_module(Module::Album, cx);
    }

    fn open_album(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.catalog.albums.get(id).is_none() {
            return;
        }
        self.cancel_album_focal(cx);
        self.undo_log.end_text_edit();
        self.album_workspace.filter = TrayFilter::All;
        self.remember_album(id);
        self.set_module(Module::Album, cx);
    }

    pub(crate) fn album_tray_order(&self) -> Rc<[PhotoId]> {
        let Some(album) = self.active_album() else {
            return Rc::from([]);
        };
        let revision = self.catalog.revision();
        let filter = self.album_workspace.filter;
        let mut cached = self.album_workspace.tray_order.borrow_mut();
        if let Some(order) = cached.as_ref()
            && order.revision == revision
            && order.album == album.collection
            && order.filter == filter
        {
            return order.ids.clone();
        }
        let ids: Rc<[PhotoId]> = album
            .cells
            .iter()
            .filter(|cell| self.catalog.contains(cell.photo))
            .filter(|cell| match filter {
                TrayFilter::All => true,
                TrayFilter::Unplaced => !cell.placed,
                TrayFilter::Picks => self.catalog.photo(cell.photo).flag == Flag::Picked,
                TrayFilter::MissingAlt => cell.needs_alt_text(),
            })
            .map(|cell| cell.photo)
            .collect();
        *cached = Some(TrayOrder {
            revision,
            album: album.collection.clone(),
            filter,
            ids: ids.clone(),
        });
        ids
    }

    pub(crate) fn restore_album_selection(&mut self) {
        if !self.album_photo_selected()
            && let Some(&first) = self.album_tray_order().first()
        {
            self.selected = first;
            self.selection = crate::selection::Selection::single(first);
        }
    }

    pub(crate) fn reconcile_album_selection(&mut self, cx: &mut Context<Self>) {
        if self.module == Module::Album && !self.album_photo_selected() {
            let first = self
                .album_tray_order()
                .first()
                .copied()
                .or_else(|| self.active_album()?.cells.first().map(|cell| cell.photo));
            if let Some(first) = first {
                self.select(first, cx);
            }
        }
        self.prune_selection(cx);
    }

    pub(crate) fn expand_album_photo(&mut self, cx: &mut Context<Self>) {
        if self.module != Module::Album || !self.album_photo_selected() {
            return;
        }
        self.workspace
            .show_section(Side::AlbumRight, Section::AlbumPhoto);
        if !self.album_workspace.expanded.contains(&Section::AlbumPhoto) {
            self.toggle_album_section(Side::AlbumRight, Section::AlbumPhoto, cx);
        }
    }

    pub(crate) fn album_tray_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.album_workspace.filter;
        let (placed, total) = self
            .active_album()
            .map_or((0, 0), |a| (a.placed_count(), a.cells.len()));
        div()
            .flex()
            .items_center()
            .gap(px(theme(cx).spacing.small))
            .children(TrayFilter::ALL.into_iter().chain(
                (current == TrayFilter::MissingAlt).then_some(TrayFilter::MissingAlt),
            ).map(|filter| {
                let id = format!("album-tray-{}", filter.label());
                let button = Button::new(filter.label())
                    .id(ui::id(&id))
                    .size(Size::Small)
                    .variant(if filter == current {
                        Variant::Secondary
                    } else {
                        Variant::Ghost
                    })
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.album_workspace.filter = filter;
                        app.prune_selection(cx);
                        window.focus(&app.focus, cx);
                        cx.notify();
                    }));
                div().debug_selector(move || id.clone()).child(button)
            }))
            .child(
                div()
                    .id("album-tray-count")
                    .debug_selector(|| "album-tray-count".into())
                    .child(format!("{placed} of {total} placed")),
            )
            .into_any_element()
    }

    pub(crate) fn toggle_album_solo(&mut self, cx: &mut Context<Self>) {
        self.album_workspace.solo = !self.album_workspace.solo;
        if self.album_workspace.solo {
            let keep = self
                .workspace
                .visible(Side::AlbumRight)
                .into_iter()
                .find(|section| self.album_workspace.expanded.contains(section));
            self.album_workspace.expanded.retain(|section| {
                !Side::AlbumRight.sections().contains(section) || Some(*section) == keep
            });
        }
        cx.notify();
    }

    fn toggle_album_section(&mut self, side: Side, section: Section, cx: &mut Context<Self>) {
        let state = &mut self.album_workspace;
        if state.expanded.contains(&section) {
            state.expanded.retain(|&open| open != section);
        } else {
            if side == Side::AlbumRight && state.solo {
                state
                    .expanded
                    .retain(|open| !side.sections().contains(open));
            }
            state.expanded.push(section);
        }
        cx.notify();
    }

    pub(crate) fn render_album(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (left, right) = self.workspace_widths(window);
        let stage_width = f32::from(window.viewport_size().width)
            - left
            - right
            - crate::workspace::DIVIDER * f32::from(u8::from(left > 0.0) + u8::from(right > 0.0));
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if left > 0.0 && self.active_album().is_some()
            && self.album_workspace.expanded.contains(&Section::AlbumLayouts)
            && self.workspace.section_shown(Side::AlbumLeft, Section::AlbumLayouts)
        {
            self.sync_album_templates(cx);
        }
        let left_panel = (left > 0.0)
            .then(|| self.render_album_panel(Side::AlbumLeft, left, None, None, None, None, cx));
        let right_panel = (right > 0.0).then(|| {
            if self.album_workspace.expanded.contains(&Section::AlbumLayout)
                && self.workspace.section_shown(Side::AlbumRight, Section::AlbumLayout)
            {
                self.sync_album_layout_fields(cx);
            }
            let photo = (self.album_workspace.expanded.contains(&Section::AlbumPhoto)
                && self.workspace.section_shown(Side::AlbumRight, Section::AlbumPhoto)
                && self.album_photo_selected())
                .then(|| self.render_album_photo_inspector(window, cx));
            let page = if self.album_workspace.expanded.contains(&Section::AlbumPage)
                && self.workspace.section_shown(Side::AlbumRight, Section::AlbumPage)
            {
                self.render_page_inspector(window, cx).map(|page| {
                    div().child(page).child(self.render_album_story(window, cx)).into_any_element()
                })
            } else {
                None
            };
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            let output = if self.album_workspace.expanded.contains(&Section::AlbumOutput)
                && self.workspace.section_shown(Side::AlbumRight, Section::AlbumOutput)
            {
                self.render_album_output(window, cx)
            } else {
                None
            };
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            let output = None;
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            let theme = if self.album_workspace.expanded.contains(&Section::AlbumTheme)
                && self.workspace.section_shown(Side::AlbumRight, Section::AlbumTheme)
            {
                self.render_album_theme(window, cx)
            } else {
                None
            };
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            let theme = None;
            self.render_album_panel(Side::AlbumRight, right, photo, page, theme, output, cx)
        });
        let toolbar = self
            .workspace
            .shown(Module::Album, Edge::Top)
            .then(|| self.render_album_toolbar(cx));
        let canvas = self.render_album_page(stage_width, cx);
        let filmstrip = self.render_workspace_filmstrip(window, cx);
        div()
            .id("album-module")
            .debug_selector(|| "album-module".into())
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .children(toolbar)
            .when(!self.can_arrange_album() && self.active_album().is_some(), |workspace| {
                let skin = palette(cx);
                let style = theme(cx);
                workspace.child(
                    div()
                        .debug_selector(|| "album-breakpoint-note".into())
                        .px(px(style.spacing.medium))
                        .py(px(style.spacing.xsmall))
                        .border_b_1().border_color(skin.border)
                        .bg(skin.surface)
                        .text_size(px(style.typography.caption))
                        .text_color(skin.text_muted)
                        .child("Tablet and Phone follow Desktop photo order. Customize this view in Layout.")
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .children(left_panel)
                    .when(left > 0.0, |row| {
                        row.child(self.workspace_divider(Edge::Left, left, cx))
                    })
                    .child(canvas)
                    .when(right > 0.0, |row| {
                        row.child(self.workspace_divider(Edge::Right, right, cx))
                    })
                    .children(right_panel),
            )
            .children(filmstrip)
            .into_any_element()
    }

    fn render_album_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let t = theme(cx);
        let active = self.active_album();
        let title = active
            .and_then(|album| self.catalog.collection(&album.collection))
            .map_or("Album", |collection| collection.name.as_str())
            .to_owned();
        let breakpoint = self.album_workspace.breakpoint;
        let zoom = self.album_workspace.canvas.zoom;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let output = self.album_output_buttons(cx);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let output: [AnyElement; 0] = [];
        div()
            .id("album-toolbar")
            .debug_selector(|| "album-toolbar".into())
            .flex_none()
            .min_h(ui::scaled(ui::layout::TOOLBAR, cx))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(t.spacing.small))
            .px(px(t.spacing.medium))
            .bg(p.surface)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .flex_1()
                    .min_w(px(90.0))
                    .child(div().truncate().text_color(p.text).child(title))
                    .children(active.map(|album| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(t.spacing.xsmall))
                            .when(album.exported.is_some() && album.changed, |status| {
                                status.child(
                                    div()
                                        .flex_none()
                                        .size(px(5.0))
                                        .rounded_full()
                                        .bg(p.text_muted),
                                )
                            })
                            .child(
                                div()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_color(p.text_muted)
                                    .text_size(px(t.typography.caption))
                                    .child(export_status(album)),
                            )
                    })),
            )
            .children(Breakpoint::ALL.map(|size| {
                let id = format!("album-breakpoint-{}", size.id());
                let button = Button::new(size.label())
                    .id(ui::id(&id))
                    .size(Size::Small)
                    .disabled(active.is_none())
                    .variant(if size == breakpoint {
                        Variant::Secondary
                    } else {
                        Variant::Ghost
                    })
                    .on_click(cx.listener(move |app, _, window, cx| {
                        if app.album_workspace.breakpoint != size {
                            app.cancel_album_gesture(cx);
                            cx.stop_active_drag(window);
                            app.album_workspace.breakpoint = size;
                            cx.notify();
                        }
                    }));
                div().debug_selector(move || id.clone()).child(button)
            }))
            .children(Zoom::ALL.map(|level| {
                let id = format!("album-zoom-{}", level.label());
                let button = Button::new(level.label())
                    .id(ui::id(&id))
                    .size(Size::Small)
                    .variant(if level == zoom {
                        Variant::Secondary
                    } else {
                        Variant::Ghost
                    })
                    .disabled(active.is_none())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.album_workspace.canvas.zoom = level;
                        cx.notify();
                    }));
                div().debug_selector(move || id.clone()).child(button)
            }))
            .children(output)
            .child(crate::develop_help::panel_help("album", "Album", cx))
            .into_any_element()
    }

    fn render_album_panel(
        &self,
        side: Side,
        width: f32,
        mut photo: Option<AnyElement>,
        mut page_panel: Option<AnyElement>,
        mut theme_panel: Option<AnyElement>,
        mut output: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        let t = theme(cx);
        let active = self.active_album();
        let sections = side
            .sections()
            .iter()
            .copied()
            .map(|section| {
                if section == Section::AlbumPhoto && !self.album_photo_selected() {
                    return (section, None);
                }
                let open = self.album_workspace.expanded.contains(&section);
                let entity = cx.weak_entity();
                let header = crate::develop::panel_trigger(
                    &format!("album-panel-{}", section.id()),
                    section.title(),
                    open,
                    cx,
                )
                .on_toggle(move |_, cx| {
                    entity
                        .update(cx, |app, cx| app.toggle_album_section(side, section, cx))
                        .ok();
                });
                let content = match section {
                    Section::AlbumPhoto => photo.take(),
                    Section::AlbumPage => page_panel.take(),
                    Section::AlbumTheme => theme_panel.take(),
                    Section::AlbumOutput => output.take(),
                    _ => open.then(|| self.album_section_content(section, active, cx)),
                };
                (
                    section,
                    Some(
                        div()
                            .border_b_1()
                            .border_color(p.border)
                            .child(workspace_header(side, section, header, cx))
                            .children(content.map(|body| {
                                div()
                                    .px(px(t.spacing.medium))
                                    .pb(px(t.spacing.medium))
                                    .child(body)
                            }))
                            .into_any_element(),
                    ),
                )
            })
            .collect::<Vec<_>>();
        let panels = self.workspace_ordered(side, sections, cx);
        let id = if side == Side::AlbumLeft {
            "workspace-left"
        } else {
            "workspace-right"
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .w(px(width))
            .min_h(px(0.0))
            .flex_none()
            .overflow_y_scroll()
            .bg(p.surface)
            .children(panels)
            .into_any_element()
    }

    fn album_section_content(
        &self,
        section: Section,
        album: Option<&Album>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        let t = theme(cx);
        if section == Section::Albums {
            return div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(t.spacing.xsmall))
                .child(new_album_button("album-new", cx))
                .children(self.catalog.albums.iter().rev().filter_map(|entry| {
                    let id = entry.collection.clone();
                    let menu_id = id.clone();
                    let name = self.catalog.collection(&id)?.name.clone();
                    let selected = album.is_some_and(|current| current.collection == id);
                    Some(
                        div()
                            .w_full()
                            .id(ui::id(&format!("album-entry-{id}")))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |app, e: &MouseDownEvent, window, cx| {
                                    app.open_menu(
                                        MenuTarget::Collection(menu_id.clone()),
                                        e.position,
                                        window,
                                        cx,
                                    );
                                }),
                            )
                            .child(
                                Button::new(name)
                                    .id(ui::id("album-entry"))
                                    .size(Size::Small)
                                    .variant(if selected {
                                        Variant::Secondary
                                    } else {
                                        Variant::Ghost
                                    })
                                    .on_click(cx.listener(
                                        move |app, _: &ClickEvent, window, cx| {
                                            app.open_album(&id, cx);
                                            window.focus(&app.focus, cx);
                                        },
                                    )),
                            ),
                    )
                }))
                .into_any_element();
        }
        let Some(album) = album else {
            return div().into_any_element();
        };
        if section == Section::AlbumLayouts {
            return self.render_layout_templates(album, cx);
        }
        if section == Section::AlbumLayout {
            return self.render_album_grid_settings(album, cx);
        }
        let description = match section {
            _ => String::new(),
        };
        div()
            .text_color(p.text_muted)
            .text_size(px(t.typography.caption))
            .child(description)
            .into_any_element()
    }
}

pub(super) fn new_album_button(
    id: &'static str,
    cx: &mut Context<Laika>,
) -> impl IntoElement + use<> {
    let button = Button::new("New Album…")
        .id(ui::id(id))
        .leading(ui::icon(Icon::Plus, 14.0, palette(cx).text))
        .size(Size::Small)
        .variant(Variant::Secondary)
        .on_click(cx.listener(|app, _, _, cx| app.new_empty_album(cx)));
    div().debug_selector(move || id.into()).child(button)
}

pub(super) fn album_title<'a>(album: &'a Album, app: &'a Laika) -> &'a str {
    if album.page.title.trim().is_empty() {
        app.catalog
            .collection(&album.collection)
            .map_or("Album", |collection| collection.name.as_str())
    } else {
        &album.page.title
    }
}

fn export_status(album: &Album) -> String {
    let Some(export) = &album.exported else {
        return "Not exported".into();
    };
    let date =
        chrono::DateTime::from_timestamp(export.at, 0).map(|at| at.format(" %-d %b").to_string());
    let folder = export.folder.display();
    date.map_or_else(
        || format!("Exported to {folder}"),
        |date| format!("Exported{date} to {folder}"),
    )
}
