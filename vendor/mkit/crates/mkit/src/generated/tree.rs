//! Keyboard navigable tree with owner-driven lazy loading.
extern crate gpui_pre as gpui;
use gpui_pre::{
    Bounds, Context, EventEmitter, FocusHandle, IntoElement, KeyBinding, MouseButton, PathBuilder,
    Pixels, Point, Render, Rgba, SharedString, Window, actions, canvas, div, point, prelude::*, px,
};
use mkit_core::{
    contrast::{composite, relative_luminance},
    theme::Theme,
};
use std::{cell::Cell, collections::HashSet, rc::Rc};

/// Colours derived from theme tokens; see the spec's "Theme tokens used" table.
#[derive(Clone, Copy)]
struct Look {
    border: Rgba,
    active_bg: Rgba,
    active_text: Rgba,
    icon: Rgba,
    active_icon: Rgba,
    /// Trailing detail text on the tree surface.
    detail: Rgba,
    /// Trailing detail text on the active fill, and on the hover fill where there is one.
    detail_on_fill: Rgba,
    /// Pointer-hover fill for rows (shadcn); `None` outlines the row instead.
    hover_bg: Option<Rgba>,
    hover_border: Rgba,
    focus: Rgba,
}
/// Mix `foreground` into `base` by `weight`, like CSS `color-mix(in srgb, ...)`.
fn mix(foreground: Rgba, base: Rgba, weight: f32) -> Rgba {
    composite(Rgba { a: weight * foreground.a, ..foreground }, Rgba { a: 1.0, ..base })
}
fn look(t: &Theme) -> Look {
    let c = t.colors;
    if t.name == "high-contrast" {
        return Look {
            border: c.border,
            active_bg: c.accent,
            active_text: c.accent_text,
            icon: c.text,
            active_icon: c.accent_text,
            detail: c.text_muted,
            // `text_muted` is unreadable on the solid accent; this theme keeps full strength.
            detail_on_fill: c.accent_text,
            hover_bg: None,
            hover_border: c.border,
            focus: c.focus,
        };
    }
    let dark = relative_luminance(c.background) < 0.5;
    // shadcn "accent": text mixed 4% (light) or 12% (dark) into the background.
    let accent = mix(c.text, c.background, if dark { 0.12 } else { 0.04 });
    Look {
        border: if dark { c.text.opacity(0.1) } else { c.border },
        active_bg: accent,
        active_text: c.text,
        icon: c.text_muted,
        active_icon: c.text_muted,
        detail: c.text_muted,
        // `text_muted` drops below 4.5:1 on the shadcn-light accent fill, so the detail there is
        // the row's text colour at reduced emphasis.
        detail_on_fill: mix(c.text, accent, DETAIL_ON_FILL_EMPHASIS),
        hover_bg: Some(accent),
        hover_border: c.border,
        focus: c.focus,
    }
}
/// Share of the row's text colour in a detail drawn on the accent fill.
const DETAIL_ON_FILL_EMPHASIS: f32 = 0.65;
/// Decorative Lucide icon drawn as a vector stroke so it stays crisp at every scale. Each
/// polyline is a list of points on a 24-unit grid; the stroke is 2 units, Lucide's default.
fn icon(size: f32, lines: &'static [&'static [(f32, f32)]], color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let unit = bounds.size.width / 24.0;
            let origin = bounds.origin;
            let mut path = PathBuilder::stroke(unit * 2.0);
            for line in lines {
                for (i, (x, y)) in line.iter().enumerate() {
                    let at = origin + point(unit * *x, unit * *y);
                    if i == 0 { path.move_to(at) } else { path.line_to(at) }
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size(px(size))
    .flex_none()
}
/// Lucide `chevron-right`.
const CHEVRON_RIGHT: &[&[(f32, f32)]] = &[&[(9., 6.), (15., 12.), (9., 18.)]];
/// Lucide `chevron-down`.
const CHEVRON_DOWN: &[&[(f32, f32)]] = &[&[(6., 9.), (12., 15.), (18., 9.)]];
/// Lucide `loader`: eight rays around the centre.
const LOADER: &[&[(f32, f32)]] = &[
    &[(12., 2.), (12., 6.)],
    &[(16.2, 7.8), (19.1, 4.9)],
    &[(18., 12.), (22., 12.)],
    &[(16.2, 16.2), (19.1, 19.1)],
    &[(12., 18.), (12., 22.)],
    &[(4.9, 19.1), (7.8, 16.2)],
    &[(2., 12.), (6., 12.)],
    &[(4.9, 4.9), (7.8, 7.8)],
];

pub const KEY_CONTEXT: &str = "MkitTree";
actions!(tree, [Next, Previous, Expand, Collapse, First, Last, OpenContextMenu]);
pub fn default_key_bindings() -> [KeyBinding; 7] {
    [
        KeyBinding::new("down", Next, Some(KEY_CONTEXT)),
        KeyBinding::new("up", Previous, Some(KEY_CONTEXT)),
        KeyBinding::new("right", Expand, Some(KEY_CONTEXT)),
        KeyBinding::new("left", Collapse, Some(KEY_CONTEXT)),
        KeyBinding::new("home", First, Some(KEY_CONTEXT)),
        KeyBinding::new("end", Last, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-f10", OpenContextMenu, Some(KEY_CONTEXT)),
    ]
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeNode {
    pub id: String,
    pub label: String,
    pub children: Option<Vec<TreeNode>>,
    /// Text shown at the row's trailing edge, muted: a count, a size, a state.
    pub detail: Option<String>,
}
impl TreeNode {
    pub fn leaf(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self { id: id.into(), label: label.into(), children: Some(Vec::new()), detail: None }
    }
    pub fn branch(
        id: impl Into<String>,
        label: impl Into<String>,
        children: Vec<TreeNode>,
    ) -> Self {
        Self { id: id.into(), label: label.into(), children: Some(children), detail: None }
    }
    pub fn lazy(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self { id: id.into(), label: label.into(), children: None, detail: None }
    }
    /// Text shown at the row's trailing edge, muted: a count, a size, a state.
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveChanged(pub Option<String>);
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpansionChanged {
    pub id: String,
    pub expanded: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadChildrenRequested(pub String);
/// Asks the owner to open a context menu for a row. The tree shows no menu itself.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextRequested {
    pub id: String,
    /// Where to anchor a menu, in window coordinates: the pointer for a right-click, the
    /// row's leading-bottom corner for the keyboard.
    pub position: Point<Pixels>,
}
impl EventEmitter<ActiveChanged> for Tree {}
impl EventEmitter<ExpansionChanged> for Tree {}
impl EventEmitter<LoadChildrenRequested> for Tree {}
impl EventEmitter<ContextRequested> for Tree {}

/// One visible row: a node, or the placeholder under a branch whose children are loading.
struct Row {
    id: String,
    label: String,
    detail: Option<String>,
    level: usize,
    expandable: bool,
    open: bool,
}
impl Row {
    /// The treeitem's accessible name: the label, followed by the detail when there is one.
    fn accessible_name(&self) -> String {
        match &self.detail {
            Some(detail) => format!("{}, {detail}", self.label),
            None => self.label.clone(),
        }
    }
}

pub struct Tree {
    label: String,
    roots: Vec<TreeNode>,
    expanded: HashSet<String>,
    active: Option<String>,
    controlled: bool,
    loading: HashSet<String>,
    focus: Option<FocusHandle>,
    /// Window bounds of the active row at the last paint; `None` while it is not visible.
    active_row_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}
impl Tree {
    pub fn new(label: impl Into<String>, roots: Vec<TreeNode>) -> Self {
        let active = roots.first().map(|node| node.id.clone());
        Self {
            label: label.into(),
            roots,
            expanded: HashSet::new(),
            active,
            controlled: false,
            loading: HashSet::new(),
            focus: None,
            active_row_bounds: Rc::new(Cell::new(None)),
        }
    }
    pub fn controlled(
        label: impl Into<String>,
        roots: Vec<TreeNode>,
        expanded: HashSet<String>,
    ) -> Self {
        let mut t = Self::new(label, roots);
        t.expanded = expanded;
        t.controlled = true;
        t
    }
    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }
    pub fn is_expanded(&self, id: &str) -> bool {
        self.expanded.contains(id)
    }
    /// The ids currently expanded, so an owner can persist them. In controlled mode this is the
    /// set last applied with [`Tree::set_expanded`].
    pub fn expanded(&self) -> &HashSet<String> {
        &self.expanded
    }
    /// Replace every node. Expansion and the active row are kept for ids that still exist; an
    /// active row that is gone becomes `None`, and `ActiveChanged` is not emitted: the owner did
    /// this. Loading state is dropped for ids that are gone or that now arrive with children.
    ///
    /// In uncontrolled mode expanded ids that are gone are dropped; in controlled mode the
    /// expanded set stays as the owner last applied it. Nothing is requested: a node that
    /// arrives lazy and already expanded should be given its children by the owner.
    ///
    /// Ids should be unique. If one appears twice, lookups resolve to the first in depth-first
    /// order.
    pub fn set_roots(&mut self, roots: Vec<TreeNode>, cx: &mut Context<Self>) {
        self.roots = roots;
        let (mut present, mut lazy) = (HashSet::new(), HashSet::new());
        collect_ids(&self.roots, &mut present, &mut lazy);
        if !self.controlled {
            self.expanded.retain(|id| present.contains(id.as_str()));
        }
        self.loading.retain(|id| lazy.contains(id.as_str()));
        if self.active.as_deref().is_some_and(|id| !present.contains(id)) {
            self.active = None;
        }
        cx.notify();
    }
    /// Make `id` the active row, or none, without emitting `ActiveChanged`: for owners whose
    /// selection also changes elsewhere. An id that isn't in the tree is ignored and the active
    /// row is unchanged.
    ///
    /// Ancestors are not expanded automatically: a node inside a collapsed branch becomes
    /// active but stays hidden until its ancestors are expanded.
    pub fn set_active(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        if id.is_some_and(|id| find(&self.roots, id).is_none()) {
            return;
        }
        if self.active.as_deref() != id {
            self.active = id.map(str::to_owned);
            cx.notify();
        }
    }
    pub fn set_expanded(&mut self, ids: HashSet<String>, cx: &mut Context<Self>) {
        self.expanded = ids;
        cx.notify();
    }
    pub fn set_children(
        &mut self,
        id: &str,
        children: Vec<TreeNode>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(node) = find_mut(&mut self.roots, id) else {
            return false;
        };
        node.children = Some(children);
        self.loading.remove(id);
        cx.notify();
        true
    }
    fn visible(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        flatten(&self.roots, 1, &self.expanded, &self.loading, &mut rows);
        rows
    }
    fn set_active_index(&mut self, index: usize, cx: &mut Context<Self>) {
        let rows = self.visible();
        if let Some(id) = rows.get(index).map(|r| r.id.clone()) {
            self.set_active_id(id, cx);
        }
    }
    fn set_active_id(&mut self, id: String, cx: &mut Context<Self>) {
        if self.active.as_deref() != Some(id.as_str()) {
            self.active = Some(id);
            cx.emit(ActiveChanged(self.active.clone()));
            cx.notify();
        }
    }
    fn move_active(&mut self, step: isize, cx: &mut Context<Self>) {
        let rows = self.visible();
        if rows.is_empty() {
            return;
        }
        let Some(i) = self.active.as_ref().and_then(|id| rows.iter().position(|r| &r.id == id))
        else {
            self.set_active_index(if step >= 0 { 0 } else { rows.len() - 1 }, cx);
            return;
        };
        self.set_active_index((i as isize + step).clamp(0, rows.len() as isize - 1) as usize, cx);
    }
    fn expand_active(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.active.clone() else { return };
        let Some(node) = find(&self.roots, &id) else { return };
        if self.expanded.contains(&id) {
            if let Some(child) = node.children.as_ref().and_then(|children| children.first()) {
                self.set_active_id(child.id.clone(), cx);
            }
            return;
        }
        self.request_expand(&id, cx);
    }
    fn request_expand(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(node) = find(&self.roots, id) else { return };
        match &node.children {
            Some(children) if !children.is_empty() => {
                if !self.controlled {
                    self.expanded.insert(id.to_owned());
                }
                cx.emit(ExpansionChanged { id: id.to_owned(), expanded: true });
                cx.notify();
            }
            None => {
                if !self.controlled {
                    self.expanded.insert(id.to_owned());
                }
                cx.emit(ExpansionChanged { id: id.to_owned(), expanded: true });
                if self.loading.insert(id.to_owned()) {
                    cx.emit(LoadChildrenRequested(id.to_owned()));
                }
                cx.notify();
            }
            _ => {}
        }
    }
    fn toggle_disclosure(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.expanded.contains(id) {
            if !self.controlled {
                self.expanded.remove(id);
            }
            cx.emit(ExpansionChanged { id: id.to_owned(), expanded: false });
            cx.notify();
        } else {
            self.request_expand(id, cx);
        }
    }
    fn collapse_active(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.active.clone() else { return };
        if self.expanded.contains(&id) {
            if !self.controlled {
                self.expanded.remove(&id);
            }
            cx.emit(ExpansionChanged { id, expanded: false });
            cx.notify();
            return;
        }
        let rows = self.visible();
        if let Some((parent, _)) = parent_id(&self.roots, &id).zip(rows.iter().find(|r| r.id == id))
        {
            self.set_active_id(parent, cx);
        }
    }
    fn click_row(&mut self, id: &str, cx: &mut Context<Self>) {
        if find(&self.roots, id).is_some() {
            self.set_active_id(id.to_owned(), cx);
        }
    }
    /// Secondary press on a row: ask the owner for a menu at the pointer. The loading
    /// placeholder is not a node and requests nothing.
    fn request_context(&mut self, id: &str, position: Point<Pixels>, cx: &mut Context<Self>) {
        if find(&self.roots, id).is_some() {
            cx.emit(ContextRequested { id: id.to_owned(), position });
        }
    }
    /// Keyboard: ask the owner for a menu beneath the active row. Without a visible active row
    /// there is nothing to anchor on, so the action is left to ancestor handlers.
    fn open_context_menu(&mut self, cx: &mut Context<Self>) {
        let anchor = self
            .active
            .clone()
            .filter(|id| self.visible().iter().any(|row| &row.id == id))
            .zip(self.active_row_bounds.get());
        match anchor {
            Some((id, bounds)) => cx.emit(ContextRequested { id, position: bounds.bottom_left() }),
            None => cx.propagate(),
        }
    }
}
/// Every id under `nodes`, and separately the ids of nodes whose children are still absent.
fn collect_ids<'a>(
    nodes: &'a [TreeNode],
    present: &mut HashSet<&'a str>,
    lazy: &mut HashSet<&'a str>,
) {
    for n in nodes {
        // The first node with an id wins, as in `find`.
        if present.insert(&n.id) && n.children.is_none() {
            lazy.insert(&n.id);
        }
        if let Some(children) = &n.children {
            collect_ids(children, present, lazy);
        }
    }
}
fn find<'a>(nodes: &'a [TreeNode], id: &str) -> Option<&'a TreeNode> {
    for n in nodes {
        if n.id == id {
            return Some(n);
        }
        if let Some(v) = &n.children
            && let Some(found) = find(v, id)
        {
            return Some(found);
        }
    }
    None
}
fn find_mut<'a>(nodes: &'a mut [TreeNode], id: &str) -> Option<&'a mut TreeNode> {
    for n in nodes {
        if n.id == id {
            return Some(n);
        }
        if let Some(v) = &mut n.children
            && let Some(found) = find_mut(v, id)
        {
            return Some(found);
        }
    }
    None
}
fn flatten(
    nodes: &[TreeNode],
    level: usize,
    expanded: &HashSet<String>,
    loading: &HashSet<String>,
    out: &mut Vec<Row>,
) {
    for n in nodes {
        let expandable = n.children.as_ref().is_none_or(|c| !c.is_empty());
        let open = expanded.contains(&n.id);
        out.push(Row {
            id: n.id.clone(),
            label: n.label.clone(),
            detail: n.detail.clone(),
            level,
            expandable,
            open,
        });
        if open && loading.contains(&n.id) {
            out.push(Row {
                id: format!("{}:loading", n.id),
                label: "Loading…".into(),
                detail: None,
                level: level + 1,
                expandable: false,
                open: false,
            });
        } else if open && let Some(c) = &n.children {
            flatten(c, level + 1, expanded, loading, out)
        }
    }
}
fn parent_id(nodes: &[TreeNode], id: &str) -> Option<String> {
    for n in nodes {
        if n.children.as_ref().is_some_and(|c| c.iter().any(|x| x.id == id)) {
            return Some(n.id.clone());
        }
        if let Some(c) = &n.children
            && let Some(p) = parent_id(c, id)
        {
            return Some(p);
        }
    }
    None
}
impl Render for Tree {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let look = look(&theme);
        // The tree is one tab stop. Tracking the handle here (rather than letting `tab_index`
        // create one in element state) lets render show the active row's focus outline.
        let focus =
            self.focus.get_or_insert_with(|| cx.focus_handle().tab_stop(true).tab_index(0)).clone();
        // `:focus-visible`: the active row outline shows for keyboard focus only.
        let focused = focus.is_focused(window) && window.last_input_was_keyboard();
        let entity = cx.entity();
        let tree_id = entity.entity_id();
        let rows = self.visible();
        // Remember where the active row was painted, to anchor a keyboard context request.
        let active_index =
            self.active.as_deref().and_then(|id| rows.iter().position(|row| row.id == id));
        let active_row_bounds = self.active_row_bounds.clone();
        let hairline = px(theme.borders.hairline);
        let transparent = theme.colors.background.opacity(0.);
        let mut root = div()
            .on_children_prepainted(move |rows, _, _| {
                active_row_bounds.set(active_index.and_then(|index| rows.get(index).copied()));
            })
            .id(self.label.clone())
            .key_context(KEY_CONTEXT)
            .track_focus(&focus)
            .tab_index(0)
            .role(gpui_pre::accesskit::Role::Tree)
            .aria_label(self.label.clone())
            .flex()
            .flex_col()
            .p(px(theme.spacing.xsmall))
            .bg(theme.colors.surface)
            .border(hairline)
            .border_color(look.border)
            .rounded(px(theme.radii.large))
            .on_action(cx.listener(|s, _: &Next, _, cx| s.move_active(1, cx)))
            .on_action(cx.listener(|s, _: &Previous, _, cx| s.move_active(-1, cx)))
            .on_action(cx.listener(|s, _: &Expand, _, cx| s.expand_active(cx)))
            .on_action(cx.listener(|s, _: &Collapse, _, cx| s.collapse_active(cx)))
            .on_action(cx.listener(|s, _: &OpenContextMenu, _, cx| s.open_context_menu(cx)))
            .on_action(cx.listener(|s, _: &First, _, cx| s.set_active_index(0, cx)))
            .on_action(cx.listener(|s, _: &Last, _, cx| {
                let n = s.visible().len();
                if n > 0 {
                    s.set_active_index(n - 1, cx)
                }
            }));
        let icon_size = theme.spacing.large;
        for row in rows {
            let name = row.accessible_name();
            let Row { id, label, detail, level, expandable, open } = row;
            let active = self.active.as_deref() == Some(id.as_str());
            let loading = id.ends_with(":loading");
            let row_id = id.clone();
            let row_entity = entity.clone();
            let context_id = id.clone();
            let context_entity = entity.clone();
            let fills_on_hover = !active && !loading;
            // The detail follows the hover fill of its own row only.
            let hover_group = (detail.is_some() && fills_on_hover && look.hover_bg.is_some())
                .then(|| SharedString::from(format!("{tree_id}-{id}")));
            let icon_color = if active { look.active_icon } else { look.icon };
            let glyph = if loading {
                Some(LOADER)
            } else if expandable && open {
                Some(CHEVRON_DOWN)
            } else if expandable {
                Some(CHEVRON_RIGHT)
            } else {
                None
            };
            root = root.child(
                div()
                    .id(id.clone())
                    .debug_selector(|| format!("tree-row-{id}"))
                    .role(gpui_pre::accesskit::Role::TreeItem)
                    .aria_label(name)
                    .aria_level(level)
                    .when(active, |e| e.aria_active_descendant())
                    .when(expandable, |e| e.aria_expanded(open))
                    .on_click(move |_, _, cx| {
                        row_entity.update(cx, |tree, cx| tree.click_row(&row_id, cx));
                    })
                    .on_mouse_down(MouseButton::Right, move |event, _, cx| {
                        context_entity.update(cx, |tree, cx| {
                            tree.request_context(&context_id, event.position, cx)
                        });
                    })
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_none()
                    .h(px(theme.controls.small))
                    // Each level indents by one icon width, as the web preview's 16px step.
                    .pl(px(theme.spacing.large * (level as f32 - 1.0)))
                    .pr(px(theme.spacing.small))
                    .gap(px(theme.spacing.small))
                    .rounded(px(theme.radii.small))
                    .border(hairline)
                    .border_color(if focused && active { look.focus } else { transparent })
                    .text_size(px(theme.typography.body))
                    .when(active, |e| e.bg(look.active_bg).text_color(look.active_text))
                    .when(!active, |e| {
                        e.text_color(if loading {
                            theme.colors.text_muted
                        } else {
                            theme.colors.text
                        })
                    })
                    .when(fills_on_hover, |e| {
                        e.hover(move |style| match look.hover_bg {
                            Some(fill) => style.bg(fill),
                            None => style.border_color(look.hover_border),
                        })
                    })
                    .when_some(hover_group.clone(), |e, group| e.group(group))
                    .child(
                        // The disclosure target spans the row's leading padding and the chevron,
                        // so the target is `spacing.small` plus the icon (24px) wide.
                        div()
                            .id(format!("{id}:disclosure"))
                            .flex_none()
                            .h_full()
                            .pl(px(theme.spacing.small))
                            .flex()
                            .items_center()
                            .w(px(theme.spacing.small + icon_size))
                            .when(expandable && !loading, |disclosure| {
                                let node_id = id.clone();
                                let entity = entity.clone();
                                disclosure.on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    entity.update(cx, |tree, cx| {
                                        tree.toggle_disclosure(&node_id, cx)
                                    });
                                })
                            })
                            .when_some(glyph, |disclosure, glyph| {
                                disclosure.child(icon(icon_size, glyph, icon_color))
                            }),
                    )
                    .map(|e| match detail {
                        None => e.child(div().flex_1().truncate().child(label)),
                        Some(detail) => e
                            .child(
                                div()
                                    .debug_selector(|| format!("tree-label-{id}"))
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(label),
                            )
                            .child(
                                div()
                                    .debug_selector(|| format!("tree-detail-{id}"))
                                    .flex_none()
                                    .text_color(if active {
                                        look.detail_on_fill
                                    } else {
                                        look.detail
                                    })
                                    .when_some(hover_group, |e, group| {
                                        e.group_hover(group, move |style| {
                                            style.text_color(look.detail_on_fill)
                                        })
                                    })
                                    .child(detail),
                            ),
                    }),
            );
        }
        root
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use gpui_pre::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, point};
    use std::{cell::RefCell, rc::Rc};
    #[test]
    fn flatten_hides_collapsed_descendants_and_shows_expanded() {
        let roots = vec![TreeNode::branch("a", "A", vec![TreeNode::leaf("b", "B")])];
        let mut tree = Tree::new("files", roots);
        assert_eq!(tree.visible().len(), 1);
        tree.expanded.insert("a".into());
        assert_eq!(tree.visible().len(), 2);
    }
    #[test]
    fn lazy_nodes_are_expandable() {
        assert!(TreeNode::lazy("x", "X").children.is_none());
    }

    #[gpui_pre::test]
    fn pointer_and_arrows_navigate_and_expand_tree(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let (tree, visual) = cx.add_window_view(|_, _| {
            Tree::new(
                "Files",
                vec![
                    TreeNode::branch("a", "Alpha", vec![TreeNode::leaf("child", "Child")]),
                    TreeNode::leaf("b", "Beta"),
                ],
            )
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let second = point(px(15.0), px(48.0));
        visual.simulate_click(second, Modifiers::default());
        assert_eq!(
            tree.read_with(visual, |tree, _| tree.active().map(str::to_owned)),
            Some("b".into())
        );

        visual.simulate_keystrokes("home right");
        tree.read_with(visual, |tree, _| {
            assert_eq!(tree.active(), Some("a"));
            assert!(tree.is_expanded("a"));
        });
        visual.simulate_keystrokes("right");
        assert_eq!(
            tree.read_with(visual, |tree, _| tree.active().map(str::to_owned)),
            Some("child".into())
        );
        visual.simulate_keystrokes("left left");
        tree.read_with(visual, |tree, _| {
            assert_eq!(tree.active(), Some("a"));
            assert!(!tree.is_expanded("a"));
        });
    }

    #[gpui_pre::test]
    fn disclosure_click_expands_without_activating_row(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_light_theme);
        let (tree, visual) = cx.add_window_view(|_, _| {
            Tree::new(
                "Files",
                vec![
                    TreeNode::leaf("active", "Active"),
                    TreeNode::branch("branch", "Branch", vec![TreeNode::leaf("child", "Child")]),
                ],
            )
        });
        let events = Rc::new(RefCell::new(Vec::new()));
        let log = events.clone();
        let _subscription = visual.update(|_, app| {
            app.subscribe(&tree, move |_, event: &ActiveChanged, _| {
                log.borrow_mut().push(format!("active:{:?}", event.0));
            })
        });
        let log = events.clone();
        let _expansion_subscription = visual.update(|_, app| {
            app.subscribe(&tree, move |_, event: &ExpansionChanged, _| {
                log.borrow_mut().push(format!("expand:{}:{}", event.id, event.expanded));
            })
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));

        // The second row starts 37 px down; its disclosure spans the leading 24 px of the row.
        visual.simulate_click(point(px(12.0), px(48.0)), Modifiers::default());
        tree.read_with(visual, |tree, _| {
            assert_eq!(tree.active(), Some("active"));
            assert!(tree.is_expanded("branch"));
        });
        assert_eq!(*events.borrow(), vec!["expand:branch:true"]);

        // The label area activates the row independently of its disclosure target.
        visual.simulate_click(point(px(48.0), px(48.0)), Modifiers::default());
        tree.read_with(visual, |tree, _| assert_eq!(tree.active(), Some("branch")));
        visual.simulate_click(point(px(12.0), px(48.0)), Modifiers::default());
        tree.read_with(visual, |tree, _| {
            assert_eq!(tree.active(), Some("branch"));
            assert!(!tree.is_expanded("branch"));
        });
        assert_eq!(
            *events.borrow(),
            vec!["expand:branch:true", "active:Some(\"branch\")", "expand:branch:false"]
        );
    }

    #[gpui_pre::test]
    fn controlled_lazy_disclosure_waits_for_owner_without_row_activation(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_light_theme);
        let (tree, visual) = cx.add_window_view(|_, _| {
            Tree::controlled(
                "Files",
                vec![TreeNode::leaf("active", "Active"), TreeNode::lazy("lazy", "Lazy")],
                HashSet::new(),
            )
        });
        let events = Rc::new(RefCell::new(Vec::new()));
        let load_events = events.clone();
        let _load_subscription = visual.update(|_, app| {
            app.subscribe(&tree, move |_, event: &LoadChildrenRequested, _| {
                load_events.borrow_mut().push(format!("load:{}", event.0));
            })
        });
        let expansion_events = events.clone();
        let _expansion_subscription = visual.update(|_, app| {
            app.subscribe(&tree, move |_, event: &ExpansionChanged, _| {
                expansion_events
                    .borrow_mut()
                    .push(format!("expand:{}:{}", event.id, event.expanded));
            })
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));

        visual.simulate_click(point(px(12.0), px(48.0)), Modifiers::default());
        visual.simulate_click(point(px(12.0), px(48.0)), Modifiers::default());
        tree.read_with(visual, |tree, _| {
            assert_eq!(tree.active(), Some("active"));
            assert!(!tree.is_expanded("lazy"));
            assert_eq!(tree.visible().len(), 2, "controlled mode waits for owner apply");
        });
        assert_eq!(*events.borrow(), vec!["expand:lazy:true", "load:lazy", "expand:lazy:true"]);

        tree.update(visual, |tree, cx| tree.set_expanded(HashSet::from(["lazy".into()]), cx));
        assert_eq!(tree.read_with(visual, |tree, _| tree.visible().len()), 3);
        tree.update(visual, |tree, cx| {
            assert!(tree.set_children("lazy", vec![TreeNode::leaf("child", "Child")], cx));
        });
        tree.read_with(visual, |tree, _| {
            assert_eq!(tree.active(), Some("active"));
            assert!(tree.loading.is_empty());
            assert_eq!(tree.visible().len(), 3);
        });
        assert_eq!(events.borrow().iter().filter(|event| event.as_str() == "load:lazy").count(), 1);
    }

    #[gpui_pre::test]
    fn controlled_lazy_branch_requests_children_once_and_waits_for_owner(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let (tree, visual) = cx.add_window_view(|_, _| {
            Tree::controlled("Files", vec![TreeNode::lazy("lazy", "Lazy")], HashSet::new())
        });
        let loads = Rc::new(RefCell::new(Vec::new()));
        let log = loads.clone();
        let _subscription = visual.update(|_, app| {
            app.subscribe(&tree, move |_, event: &LoadChildrenRequested, _| {
                log.borrow_mut().push(event.0.clone());
            })
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.simulate_click(point(px(40.0), px(10.0)), Modifiers::default());
        visual.simulate_keystrokes("right right");
        tree.read_with(visual, |tree, _| {
            assert!(!tree.is_expanded("lazy"));
            assert_eq!(tree.visible().len(), 1, "controlled loading waits for expansion");
        });
        assert_eq!(*loads.borrow(), vec!["lazy".to_owned()]);

        tree.update(visual, |tree, cx| tree.set_expanded(HashSet::from(["lazy".into()]), cx));
        assert_eq!(tree.read_with(visual, |tree, _| tree.visible().len()), 2);
        tree.update(visual, |tree, cx| {
            assert!(tree.set_children("lazy", vec![TreeNode::leaf("child", "Child")], cx));
        });
        tree.read_with(visual, |tree, _| {
            assert!(tree.loading.is_empty());
            assert_eq!(tree.visible().len(), 2);
        });
    }

    #[test]
    fn detail_is_optional_and_joins_the_accessible_name() {
        for plain in [
            TreeNode::leaf("2024", "2024"),
            TreeNode::branch("2024", "2024", vec![TreeNode::leaf("06", "June")]),
            TreeNode::lazy("2024", "2024"),
        ] {
            assert_eq!(plain.detail, None);
            let counted = plain.clone().detail("1,204");
            assert_eq!(counted.detail.as_deref(), Some("1,204"));
            assert_eq!((&counted.id, &counted.label), (&plain.id, &plain.label));
            assert_eq!(counted.children, plain.children);
            assert_ne!(plain, counted);
        }
        let tree = Tree::new(
            "Folders",
            vec![TreeNode::leaf("a", "Archive").detail("missing"), TreeNode::leaf("b", "Scans")],
        );
        let names: Vec<_> = tree.visible().iter().map(Row::accessible_name).collect();
        assert_eq!(names, ["Archive, missing", "Scans"]);
    }

    #[test]
    fn detail_colours_meet_text_contrast_in_every_theme() {
        use mkit_core::{
            contrast::contrast_ratio,
            theme::{DARK, HIGH_CONTRAST, LIGHT, SHADCN_DARK, SHADCN_LIGHT},
        };
        for theme in [LIGHT, DARK, HIGH_CONTRAST, SHADCN_LIGHT, SHADCN_DARK] {
            let look = look(&theme);
            let target = if theme.name == "high-contrast" { 7.0 } else { 4.5 };
            let rest = contrast_ratio(look.detail, theme.colors.surface);
            assert!(rest >= target, "{}: detail on the tree surface is {rest:.2}:1", theme.name);
            let active = contrast_ratio(look.detail_on_fill, look.active_bg);
            assert!(active >= target, "{}: detail on the active fill is {active:.2}:1", theme.name);
            // Where hover fills the row the detail switches colour with it; where hover only
            // outlines the row the detail stays on the tree surface.
            if let Some(fill) = look.hover_bg {
                let hovered = contrast_ratio(look.detail_on_fill, fill);
                assert!(
                    hovered >= target,
                    "{}: detail on the hover fill is {hovered:.2}:1",
                    theme.name
                );
            }
        }
    }

    type Log<T> = Rc<RefCell<Vec<T>>>;
    /// The tree, its window, the `ActiveChanged`, `ExpansionChanged`, and
    /// `LoadChildrenRequested` events it emits in order, and its `ContextRequested` events.
    type Opened<'a> = (Entity<Tree>, &'a mut VisualTestContext, Log<String>, Log<ContextRequested>);

    /// Records every event `tree` emits.
    fn record(
        tree: &Entity<Tree>,
        visual: &mut VisualTestContext,
    ) -> (Log<String>, Log<ContextRequested>) {
        let events: Log<String> = Rc::default();
        let contexts: Log<ContextRequested> = Rc::default();
        let (active_log, expansion_log, load_log, context_log) =
            (events.clone(), events.clone(), events.clone(), contexts.clone());
        visual.update(|_, app| {
            app.subscribe(tree, move |_, event: &ActiveChanged, _| {
                active_log.borrow_mut().push(format!("active:{:?}", event.0));
            })
            .detach();
            app.subscribe(tree, move |_, event: &ExpansionChanged, _| {
                expansion_log.borrow_mut().push(format!("expand:{}:{}", event.id, event.expanded));
            })
            .detach();
            app.subscribe(tree, move |_, event: &LoadChildrenRequested, _| {
                load_log.borrow_mut().push(format!("load:{}", event.0));
            })
            .detach();
            app.subscribe(tree, move |_, event: &ContextRequested, _| {
                context_log.borrow_mut().push(event.clone());
            })
            .detach();
        });
        (events, contexts)
    }

    /// Opens `tree` as a window's root view and records every event it emits.
    fn open(cx: &mut TestAppContext, tree: Tree) -> Opened<'_> {
        cx.update(mkit_core::theme::set_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let (tree, visual) = cx.add_window_view(move |_, _| tree);
        let (events, contexts) = record(&tree, visual);
        visual.update(|window, cx| window.draw(cx).clear(cx));
        (tree, visual, events, contexts)
    }

    /// Redraws, then returns the bounds of the element with this debug selector.
    fn bounds(visual: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.debug_bounds(selector).unwrap_or_else(|| panic!("no {selector}"))
    }

    /// Whether an element with this debug selector was drawn.
    fn shown(visual: &mut VisualTestContext, selector: &'static str) -> bool {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.debug_bounds(selector).is_some()
    }

    /// Clicks the label area of the row with this debug selector.
    fn click(visual: &mut VisualTestContext, selector: &'static str) {
        let row = bounds(visual, selector);
        visual.simulate_click(row.center(), Modifiers::default());
    }

    /// A point inside the disclosure target of the row with this debug selector.
    fn disclosure(visual: &mut VisualTestContext, selector: &'static str) -> Point<Pixels> {
        let row = bounds(visual, selector);
        point(row.left() + px(12.), row.center().y)
    }

    fn active(tree: &Entity<Tree>, visual: &mut VisualTestContext) -> Option<String> {
        tree.read_with(visual, |tree, _| tree.active().map(str::to_owned))
    }

    fn expanded(tree: &Entity<Tree>, visual: &mut VisualTestContext) -> Vec<String> {
        let mut ids: Vec<_> =
            tree.read_with(visual, |tree, _| tree.expanded().iter().cloned().collect());
        ids.sort();
        ids
    }

    /// `a` (holding `child`), a lazy branch, and `b`.
    fn folders() -> Vec<TreeNode> {
        vec![
            TreeNode::branch("a", "Alpha", vec![TreeNode::leaf("child", "Child")]),
            TreeNode::lazy("lazy", "Lazy"),
            TreeNode::leaf("b", "Beta"),
        ]
    }

    /// Holds a tree in a narrow column, and counts `OpenContextMenu` actions the tree passes on.
    struct Column {
        tree: Entity<Tree>,
        passed_on: Rc<Cell<usize>>,
    }

    impl Render for Column {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let passed_on = self.passed_on.clone();
            div()
                .w(px(220.))
                .on_action(move |_: &OpenContextMenu, _, _| passed_on.set(passed_on.get() + 1))
                .child(self.tree.clone())
        }
    }

    #[gpui_pre::test]
    fn detail_sits_at_the_trailing_edge_and_the_label_gives_way(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_light_theme);
        let (_, visual) = cx.add_window_view(|_, cx| Column {
            tree: cx.new(|_| {
                let mut tree = Tree::new(
                    "Folders",
                    vec![
                        TreeNode::branch(
                            "short",
                            "2024",
                            vec![
                                TreeNode::leaf(
                                    "long",
                                    "A folder name far too long to fit beside its count here",
                                )
                                .detail("1,204"),
                            ],
                        )
                        .detail("1,204"),
                        TreeNode::leaf("plain", "No detail"),
                    ],
                );
                tree.expanded.insert("short".into());
                tree
            }),
            passed_on: Rc::default(),
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let theme = mkit_core::theme::LIGHT;
        let hairline = px(theme.borders.hairline);
        let gap = px(theme.spacing.small);
        let slot = px(theme.spacing.small + theme.spacing.large);

        let mut widths = Vec::new();
        for (row, label, detail, level) in [
            ("tree-row-short", "tree-label-short", "tree-detail-short", 1.),
            ("tree-row-long", "tree-label-long", "tree-detail-long", 2.),
        ] {
            let row = visual.debug_bounds(row).unwrap();
            let label = visual.debug_bounds(label).unwrap();
            let detail = visual.debug_bounds(detail).unwrap();
            assert_eq!(row.size.height, px(theme.controls.small), "one line");
            assert!(row.size.width < px(220.));
            // Label after the indent and the disclosure slot; detail flush with the trailing
            // padding.
            let indent = px(theme.spacing.large * (level - 1.));
            assert_eq!(label.left(), row.left() + hairline + indent + slot + gap);
            assert_eq!(detail.right(), row.right() - gap - hairline);
            assert!(detail.size.width > px(0.) && detail.size.height > px(0.));
            assert_eq!(label.right() + gap, detail.left());
            assert!(detail.top() >= row.top() && detail.bottom() <= row.bottom());
            widths.push(detail.size.width);
        }
        // The long label truncated; it did not squeeze or push out the detail.
        assert_eq!(widths[0], widths[1]);

        // A row without a detail has neither selector: it renders as it always has.
        assert!(visual.debug_bounds("tree-row-plain").is_some());
        assert!(visual.debug_bounds("tree-label-plain").is_none());
        assert!(visual.debug_bounds("tree-detail-plain").is_none());
    }

    #[gpui_pre::test]
    fn set_roots_keeps_expansion_and_the_active_row_for_ids_that_remain(cx: &mut TestAppContext) {
        let (tree, visual, events, _) = open(cx, Tree::new("Folders", folders()));
        // Expand `a` and the lazy branch, which starts loading, and make `child` active.
        click(visual, "tree-row-lazy");
        visual.simulate_keystrokes("right home right down");
        assert_eq!(active(&tree, visual).as_deref(), Some("child"));
        assert_eq!(expanded(&tree, visual), ["a", "lazy"]);
        assert!(shown(visual, "tree-row-lazy:loading"));
        let before = events.borrow().clone();

        // `b` goes, `new` and `z` arrive; everything that had state is still there.
        tree.update(visual, |tree, cx| {
            tree.set_roots(
                vec![
                    TreeNode::branch(
                        "a",
                        "Alpha",
                        vec![TreeNode::leaf("child", "Child"), TreeNode::leaf("new", "New")],
                    ),
                    TreeNode::lazy("lazy", "Lazy"),
                    TreeNode::leaf("z", "Zeta").detail("12"),
                ],
                cx,
            )
        });
        assert!(shown(visual, "tree-row-new") && shown(visual, "tree-detail-z"));
        assert!(!shown(visual, "tree-row-b"));
        assert_eq!(active(&tree, visual).as_deref(), Some("child"));
        assert_eq!(expanded(&tree, visual), ["a", "lazy"]);
        assert!(shown(visual, "tree-row-lazy:loading"), "the load is still pending");

        // The lazy branch arrives with its children: nothing is left to load.
        tree.update(visual, |tree, cx| {
            tree.set_roots(
                vec![
                    TreeNode::branch("a", "Alpha", vec![TreeNode::leaf("child", "Child")]),
                    TreeNode::branch("lazy", "Lazy", vec![TreeNode::leaf("kid", "Kid")]),
                ],
                cx,
            )
        });
        tree.read_with(visual, |tree, _| assert!(tree.loading.is_empty()));
        assert!(shown(visual, "tree-row-kid") && !shown(visual, "tree-row-lazy:loading"));
        assert_eq!(active(&tree, visual).as_deref(), Some("child"));

        // A pending load is dropped with its node, and so is the active row; `a` stays open.
        tree.update(visual, |tree, cx| tree.set_roots(folders(), cx));
        tree.read_with(visual, |tree, _| assert!(tree.loading.is_empty(), "nothing is requested"));
        click(visual, "tree-row-b");
        visual.simulate_keystrokes("up left right");
        tree.read_with(visual, |tree, _| assert!(tree.loading.contains("lazy")));
        let before_removal = events.borrow().len();
        tree.update(visual, |tree, cx| {
            tree.set_roots(
                vec![TreeNode::branch("a", "Alpha", vec![TreeNode::leaf("new", "New")])],
                cx,
            )
        });
        assert_eq!(active(&tree, visual), None);
        assert_eq!(expanded(&tree, visual), ["a"]);
        tree.read_with(visual, |tree, _| assert!(tree.loading.is_empty()));
        assert!(shown(visual, "tree-row-new") && !shown(visual, "tree-row-lazy"));
        assert_eq!(events.borrow().len(), before_removal, "set_roots emits nothing");
        assert_eq!(events.borrow()[..before.len()], before[..]);

        // With no active row, Down starts from the first row and reports it.
        visual.simulate_keystrokes("down");
        assert_eq!(active(&tree, visual).as_deref(), Some("a"));
        assert_eq!(events.borrow().last().map(String::as_str), Some("active:Some(\"a\")"));
    }

    #[gpui_pre::test]
    fn set_roots_tolerates_duplicate_ids_and_leaves_controlled_expansion_alone(
        cx: &mut TestAppContext,
    ) {
        let (tree, visual, events, _) = open(cx, Tree::new("Folders", folders()));
        tree.update(visual, |tree, cx| {
            tree.set_roots(
                vec![
                    TreeNode::leaf("dup", "One"),
                    TreeNode::branch("dup", "Two", vec![TreeNode::leaf("dup", "Three")]),
                    TreeNode::lazy("dup", "Four"),
                    TreeNode::leaf("z", "Zeta"),
                ],
                cx,
            );
            tree.set_active(Some("dup"), cx);
        });
        assert!(shown(visual, "tree-row-dup"));
        assert_eq!(active(&tree, visual).as_deref(), Some("dup"));
        tree.read_with(visual, |tree, _| assert_eq!(tree.visible().len(), 4));
        // Keys and presses on rows that share an id neither panic nor loop. Lookups resolve to
        // the first `dup`, a leaf, so the lazy one further down never starts a load.
        click(visual, "tree-row-z");
        visual.simulate_keystrokes("home right down up shift-f10 end");
        click(visual, "tree-row-dup");
        let on_duplicate = bounds(visual, "tree-row-dup").center();
        visual.simulate_mouse_down(on_duplicate, MouseButton::Right, Modifiers::default());
        assert!(!events.borrow().iter().any(|event| event.starts_with("load:")));
        assert!(expanded(&tree, visual).is_empty());
        tree.update(visual, |tree, cx| tree.set_roots(Vec::new(), cx));
        assert_eq!(active(&tree, visual), None);
        assert!(!shown(visual, "tree-row-dup"));

        // A controlled tree's expanded set is the owner's: ids that are gone stay in it.
        let owned = HashSet::from(["a".to_owned(), "gone".to_owned()]);
        let (tree, visual, events, _) =
            open(cx, Tree::controlled("Folders", folders(), owned.clone()));
        tree.update(visual, |tree, cx| {
            tree.set_roots(vec![TreeNode::leaf("b", "Beta"), TreeNode::leaf("c", "Gamma")], cx)
        });
        tree.read_with(visual, |tree, _| assert_eq!(tree.expanded(), &owned));
        assert_eq!(active(&tree, visual), None, "`a` was active and is gone");
        assert!(shown(visual, "tree-row-c"));
        assert!(events.borrow().is_empty());
    }

    #[gpui_pre::test]
    fn set_active_moves_the_active_row_without_an_event(cx: &mut TestAppContext) {
        let (tree, visual, events, _) = open(cx, Tree::new("Folders", folders()));
        assert_eq!(active(&tree, visual).as_deref(), Some("a"));

        tree.update(visual, |tree, cx| tree.set_active(Some("b"), cx));
        assert_eq!(active(&tree, visual).as_deref(), Some("b"));
        // An id that is not in the tree, or that names the loading placeholder, is ignored.
        tree.update(visual, |tree, cx| tree.set_active(Some("nowhere"), cx));
        tree.update(visual, |tree, cx| tree.set_active(Some("lazy:loading"), cx));
        assert_eq!(active(&tree, visual).as_deref(), Some("b"));

        // A node inside a collapsed branch becomes active; its ancestors stay collapsed.
        tree.update(visual, |tree, cx| tree.set_active(Some("child"), cx));
        assert_eq!(active(&tree, visual).as_deref(), Some("child"));
        assert!(expanded(&tree, visual).is_empty());
        assert!(!shown(visual, "tree-row-child"));

        tree.update(visual, |tree, cx| tree.set_active(None, cx));
        assert_eq!(active(&tree, visual), None);
        assert!(events.borrow().is_empty(), "owner writes emit nothing");

        // Changes made inside the tree are still reported.
        click(visual, "tree-row-b");
        assert_eq!(active(&tree, visual).as_deref(), Some("b"));
        tree.update(visual, |tree, cx| tree.set_active(Some("a"), cx));
        click(visual, "tree-row-b");
        assert_eq!(*events.borrow(), ["active:Some(\"b\")", "active:Some(\"b\")"]);
    }

    #[gpui_pre::test]
    fn secondary_press_requests_a_context_menu_without_activating_the_row(cx: &mut TestAppContext) {
        let (tree, visual, events, contexts) = open(
            cx,
            Tree::new(
                "Folders",
                vec![
                    TreeNode::leaf("first", "First"),
                    TreeNode::branch("a", "Alpha", vec![TreeNode::leaf("child", "Child")])
                        .detail("12"),
                    TreeNode::lazy("lazy", "Lazy"),
                ],
            ),
        );
        let focus = tree.read_with(visual, |tree, _| tree.focus.clone().expect("drawn"));
        assert!(!visual.update(|window, _| focus.is_focused(window)));

        // On the label, on the detail, and on the disclosure target.
        let on_label = bounds(visual, "tree-row-a").center();
        let on_detail = bounds(visual, "tree-detail-a").center();
        let on_disclosure = disclosure(visual, "tree-row-a");
        for position in [on_label, on_detail, on_disclosure] {
            visual.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
            visual.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
        }
        assert_eq!(
            *contexts.borrow(),
            [on_label, on_detail, on_disclosure]
                .map(|position| ContextRequested { id: "a".into(), position })
        );
        assert_eq!(active(&tree, visual).as_deref(), Some("first"), "the owner decides");
        assert!(expanded(&tree, visual).is_empty());
        assert!(events.borrow().is_empty());
        assert!(visual.update(|window, _| focus.is_focused(window)), "a press focuses the tree");

        // The loading placeholder is not a node.
        let lazy = disclosure(visual, "tree-row-lazy");
        visual.simulate_click(lazy, Modifiers::default());
        let placeholder = bounds(visual, "tree-row-lazy:loading").center();
        visual.simulate_mouse_down(placeholder, MouseButton::Right, Modifiers::default());
        assert_eq!(contexts.borrow().len(), 3);
        events.borrow_mut().clear();

        // A primary click still activates, and the disclosure target still expands.
        visual.simulate_click(on_label, Modifiers::default());
        visual.simulate_click(on_disclosure, Modifiers::default());
        assert_eq!(active(&tree, visual).as_deref(), Some("a"));
        assert_eq!(expanded(&tree, visual), ["a", "lazy"]);
        assert_eq!(*events.borrow(), ["active:Some(\"a\")", "expand:a:true"]);
        assert_eq!(contexts.borrow().len(), 3);
    }

    #[gpui_pre::test]
    fn shift_f10_requests_a_context_menu_for_the_active_row(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let passed_on: Rc<Cell<usize>> = Rc::default();
        let (column, visual) = cx.add_window_view(|_, cx| Column {
            tree: cx.new(|_| Tree::new("Folders", folders())),
            passed_on: passed_on.clone(),
        });
        let tree = column.read_with(visual, |column, _| column.tree.clone());
        let (events, contexts) = record(&tree, visual);

        // Clicking a row focuses the tree; the request is anchored beneath the active row.
        click(visual, "tree-row-b");
        visual.simulate_keystrokes("shift-f10");
        let row = bounds(visual, "tree-row-b");
        assert_eq!(
            *contexts.borrow(),
            [ContextRequested { id: "b".into(), position: point(row.left(), row.bottom()) }]
        );
        visual.simulate_keystrokes("up shift-f10");
        let row = bounds(visual, "tree-row-lazy");
        assert_eq!(
            contexts.borrow().last(),
            Some(&ContextRequested { id: "lazy".into(), position: row.bottom_left() })
        );
        assert_eq!(passed_on.get(), 0, "a handled request stops at the tree");
        assert_eq!(active(&tree, visual).as_deref(), Some("lazy"));
        assert!(expanded(&tree, visual).is_empty());
        assert_eq!(*events.borrow(), ["active:Some(\"b\")", "active:Some(\"lazy\")"]);

        // No active row, or one hidden inside a collapsed branch: nothing to anchor on.
        tree.update(visual, |tree, cx| tree.set_active(None, cx));
        visual.simulate_keystrokes("shift-f10");
        tree.update(visual, |tree, cx| tree.set_active(Some("child"), cx));
        visual.simulate_keystrokes("shift-f10");
        assert_eq!(contexts.borrow().len(), 2);
        assert_eq!(passed_on.get(), 2, "the action is left to ancestors");
    }

    #[gpui_pre::test]
    fn expanded_reports_the_current_set_in_both_modes(cx: &mut TestAppContext) {
        let roots = || {
            vec![
                TreeNode::branch(
                    "a",
                    "Alpha",
                    vec![TreeNode::branch("inner", "Inner", vec![TreeNode::leaf("x", "X")])],
                ),
                TreeNode::leaf("b", "Beta"),
            ]
        };
        let (tree, visual, ..) = open(cx, Tree::new("Folders", roots()));
        assert!(expanded(&tree, visual).is_empty());
        let target = disclosure(visual, "tree-row-a");
        visual.simulate_click(target, Modifiers::default());
        assert_eq!(expanded(&tree, visual), ["a"]);
        visual.simulate_keystrokes("down right");
        assert_eq!(expanded(&tree, visual), ["a", "inner"]);
        visual.simulate_keystrokes("left");
        assert_eq!(expanded(&tree, visual), ["a"]);
        visual.simulate_click(target, Modifiers::default());
        assert!(expanded(&tree, visual).is_empty());

        // Controlled: a request changes nothing until the owner applies it.
        let (tree, visual, events, _) =
            open(cx, Tree::controlled("Folders", roots(), HashSet::new()));
        let target = disclosure(visual, "tree-row-a");
        visual.simulate_click(target, Modifiers::default());
        visual.simulate_keystrokes("right");
        assert!(expanded(&tree, visual).is_empty());
        assert_eq!(*events.borrow(), ["expand:a:true", "expand:a:true"]);
        tree.update(visual, |tree, cx| {
            tree.set_expanded(HashSet::from(["a".to_owned(), "inner".to_owned()]), cx)
        });
        assert_eq!(expanded(&tree, visual), ["a", "inner"]);
        assert!(shown(visual, "tree-row-x"));
    }
}
