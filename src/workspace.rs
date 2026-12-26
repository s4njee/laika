//! Resizable workspace chrome and catalog-backed layouts for the desktop modules.

use gpui_pre::{
    AnyElement, ClickEvent, Context, Div, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, Stateful, Window, div, prelude::*, px,
};
use mkit::context_menu::MenuItem;
use serde_json::{Value, json};

use crate::app::{Laika, LibraryView, Module};
use crate::history::MenuTarget;
use crate::ui::{layout, palette, theme};

pub(crate) const DIVIDER: f32 = 5.0;
const CENTER_WIDTH: f32 = 420.0;
const CENTER_HEIGHT: f32 = 300.0;
const SIDES: u8 = (1 << Edge::Left as u8) | (1 << Edge::Right as u8);
const ALL_EDGES: u8 = 15;
pub(crate) const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

impl Edge {
    fn bit(self) -> u8 {
        1 << self as u8
    }

    fn id(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    fn limits(self) -> (f32, f32) {
        match self {
            Self::Left => (206.0, 440.0),
            Self::Right => (238.0, 480.0),
            Self::Bottom => (72.0, 230.0),
            Self::Top => unreachable!("The top bar has a fixed height"),
        }
    }

    fn direction(self) -> f32 {
        if self == Self::Left { 1.0 } else { -1.0 }
    }

    fn position(self, point: Point<Pixels>) -> f32 {
        f32::from(if self == Self::Bottom {
            point.y
        } else {
            point.x
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    DevelopLeft,
    DevelopRight,
    LibraryLeft,
    LibraryRight,
    AlbumLeft,
    AlbumRight,
}

impl Side {
    const ALL: [Self; 6] = [
        Self::DevelopLeft,
        Self::DevelopRight,
        Self::LibraryLeft,
        Self::LibraryRight,
        Self::AlbumLeft,
        Self::AlbumRight,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::DevelopLeft => "develop_left",
            Self::DevelopRight => "develop_right",
            Self::LibraryLeft => "library_left",
            Self::LibraryRight => "library_right",
            Self::AlbumLeft => "album_left",
            Self::AlbumRight => "album_right",
        }
    }

    fn module(self) -> Module {
        match self {
            Self::DevelopLeft | Self::DevelopRight => Module::Develop,
            Self::LibraryLeft | Self::LibraryRight => Module::Library,
            Self::AlbumLeft | Self::AlbumRight => Module::Album,
        }
    }

    pub(crate) fn sections(self) -> &'static [Section] {
        use Section::*;
        match self {
            Self::DevelopLeft => &[Navigator, Presets, Snapshots, History],
            Self::DevelopRight => &[
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                Quick,
                Histogram,
                Basic,
                ToneCurve,
                ColorMixer,
                ColorGrading,
                Detail,
                Lens,
                Transform,
                Effects,
                Calibration,
            ],
            Self::LibraryLeft => &[Catalog, Folders, Collections, Dates],
            Self::LibraryRight => &[Histogram, QuickDevelop, Keywording, Metadata],
            Self::AlbumLeft => &[Albums, AlbumLayouts],
            Self::AlbumRight => &[AlbumPhoto, AlbumLayout, AlbumPage, AlbumTheme, AlbumOutput],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    Navigator,
    Presets,
    Snapshots,
    History,
    Quick,
    Histogram,
    Basic,
    ToneCurve,
    ColorMixer,
    ColorGrading,
    Detail,
    Lens,
    Transform,
    Effects,
    Calibration,
    Catalog,
    Folders,
    Collections,
    Dates,
    QuickDevelop,
    Keywording,
    Metadata,
    Albums,
    AlbumLayouts,
    AlbumPhoto,
    AlbumLayout,
    AlbumPage,
    AlbumTheme,
    AlbumOutput,
}

impl Section {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Navigator => "navigator",
            Self::Presets => "presets",
            Self::Snapshots => "snapshots",
            Self::History => "history",
            Self::Quick => "quick",
            Self::Histogram => "histogram",
            Self::Basic => "basic",
            Self::ToneCurve => crate::tone_curve::PANEL,
            Self::ColorMixer => crate::color_mixer::PANEL,
            Self::ColorGrading => crate::color_grading::PANEL,
            Self::Detail => crate::detail_panel::PANEL,
            Self::Lens => crate::lens_panel::LENS_PANEL,
            Self::Transform => crate::lens_panel::TRANSFORM_PANEL,
            Self::Effects => "effects",
            Self::Calibration => crate::look_panels::CALIBRATION_PANEL,
            Self::Catalog => "catalog",
            Self::Folders => "folders",
            Self::Collections => "collections",
            Self::Dates => "dates",
            Self::QuickDevelop => "quick-develop",
            Self::Keywording => "keywording",
            Self::Metadata => "metadata",
            Self::Albums => "albums",
            Self::AlbumLayouts => "layouts",
            Self::AlbumPhoto => "photo",
            Self::AlbumLayout => "layout",
            Self::AlbumPage => "page",
            Self::AlbumTheme => "theme",
            Self::AlbumOutput => "output",
        }
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Navigator => "Navigator",
            Self::Presets => "Presets",
            Self::Snapshots => "Snapshots",
            Self::History => "History",
            Self::Quick => "Quick",
            Self::Histogram => "Histogram",
            Self::Basic => "Basic",
            Self::ToneCurve => "Tone curve",
            Self::ColorMixer => "Color mixer",
            Self::ColorGrading => "Color grading",
            Self::Detail => "Detail",
            Self::Lens => "Lens corrections",
            Self::Transform => "Transform",
            Self::Effects => "Effects",
            Self::Calibration => "Calibration",
            Self::Catalog => "Catalog",
            Self::Folders => "Folders",
            Self::Collections => "Collections",
            Self::Dates => "Dates",
            Self::QuickDevelop => "Quick develop",
            Self::Keywording => "Keywording",
            Self::Metadata => "Metadata",
            Self::Albums => "Albums",
            Self::AlbumLayouts => "Layouts",
            Self::AlbumPhoto => "Photo",
            Self::AlbumLayout => "Layout",
            Self::AlbumPage => "Page",
            Self::AlbumTheme => "Theme",
            Self::AlbumOutput => "Output",
        }
    }

    fn adjustment(self) -> bool {
        Side::DevelopRight.sections().contains(&self) && !matches!(self, Self::Quick | Self::Histogram)
    }
}

#[derive(Debug, PartialEq)]
struct Rails {
    left: f32,
    right: f32,
    bottom: f32,
    hidden: u8,
    // The groups are reversible, even when a single edge was hidden beforehand.
    before_sides: Option<u8>,
    before_all: Option<u8>,
}

impl Rails {
    fn new(module: Module) -> Self {
        Self {
            left: layout::LEFT_PANEL,
            right: layout::RIGHT_PANEL,
            bottom: layout::FILMSTRIP,
            hidden: if module == Module::Library {
                Edge::Bottom.bit()
            } else {
                0
            },
            before_sides: None,
            before_all: None,
        }
    }

