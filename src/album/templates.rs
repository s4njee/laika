//! Album template defaults and the Layouts and Layout panels.

use super::layout::{Flow, Grid, Packing, Span};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Template {
    #[default]
    Mixed,
    Square,
    Editorial,
    Single,
    Contact,
    Masonry,
    Hero,
    Filmstrip,
}

impl Template {
    pub const ALL: [Self; 8] = [
        Self::Mixed,
        Self::Square,
        Self::Editorial,
        Self::Single,
        Self::Contact,
        Self::Masonry,
        Self::Hero,
        Self::Filmstrip,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Mixed => "mixed-spans",
            Self::Square => "square-grid",
            Self::Editorial => "editorial-rows",
            Self::Single => "single-column",
            Self::Contact => "contact-sheet",
            Self::Masonry => "masonry-pairs",
            Self::Hero => "hero-grid",
            Self::Filmstrip => "filmstrip",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|template| template.id() == id)
            .unwrap_or_default()
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Mixed => "Mixed spans",
            Self::Square => "Square grid",
            Self::Editorial => "Editorial rows",
            Self::Single => "Single column",
            Self::Contact => "Contact sheet",
            Self::Masonry => "Masonry pairs",
            Self::Hero => "Hero + grid",
            Self::Filmstrip => "Filmstrip",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Mixed => "Adjustable spans",
            Self::Square => "Equal squares",
            Self::Editorial => "Alternating widths",
            Self::Single => "One photo per row",
            Self::Contact => "Compact with names",
            Self::Masonry => "Original proportions",
            Self::Hero => "Full-width lead",
            Self::Filmstrip => "Scroll sideways",
        }
    }

    pub fn grid(self) -> Grid {
        let mut grid = Grid::default();
        match self {
            Self::Mixed | Self::Square => {}
            Self::Editorial => {
                grid.row_ratio = 0.85;
                grid.packing = Packing::Ordered;
            }
            Self::Single => {
                grid.columns = 1;
                grid.row_ratio = 0.67;
            }
            Self::Contact => {
                grid.columns = 4;
                grid.gutter = 6.0;
            }
            Self::Masonry => {
                grid.columns = 2;
            }
            Self::Hero => {
                grid.row_ratio = 0.8;
                grid.packing = Packing::Ordered;
            }
            Self::Filmstrip => {
                grid.row_ratio = 0.6;
            }
        }
        grid
    }

    pub fn span(self, index: usize) -> Span {
        match self {
            Self::Editorial if matches!(index % 4, 0 | 3) => Span::new(2, 1),
            Self::Hero if index == 0 => Span::full(2),
            _ => Span::ONE,
        }
    }

    pub fn flow(self) -> Flow {
        match self {
            Self::Square => Flow::Square,
            Self::Masonry => Flow::Masonry,
            Self::Filmstrip => Flow::Filmstrip,
            _ => Flow::Grid,
        }
    }
}

use gpui_pre::{AnyElement, Context, Entity, IntoElement, Subscription, div, prelude::*, px, rgb};
use mkit::{
    button::{Button, Size, Variant},
    scrubbable_number_field::{ScrubbableNumberField, ValueCommitted},
};

use super::{
    Album,
    layout::{self, Breakpoint, Item},
    page::PageStyle,
};
use crate::{
    app::Laika,
    ui::{self, palette, theme},
};