    fn toggle(&mut self, edge: Edge) {
        self.hidden ^= edge.bit();
        self.before_all = None;
        if edge.bit() & SIDES != 0 {
            self.before_sides = None;
        }
    }

    fn toggle_sides(&mut self) {
        // 'Hide everything' can also be left directly by asking to see the side panels.
        self.before_all = None;
        if self.hidden & SIDES == SIDES {
            self.hidden = (self.hidden & !SIDES) | self.before_sides.take().unwrap_or(0);
        } else {
            self.before_sides = Some(self.hidden & SIDES);
            self.hidden |= SIDES;
        }
    }

    fn toggle_all(&mut self) {
        if self.hidden == ALL_EDGES {
            self.hidden = self.before_all.take().unwrap_or(0);
            if self.hidden & SIDES != SIDES {
                self.before_sides = None;
            }
        } else {
            self.before_all = Some(self.hidden);
            self.hidden = ALL_EDGES;
        }
    }

    fn width(&self, view: f32, scale: f32, left: bool, right: bool) -> (f32, f32) {
        let (left, right) = (
            if left { self.left * scale } else { 0.0 },
            if right { self.right * scale } else { 0.0 },
        );
        let dividers = DIVIDER * (u8::from(left > 0.0) + u8::from(right > 0.0)) as f32;
        let budget = (view - center_width(view) - dividers).max(0.0);
        let total = left + right;
        if total <= budget {
            return (left, right);
        }
        let min_left = if left > 0.0 {
            Edge::Left.limits().0 * scale
        } else {
            0.0
        };
        let min_right = if right > 0.0 {
            Edge::Right.limits().0 * scale
        } else {
            0.0
        };
        let minimum = min_left + min_right;
        if budget < minimum {
            return (min_left * budget / minimum, min_right * budget / minimum);
        }
        let ratio = (budget - minimum) / (total - minimum);
        (
            min_left + (left - min_left) * ratio,
            min_right + (right - min_right) * ratio,
        )
    }

    fn to_json(&self) -> Value {
        json!({
            "left": self.left, "right": self.right, "filmstrip": self.bottom,
            "hidden": self.hidden, "before_sides": self.before_sides, "before_all": self.before_all,
        })
    }

    fn restore(&mut self, value: &Value) {
        let size = |key: &str, edge: Edge, default: f32| {
            let (low, high) = edge.limits();
            value[key]
                .as_f64()
                .map_or(default, |size| (size as f32).clamp(low, high))
        };
        let bits = |key: &str, mask: u8| {
            value[key]
                .as_u64()
                .filter(|bits| *bits <= u64::from(mask))
                .map(|bits| bits as u8)
                .filter(|bits| *bits & !mask == 0)
        };
        self.left = size("left", Edge::Left, self.left);
        self.right = size("right", Edge::Right, self.right);
        self.bottom = size("filmstrip", Edge::Bottom, self.bottom);
        self.hidden = bits("hidden", ALL_EDGES).unwrap_or(self.hidden);
        self.before_sides = bits("before_sides", SIDES).filter(|_| self.hidden & SIDES == SIDES);
        self.before_all = bits("before_all", ALL_EDGES).filter(|_| self.hidden == ALL_EDGES);
    }
}

fn center_width(view: f32) -> f32 {
    CENTER_WIDTH.min(view * 0.44)
}

struct Sections {
    order: Vec<Section>,
    hidden: Vec<Section>,
}

impl Sections {
    fn new(side: Side) -> Self {
        Self {
            order: side.sections().to_vec(),
            hidden: Vec::new(),
        }
    }

    fn visible(&self) -> impl Iterator<Item = Section> + '_ {
        self.order
            .iter()
            .copied()
            .filter(|section| !self.hidden.contains(section))
    }

    fn neighbor(&self, section: Section, up: bool) -> Option<Section> {
        let mut others = self.visible();
        if up {
            return others.take_while(|&other| other != section).last();
        }
        others.find(|&other| other == section)?;
        others.next()
    }

    fn move_section(&mut self, section: Section, up: bool) {
        if let Some(other) = self.neighbor(section, up)
            && let (Some(from), Some(to)) = (
                self.order.iter().position(|&item| item == section),
                self.order.iter().position(|&item| item == other),
            )
        {
            self.order.swap(from, to);
        }
    }

    fn toggle(&mut self, section: Section) {
        if let Some(index) = self.hidden.iter().position(|&item| item == section) {
            self.hidden.remove(index);
        } else {
            self.hidden.push(section);
        }
    }

    fn restore(&mut self, side: Side, value: &Value) {
        let read = |key: &str| {
            value[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| {
                    let id = entry.as_str()?;
                    side.sections().iter().copied().find(|s| s.id() == id)
                })
        };
        let mut order = Vec::new();
        if side.sections().first() == Some(&Section::Quick) && !read("order").any(|s| s == Section::Quick) {
            order.push(Section::Quick);
        }
        for section in read("order").chain(side.sections().iter().copied()) {
            if !order.contains(&section) {
                order.push(section);
            }
        }
        self.order = order;
        self.hidden = read("hidden").collect();
    }
}