impl Laika {
    pub(super) fn render_layout_templates(
        &self,
        album: &Album,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let skin = palette(cx);
        let style = theme(cx);
        let active = album.layout_template();
        let can_arrange = self.can_arrange_album();
        let cards: Vec<_> = Template::ALL
            .into_iter()
            .map(|template| {
                let selected = template == active;
                div()
                    .id(ui::id(template.id()))
                    .debug_selector(move || format!("album-template-{}", template.id()))
                    .role(gpui_pre::accesskit::Role::Button)
                    .aria_label(template.name())
                    .aria_description(if selected {
                        "Current layout"
                    } else {
                        template.description()
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(style.spacing.xsmall))
                    .p(px(style.spacing.xsmall))
                    .rounded(px(style.radii.medium))
                    .border_1()
                    .border_color(if selected {
                        style.colors.accent
                    } else {
                        skin.border
                    })
                    .when(can_arrange, |card| {
                        card.focusable()
                            .tab_stop(true)
                            .hover(|card| card.bg(skin.elevated))
                            .focus_visible(|card| card.border_2().border_color(style.colors.accent))
                            .cursor_pointer()
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.apply_album_layout(template, cx)
                            }))
                    })
                    .when(!can_arrange, |card| {
                        card.opacity(0.6).a11y_synthetic_children(|builder| {
                            builder.parent_node().set_disabled();
                        })
                    })
                    .child(diagram(template, selected, album.theme.page()))
                    .child(
                        div()
                            .font_weight(gpui_pre::FontWeight::SEMIBOLD)
                            .child(template.name()),
                    )
                    .child(
                        div()
                            .text_color(skin.text_muted)
                            .child(template.description()),
                    )
                    .into_any_element()
            })
            .collect();
        let mut rows = Vec::new();
        let mut cards = cards.into_iter();
        while let Some(first) = cards.next() {
            rows.push(
                div()
                    .flex()
                    .gap(px(style.spacing.xsmall))
                    .child(first)
                    .children(cards.next()),
            );
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let saved = self.render_saved_album_templates(cx);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let saved: Option<AnyElement> = None;
        div()
            .id("album-layout-templates")
            .key_context("AlbumLayoutCards")
            .flex()
            .flex_col()
            .gap(px(style.spacing.small))
            .text_size(px(style.typography.caption))
            .children(rows)
            .child(
                div()
                    .text_color(skin.text_muted)
                    .child("Switching layouts keeps your captions and photo order."),
            )
            .children(saved)
            .into_any_element()
    }

    fn apply_album_layout(&mut self, template: Template, cx: &mut Context<Self>) {
        if !self.can_arrange_album() {
            return;
        }
        if self.edit_album("apply album layout", cx, |catalog, id| {
            catalog
                .albums
                .get_mut(id)
                .expect("active album")
                .apply_template(template)
        }) {
            self.album_workspace.canvas.gesture = Default::default();
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            {
                let generation = self.generation;
                let revision = self.catalog.revision();
                self.show_notice_with_action(
                    format!("Applied {}.", template.name()),
                    "Undo",
                    move |app, cx| {
                        if app.generation == generation && app.catalog.revision() == revision {
                            app.undo(cx);
                        }
                    },
                    cx,
                );
            }
        }
    }
}

fn diagram(template: Template, selected: bool, style: PageStyle) -> impl IntoElement {
    use gpui_pre::relative;

    let mut grid = template.grid();
    grid.gutter /= 6.0;
    let aspects = [1.45, 0.9, 1.65, 1.15, 1.35, 0.85];
    let items: Vec<_> = aspects
        .into_iter()
        .enumerate()
        .map(|(index, aspect)| {
            let span = if template == Template::Mixed && index == 0 {
                Span::new(2, 2)
            } else {
                template.span(index)
            };
            Item::new(index, span, aspect, false)
        })
        .collect();
    let layout = layout::arrange(grid, &items, Breakpoint::Desktop, template.flow());
    let width = 100.0;
    let scale = (38.0 / layout.height(width).max(1.0)).min(1.0);
    let inset = (1.0 - scale) / 2.0;
    div()
        .w_full()
        .h(px(44.0))
        .relative()
        .overflow_hidden()
        .rounded(px(3.0))
        .bg(rgb(style.background))
        .children(layout.placed.iter().enumerate().map(|(index, placed)| {
            let rect = layout.rect(placed, width);
            let color = if selected && index == 0 {
                style.accent
            } else {
                style.secondary_ink
            };
            div()
                .absolute()
                .left(relative(inset + rect.x * scale / width))
                .top(px(3.0 + rect.y * scale))
                .w(relative(rect.width * scale / width * 0.97))
                .h(px(rect.height * scale * 0.94))
                .rounded(px(1.0))
                .bg(rgb(color).opacity(if index % 2 == 0 { 0.8 } else { 0.52 }))
        }))
}

#[derive(Clone, Copy)]
enum GridField {
    Columns,
    Gutter,
    RowRatio,
}

impl GridField {
    const ALL: [Self; 3] = [Self::Columns, Self::Gutter, Self::RowRatio];

    fn settings(self, single: bool) -> (&'static str, f64, f64, f64, &'static str) {
        match self {
            Self::Columns => ("Columns", if single { 1.0 } else { 2.0 }, 6.0, 1.0, ""),
            Self::Gutter => ("Gutter", 0.0, 64.0, 1.0, "px"),
            Self::RowRatio => ("Row ratio", 0.25, 4.0, 0.05, ""),
        }
    }

    fn value(self, grid: Grid) -> f64 {
        match self {
            Self::Columns => f64::from(grid.columns),
            Self::Gutter => f64::from(grid.gutter),
            Self::RowRatio => f64::from(grid.row_ratio),
        }
    }

    fn set(self, grid: &mut Grid, value: f64, min_columns: f64) {
        match self {
            Self::Columns => grid.columns = value.round().clamp(min_columns, 6.0) as u8,
            Self::Gutter => grid.gutter = value as f32,
            Self::RowRatio => grid.row_ratio = value as f32,
        }
        *grid = grid.clamped();
    }
}

pub(super) struct LayoutFields {
    scope: (u64, String, Breakpoint, bool),
    fields: [Entity<ScrubbableNumberField>; 3],
    _subscriptions: Vec<Subscription>,
}