struct Drag {
    module: Module,
    edge: Edge,
    start: f32,
    size: f32,
}

pub(crate) struct Workspace {
    develop: Rails,
    library: Rails,
    album: Rails,
    sections: [Sections; Side::ALL.len()],
    pub(crate) solo: bool,
    drag: Option<Drag>,
    divider_focus: [gpui_pre::FocusHandle; 3],
}

impl Workspace {
    pub(crate) fn new(cx: &mut Context<Laika>) -> Self {
        Self {
            develop: Rails::new(Module::Develop),
            library: Rails::new(Module::Library),
            album: Rails::new(Module::Album),
            sections: Side::ALL.map(Sections::new),
            solo: false,
            drag: None,
            divider_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
        }
    }

    fn rails(&self, module: Module) -> &Rails {
        match module {
            Module::Develop => &self.develop,
            Module::Library => &self.library,
            Module::Album => &self.album,
        }
    }

    fn rails_mut(&mut self, module: Module) -> &mut Rails {
        match module {
            Module::Develop => &mut self.develop,
            Module::Library => &mut self.library,
            Module::Album => &mut self.album,
        }
    }

    pub(crate) fn shown(&self, module: Module, edge: Edge) -> bool {
        self.rails(module).hidden & edge.bit() == 0
    }

    pub(crate) fn clear_view(&self, module: Module) -> bool {
        self.rails(module).hidden == ALL_EDGES
    }

    pub(crate) fn visible(&self, side: Side) -> Vec<Section> {
        self.sections[side as usize].visible().collect()
    }

    pub(crate) fn section_shown(&self, side: Side, section: Section) -> bool {
        !self.sections[side as usize].hidden.contains(&section)
    }

    pub(crate) fn show_section(&mut self, side: Side, section: Section) {
        self.sections[side as usize].hidden.retain(|&item| item != section);
    }

    pub(crate) fn has_hidden(&self, module: Module) -> bool {
        Side::ALL
            .iter()
            .any(|&side| side.module() == module && !self.sections[side as usize].hidden.is_empty())
    }

    pub(crate) fn finish_drag(&mut self) {
        self.drag = None;
    }
}

impl Laika {
    pub(crate) fn workspace_to_json(&self) -> Value {
        let sections: serde_json::Map<_, _> = Side::ALL
            .iter()
            .map(|&side| {
                let sections = &self.workspace.sections[side as usize];
                let ids = |items: &[Section]| items.iter().map(|s| s.id()).collect::<Vec<_>>();
                (
                    side.id().into(),
                    json!({"order": ids(&sections.order), "hidden": ids(&sections.hidden)}),
                )
            })
            .collect();
        json!({
            "develop": self.workspace.develop.to_json(),
            "library": self.workspace.library.to_json(),
            "album": self.workspace.album.to_json(),
            "sections": sections,
            "solo": self.workspace.solo,
            "quick_open": self.quick.open,
            "expanded": Side::DevelopRight.sections().iter().copied()
                .filter(|&s| s.adjustment() && self.adjustment_open(s)).map(Section::id).collect::<Vec<_>>(),
        })
    }

    pub(crate) fn restore_workspace(&mut self, value: &Value) {
        if !SUPPORTED {
            return;
        }
        self.workspace.develop = Rails::new(Module::Develop);
        self.workspace.develop.restore(&value["develop"]);
        self.workspace.library = Rails::new(Module::Library);
        self.workspace.library.restore(&value["library"]);
        self.workspace.album = Rails::new(Module::Album);
        self.workspace.album.restore(&value["album"]);
        for side in Side::ALL {
            self.workspace.sections[side as usize].restore(side, &value["sections"][side.id()]);
        }
        self.workspace.solo = value["solo"].as_bool().unwrap_or(false);
        self.quick.open = value["quick_open"].as_bool().unwrap_or(true);
        self.basic_open = true;
        self.effects_open = false;
        self.open_panels.clear();
        if let Some(expanded) = value["expanded"].as_array() {
            for &section in Side::DevelopRight
                .sections()
                .iter()
                .filter(|section| section.adjustment())
            {
                let open = expanded.iter().any(|id| id.as_str() == Some(section.id()));
                self.set_adjustment_open(section, open);
            }
        }
        if self.workspace.solo {
            self.keep_one_adjustment();
        }
        self.workspace.finish_drag();
    }

    pub(crate) fn ensure_map_filmstrip(&mut self, cx: &mut Context<Self>) {
        if !self.workspace.shown(Module::Library, Edge::Bottom) {
            self.workspace.rails_mut(Module::Library).toggle(Edge::Bottom);
            cx.notify();
        }
    }

    pub(crate) fn toggle_workspace_edge(
        &mut self,
        edge: Edge,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace.rails_mut(self.module).toggle(edge);
        self.workspace_visibility_changed(window, cx);
    }

    pub(crate) fn toggle_workspace_sides(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.rails_mut(self.module).toggle_sides();
        self.workspace_visibility_changed(window, cx);
    }

    pub(crate) fn toggle_workspace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.rails_mut(self.module).toggle_all();
        self.workspace_visibility_changed(window, cx);
    }

    fn workspace_visibility_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.finish_drag();
        self.hover_reset();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(crate) fn workspace_widths(&self, window: &Window) -> (f32, f32) {
        if !SUPPORTED {
            return (
                layout::LEFT_PANEL,
                if self.module == Module::Library && self.library_view == LibraryView::Timeline {
                    0.0
                } else {
                    layout::RIGHT_PANEL
                },
            );
        }
        self.workspace.rails(self.module).width(
            f32::from(window.viewport_size().width),
            f32::from(window.rem_size()) / 16.0,
            self.workspace.shown(self.module, Edge::Left),
            self.workspace.shown(self.module, Edge::Right)
                && (self.module != Module::Library || self.library_view != LibraryView::Timeline),
        )
    }

    pub(crate) fn filmstrip_height(&self, window: &Window) -> f32 {
        if !SUPPORTED {
            return layout::FILMSTRIP;
        }
        let view = f32::from(window.viewport_size().height);
        let scale = f32::from(window.rem_size()) / 16.0;
        let ceiling = (view - CENTER_HEIGHT - (layout::HEADER + layout::TOOLBAR) * scale - DIVIDER)
            .max(Edge::Bottom.limits().0 * scale);
        (self.workspace.rails(self.module).bottom * scale).min(ceiling)
    }

    pub(crate) fn workspace_divider(
        &self,
        edge: Edge,
        size: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = palette(cx);
        let t = theme(cx);
        let bottom = edge == Edge::Bottom;
        let focus = self.workspace.divider_focus[match edge {
            Edge::Left => 0,
            Edge::Right => 1,
            Edge::Bottom => 2,
            Edge::Top => unreachable!(),
        }]
        .clone();
        let id = format!("workspace-divider-{}", edge.id());
        let (min, max) = edge.limits();
        let divider = div()
            .id(id.clone())
            .debug_selector(move || id.clone())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.border)
            .hover(move |style| style.bg(p.text_muted))
            .when(bottom, |divider| {
                divider.w_full().h(px(DIVIDER)).cursor_row_resize()
            })
            .when(!bottom, |divider| {
                divider.h_full().w(px(DIVIDER)).cursor_col_resize()
            })
            .child(
                div()
                    .bg(p.text_muted)
                    .rounded(px(t.radii.small))
                    .when(bottom, |grip| grip.w(px(26.0)).h(px(1.0)))
                    .when(!bottom, |grip| grip.w(px(1.0)).h(px(26.0))),
            )
            .key_context("WorkspaceDivider")
            .track_focus(&focus)
            .role(gpui_pre::accesskit::Role::Splitter)
            .aria_label(format!(
                "Resize {}",
                if bottom { "filmstrip" } else { edge.id() }
            ))
            .aria_orientation(if bottom {
                gpui_pre::accesskit::Orientation::Horizontal
            } else {
                gpui_pre::accesskit::Orientation::Vertical
            })
            .aria_numeric_value(f64::from(size))
            .aria_min_numeric_value(f64::from(min))
            .aria_max_numeric_value(f64::from(max))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, event: &MouseDownEvent, window, cx| {
                    window.focus(&focus, cx);
                    app.workspace.drag = Some(Drag {
                        module: app.module,
                        edge,
                        start: edge.position(event.position),
                        size,
                    });
                    cx.stop_propagation();
                }),
            )
            .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                let direction = match (bottom, event.keystroke.key.as_str()) {
                    (false, "left") | (true, "up") => -1.0,
                    (false, "right") | (true, "down") => 1.0,
                    _ => return,
                };
                app.resize_workspace(edge, size + direction * edge.direction() * 12.0, window, cx);
                cx.stop_propagation();
                window.prevent_default();
            }));
        if self.module == Module::Develop {
            crate::develop_help::on(divider, "Resize workspace panel", "Change how much room the panel takes.",
                if bottom { "Drag or press ↑ / ↓" } else { "Drag or press ← / →" })
        } else { divider }
    }

    pub(crate) fn drag_workspace(
        &mut self,
        event: &MouseMoveEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = &self.workspace.drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) || self.module != drag.module {
            self.workspace.finish_drag();
            return;
        }
        let edge = drag.edge;
        let target = drag.size + edge.direction() * (edge.position(event.position) - drag.start);
        self.resize_workspace(edge, target, window, cx);
    }

    fn resize_workspace(&mut self, edge: Edge, size: f32, window: &Window, cx: &mut Context<Self>) {
        let view = f32::from(window.viewport_size().width);
        let scale = f32::from(window.rem_size()) / 16.0;
        let (left, right) = self.workspace_widths(window);
        let available = match edge {
            Edge::Left => {
                view - center_width(view) - right - DIVIDER * if right > 0.0 { 2.0 } else { 1.0 }
            }
            Edge::Right => {
                view - center_width(view) - left - DIVIDER * if left > 0.0 { 2.0 } else { 1.0 }
            }
            Edge::Bottom => {
                f32::from(window.viewport_size().height)
                    - CENTER_HEIGHT
                    - (layout::HEADER + layout::TOOLBAR) * scale
                    - DIVIDER
            }
            Edge::Top => return,
        };
        let (min, max) = edge.limits();
        let value = (size / scale).round().clamp(min, max.min(available / scale).max(min));
        let rails = self.workspace.rails_mut(self.module);
        let stored = match edge {
            Edge::Left => &mut rails.left,
            Edge::Right => &mut rails.right,
            Edge::Bottom => &mut rails.bottom,
            Edge::Top => unreachable!(),
        };
        if *stored != value {
            *stored = value;
            cx.notify();
        }
    }

    pub(crate) fn toggle_solo(&mut self, cx: &mut Context<Self>) {
        self.workspace.solo = !self.workspace.solo;
        if self.workspace.solo {
            self.keep_one_adjustment();
        }
        cx.notify();
    }

    fn keep_one_adjustment(&mut self) {
        let keep = self
            .workspace
            .visible(Side::DevelopRight)
            .into_iter()
            .find(|&section| section.adjustment() && self.adjustment_open(section));
        for &section in Side::DevelopRight
            .sections()
            .iter()
            .filter(|s| s.adjustment())
        {
            if Some(section) != keep {
                self.set_adjustment_open(section, false);
            }
        }
    }

    fn adjustment_open(&self, section: Section) -> bool {
        match section {
            Section::Basic => self.basic_open,
            Section::Effects => self.effects_open,
            _ => self.open_panels.contains(&section.id()),
        }
    }

    fn set_adjustment_open(&mut self, section: Section, open: bool) {
        match section {
            Section::Basic => self.basic_open = open,
            Section::Effects => self.effects_open = open,
            _ if !open => self.open_panels.retain(|&id| id != section.id()),
            _ if !self.open_panels.contains(&section.id()) => self.open_panels.push(section.id()),
            _ => {}
        }
    }

    pub(crate) fn show_adjustment(&mut self, section: Section, cx: &mut Context<Self>) {
        let sidebar = &mut self.workspace.sections[Side::DevelopRight as usize];
        sidebar.hidden.retain(|&item| item != section);
        if self.workspace.solo {
            self.basic_open = false;
            self.effects_open = false;
            self.open_panels.clear();
        }
        self.set_adjustment_open(section, true);
        cx.notify();
    }

    pub(crate) fn toggle_adjustment(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.adjustment_open(section) {
            self.set_adjustment_open(section, false);
            cx.notify();
        } else {
            self.show_adjustment(section, cx);
        }
    }

    pub(crate) fn show_all_workspace_sections(&mut self, cx: &mut Context<Self>) {
        for side in Side::ALL
            .into_iter()
            .filter(|side| side.module() == self.module)
        {
            self.workspace.sections[side as usize].hidden.clear();
        }
        cx.notify();
    }

    pub(crate) fn workspace_section_items(
        &self,
        side: Side,
        section: Option<Section>,
    ) -> Vec<MenuItem> {
        let layout = &self.workspace.sections[side as usize];
        let mut menu = Vec::new();
        if let Some(section) = section {
            menu.extend([
                MenuItem::new("move-up", "Move Up")
                    .disabled(layout.neighbor(section, true).is_none()),
                MenuItem::new("move-down", "Move Down")
                    .disabled(layout.neighbor(section, false).is_none()),
                MenuItem::new("hide", format!("Hide {}", section.title())),
            ]);
        }
        if matches!(side, Side::DevelopRight | Side::AlbumRight) {
            let solo = if side == Side::AlbumRight { self.album_workspace.solo() } else { self.workspace.solo };
            menu.push(MenuItem::new("solo", "Solo Mode").checked(solo));
        }
        let sections: Vec<_> = layout
            .order
            .iter()
            .map(|&section| {
                MenuItem::new(section.id(), section.title())
                    .checked(!layout.hidden.contains(&section))
            })
            .collect();
        if section.is_some() {
            menu.push(MenuItem::new("sections", "Panel Sections").submenu(sections));
        } else {
            menu.extend(sections);
        }
        menu
    }

    pub(crate) fn workspace_section_chosen(
        &mut self,
        side: Side,
        section: Option<Section>,
        item: &str,
        cx: &mut Context<Self>,
    ) {
        if item == "solo" && side == Side::DevelopRight {
            self.toggle_solo(cx);
            return;
        }
        if item == "solo" && side == Side::AlbumRight {
            self.toggle_album_solo(cx);
            return;
        }
        let layout = &mut self.workspace.sections[side as usize];
        match (section, item) {
            (Some(section), "move-up" | "move-down") => {
                layout.move_section(section, item == "move-up")
            }
            (Some(section), "hide") => layout.toggle(section),
            _ => {
                let Some(section) = side
                    .sections()
                    .iter()
                    .copied()
                    .find(|section| section.id() == item)
                else {
                    return;
                };
                layout.toggle(section);
            }
        }
        if self.workspace.solo && side == Side::DevelopRight {
            self.keep_one_adjustment();
        }
        self.hover_reset();
        cx.notify();
    }

    pub(crate) fn workspace_sections_button(
        &self,
        side: Side,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        div()
            .px(px(t.spacing.medium))
            .py(px(t.spacing.small))
            .child(
                mkit::button::Button::new("Show panel sections…")
                    .id(crate::ui::id(side.id()))
                    .variant(mkit::button::Variant::Outline)
                    .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                        app.open_menu(
                            MenuTarget::WorkspaceSection(side, None),
                            event.position(),
                            window,
                            cx,
                        );
                    })),
            )
            .into_any_element()
    }

    pub(crate) fn workspace_ordered(
        &self,
        side: Side,
        sections: impl IntoIterator<Item = (Section, Option<AnyElement>)>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut sections: Vec<_> = sections.into_iter().collect();
        let mut ordered: Vec<_> = self
            .workspace
            .visible(side)
            .into_iter()
            .filter_map(|section| sections.iter_mut().find(|(id, _)| *id == section)?.1.take())
            .collect();
        if ordered.is_empty() && SUPPORTED {
            ordered.push(self.workspace_sections_button(side, cx));
        }
        ordered
    }
}