impl Laika {
    pub(super) fn sync_album_layout_fields(&mut self, cx: &mut Context<Self>) {
        let Some(album) = self.active_album() else {
            return;
        };
        let breakpoint = self.album_workspace.breakpoint;
        let grid = album.grid_override(breakpoint).unwrap_or_else(|| album.derived_grid(breakpoint));
        let scope = (
            self.generation, album.collection.clone(), breakpoint,
            breakpoint != Breakpoint::Desktop || grid.columns == 1,
        );
        if let Some(controls) = &self.album_workspace.layout_fields
            && controls.scope == scope
        {
            for (field, control) in GridField::ALL.into_iter().zip(&controls.fields) {
                control.update(cx, |control, cx| {
                    let value = field.value(grid);
                    if control.value() != value {
                        control.set_value(value, cx);
                    }
                });
            }
            return;
        }
        let mut subscriptions = Vec::new();
        let fields = GridField::ALL.map(|field| {
            let (label, min, max, step, unit) = field.settings(scope.3);
            let control = cx.new(|_| {
                ScrubbableNumberField::new(field.value(grid))
                    .label(label)
                    .bounds(Some(min), Some(max))
                    .step(step)
                    .unit(unit)
            });
            let (generation, album, breakpoint, _) = scope.clone();
            subscriptions.push(cx.subscribe(
                &control,
                move |app, _, event: &ValueCommitted, cx| {
                    if app.module == crate::app::Module::Album
                        && app.generation == generation
                        && app.album_workspace.breakpoint == breakpoint
                        && app
                            .active_album()
                            .is_some_and(|current| current.collection == album)
                    {
                        app.edit_album("change album grid", cx, |catalog, id| {
                            let album = catalog.albums.get_mut(id).expect("active album");
                            let grid = if let Some(index) = breakpoint.override_index() {
                                let Some(grid) = album.responsive_grids[index].as_mut() else { return false };
                                grid
                            } else {
                                &mut album.grid
                            };
                            let before = *grid;
                            field.set(grid, event.value, if breakpoint == Breakpoint::Desktop { 2.0 } else { 1.0 });
                            if *grid == before {
                                return false;
                            }
                            album.changed = true;
                            true
                        });
                    }
                },
            ));
            control
        });
        self.album_workspace.layout_fields = Some(LayoutFields {
            scope,
            fields,
            _subscriptions: subscriptions,
        });
    }
}

impl Laika {
    pub(super) fn render_album_grid_settings(
        &self,
        album: &Album,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let style = theme(cx);
        let breakpoint = self.album_workspace.breakpoint;
        let custom = album.grid_override(breakpoint);
        let grid = custom.unwrap_or_else(|| album.derived_grid(breakpoint));
        let controls = self
            .album_workspace
            .layout_fields
            .as_ref()
            .filter(|_| self.can_arrange_album() || custom.is_some());
        div()
            .flex()
            .flex_col()
            .gap(px(style.spacing.small))
            .children(breakpoint.override_index().map(|index| {
                div().debug_selector(|| "album-breakpoint-override".into()).child(
                    Button::new(if custom.is_some() { "Reset to Desktop layout" } else { "Customize this layout" })
                    .id(ui::id("album-breakpoint-override"))
                    .size(Size::Small).variant(Variant::Outline)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if app.album_workspace.breakpoint != breakpoint { return; }
                        app.edit_album("change breakpoint layout", cx, |catalog, id| {
                            let album = catalog.albums.get_mut(id).expect("active album");
                            if album.responsive_grids[index].take().is_some() {
                                for cell in &mut album.cells {
                                    cell.responsive_spans[index] = None;
                                }
                            } else {
                                album.responsive_grids[index] = Some(album.derived_grid(breakpoint));
                            }
                            album.changed = true;
                            true
                        });
                    })))
            }))
            .children(
                GridField::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(index, field)| {
                        let (label, _, _, _, unit) = field.settings(grid.columns == 1);
                        div()
                            .debug_selector(move || {
                                format!("album-grid-{}", label.to_lowercase().replace(' ', "-"))
                            })
                            .flex()
                            .flex_col()
                            .gap(px(style.spacing.xsmall))
                            .child(div().text_size(px(style.typography.caption)).child(label))
                            .child(if let Some(controls) = controls {
                                controls.fields[index].clone().into_any_element()
                            } else {
                                let value = field.value(grid);
                                let text = match field {
                                    GridField::Columns => format!("{value:.0}"),
                                    GridField::Gutter => format!("{value:.0} {unit}"),
                                    GridField::RowRatio => format!("{value:.2}"),
                                };
                                ui::numeric(text, cx).into_any_element()
                            })
                    }),
            )
            .into_any_element()
    }
}