pub(crate) fn workspace_header(
    side: Side,
    section: Section,
    content: impl IntoElement,
    cx: &mut Context<Laika>,
) -> Stateful<Div> {
    let id = format!("workspace-{}-{}", side.id(), section.id());
    div()
        .id(id.clone())
        .debug_selector(move || id.clone())
        .flex_none()
        .when(crate::develop_help::SUPPORTED && matches!(side, Side::DevelopLeft | Side::DevelopRight),
            |header| header.flex().items_center())
        .child(div().flex_1().min_w(px(0.0)).child(content))
        .when(crate::develop_help::SUPPORTED && matches!(side, Side::DevelopLeft | Side::DevelopRight), |header| {
            header.child(crate::develop_help::panel_help(section.id(), section.title(), cx))
        })
        .when(SUPPORTED, |header| {
            header.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |app, event: &MouseDownEvent, window, cx| {
                    app.open_menu(
                        MenuTarget::WorkspaceSection(side, Some(section)),
                        event.position,
                        window,
                        cx,
                    );
                    cx.stop_propagation();
                }),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_shortcuts_restore_the_previous_individual_edges_after_relaunch() {
        let mut rails = Rails::new(Module::Develop);
        rails.toggle(Edge::Left);
        rails.toggle_sides();
        assert_eq!(rails.hidden, SIDES);
        rails.toggle_all();
        assert_eq!(rails.hidden, ALL_EDGES);

        let mut restored = Rails::new(Module::Develop);
        restored.restore(&rails.to_json());
        restored.toggle_all();
        assert_eq!(restored.hidden, SIDES);
        restored.toggle_sides();
        assert_eq!(restored.hidden, Edge::Left.bit());
        assert_eq!(Rails::new(Module::Library).hidden, Edge::Bottom.bit());
    }

    #[test]
    fn extreme_widths_preserve_the_center_at_the_minimum_window_size() {
        let rails = Rails {
            left: 440.0,
            right: 480.0,
            ..Rails::new(Module::Develop)
        };
        for scale in [0.9, 1.0, 1.5] {
            let (left, right) = rails.width(1100.0, scale, true, true);
            assert!(left >= Edge::Left.limits().0 * scale);
            assert!(right >= Edge::Right.limits().0 * scale);
            assert!((1100.0 - left - right - 2.0 * DIVIDER - CENTER_WIDTH).abs() < 0.1);
            assert_eq!(rails.width(1100.0, scale, false, false), (0.0, 0.0));
        }
        assert_eq!(rails.width(1600.0, 1.0, true, true), (440.0, 480.0));
    }

    #[test]
    fn section_order_migrates_and_hidden_sections_can_be_restored() {
        let side = Side::LibraryLeft;
        let mut layout = Sections::new(side);
        layout.restore(
            side,
            &json!({
                "order": ["collections", "missing", "collections", "catalog"],
                "hidden": ["catalog", "missing"],
            }),
        );
        assert_eq!(
            layout.visible().collect::<Vec<_>>(),
            [Section::Collections, Section::Folders, Section::Dates]
        );
        layout.move_section(Section::Folders, true);
        layout.toggle(Section::Catalog);
        assert_eq!(
            layout.visible().collect::<Vec<_>>(),
            [Section::Folders, Section::Catalog, Section::Collections, Section::Dates]
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn quick_starts_above_a_saved_develop_layout_and_can_be_reordered() {
        let side = Side::DevelopRight;
        let mut layout = Sections::new(side);
        layout.restore(side, &json!({"order": ["basic", "histogram"], "hidden": ["histogram"]}));
        assert_eq!(layout.order[..3], [Section::Quick, Section::Basic, Section::Histogram]);
        assert!(!layout.visible().any(|section| section == Section::Histogram));
        layout.restore(side, &json!({"order": ["histogram", "basic", "quick"]}));
        assert_eq!(layout.order[..3], [Section::Histogram, Section::Basic, Section::Quick]);
    }
}
