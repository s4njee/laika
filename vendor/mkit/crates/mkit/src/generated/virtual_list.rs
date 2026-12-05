//! Fixed-height, scroll-driven virtual list with selectable rows.
extern crate gpui_pre as gpui;

use gpui_pre::{
    Context, EventEmitter, FocusHandle, Focusable, IntoElement, KeyBinding, Modifiers, Render,
    Rgba, ScrollStrategy, UniformListScrollHandle, Window, actions, div, point, prelude::*, px,
    uniform_list,
};
use mkit_core::{
    contrast::{composite, relative_luminance},
    theme::Theme,
};
use std::sync::Arc;

/// Colours derived from theme tokens; see the spec's "Theme tokens used" table.
#[derive(Clone, Copy)]
struct Look {
    border: Rgba,
    selected_bg: Rgba,
    selected_text: Rgba,
    /// Trailing detail text on the list surface.
    detail: Rgba,
    /// Trailing detail text on the selected fill, and on the hover fill where there is one.
    detail_on_fill: Rgba,
    /// Pointer-hover fill for unselected rows (shadcn); `None` outlines the row instead.
    hover_bg: Option<Rgba>,
    hover_border: Rgba,
    focus: Rgba,
    ring: Rgba,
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
            selected_bg: c.accent,
            selected_text: c.accent_text,
            detail: c.text_muted,
            // `text_muted` is unreadable on the solid accent; this theme keeps full strength.
            detail_on_fill: c.accent_text,
            hover_bg: None,
            hover_border: c.border,
            focus: c.focus,
            ring: c.focus,
        };
    }
    let dark = relative_luminance(c.background) < 0.5;
    // shadcn "accent": text mixed 4% (light) or 12% (dark) into the background.
    let accent = mix(c.text, c.background, if dark { 0.12 } else { 0.04 });
    Look {
        border: if dark { c.text.opacity(0.1) } else { c.border },
        selected_bg: accent,
        selected_text: c.text,
        detail: c.text_muted,
        // `text_muted` drops below 4.5:1 on the shadcn-light accent fill, so the detail there is
        // the row's text colour at reduced emphasis.
        detail_on_fill: mix(c.text, accent, DETAIL_ON_FILL_EMPHASIS),
        hover_bg: Some(accent),
        hover_border: c.border,
        focus: c.focus,
        ring: c.focus.opacity(0.5),
    }
}
/// Share of the row's text colour in a detail drawn on the accent fill.
const DETAIL_ON_FILL_EMPHASIS: f32 = 0.65;
/// shadcn/ui focus ring width, drawn outside an empty focused list.
const FOCUS_RING_WIDTH: f32 = 3.0;
fn focus_ring(color: Rgba) -> gpui_pre::BoxShadow {
    gpui_pre::BoxShadow {
        color: color.into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(FOCUS_RING_WIDTH),
        inset: false,
    }
}

pub const KEY_CONTEXT: &str = "MkitVirtualList";
actions!(virtual_list, [Next, Previous, ToggleSelection, First, Last, ExtendNext, ExtendPrevious]);

pub fn default_key_bindings() -> [KeyBinding; 7] {
    [
        KeyBinding::new("down", Next, Some(KEY_CONTEXT)),
        KeyBinding::new("up", Previous, Some(KEY_CONTEXT)),
        KeyBinding::new("space", ToggleSelection, Some(KEY_CONTEXT)),
        KeyBinding::new("home", First, Some(KEY_CONTEXT)),
        KeyBinding::new("end", Last, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-down", ExtendNext, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-up", ExtendPrevious, Some(KEY_CONTEXT)),
    ]
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItem {
    pub id: String,
    pub label: String,
    /// Text shown at the row's trailing edge, muted: a count, a size, a shortcut.
    pub detail: Option<String>,
}
impl ListItem {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self { id: id.into(), label: label.into(), detail: None }
    }
    /// Text shown at the row's trailing edge, muted: a count, a size, a shortcut.
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
    /// The option's accessible name: the label, followed by the detail when there is one.
    fn accessible_name(&self) -> String {
        match &self.detail {
            Some(detail) => format!("{}, {detail}", self.label),
            None => self.label.clone(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveChanged(pub Option<String>);
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionChanged(pub Vec<String>);
impl EventEmitter<ActiveChanged> for VirtualList {}
impl EventEmitter<SelectionChanged> for VirtualList {}

/// Stateful selectable list. GPUI renders only rows in the scroll viewport.
pub struct VirtualList {
    label: String,
    items: Arc<Vec<ListItem>>,
    active: Option<usize>,
    selected: Vec<String>,
    controlled: bool,
    multi: bool,
    extended: bool,
    /// ID of the row a Shift range starts from; only kept by an extended-selection list.
    anchor: Option<String>,
    row_height: f32,
    viewport_height: f32,
    list_scroll: UniformListScrollHandle,
    focus: Option<FocusHandle>,
}
impl VirtualList {
    pub fn new(label: impl Into<String>, items: Vec<ListItem>) -> Self {
        let active = (!items.is_empty()).then_some(0);
        Self {
            label: label.into(),
            items: Arc::new(items),
            active,
            selected: Vec::new(),
            controlled: false,
            multi: true,
            extended: false,
            anchor: None,
            row_height: 32.0,
            viewport_height: 320.0,
            list_scroll: UniformListScrollHandle::new(),
            focus: None,
        }
    }
    pub fn controlled(
        label: impl Into<String>,
        items: Vec<ListItem>,
        selected: Vec<String>,
    ) -> Self {
        let mut list = Self::new(label, items);
        list.selected = selected;
        list.controlled = true;
        list
    }
    pub fn single_selection(mut self) -> Self {
        self.multi = false;
        self
    }
    /// Desktop list selection: a click selects only that row, the platform's secondary
    /// modifier (⌘ on macOS, Ctrl elsewhere) toggles one row, Shift extends from the anchor.
    ///
    /// Only a multiple-selection list can be extended; with `single_selection` the list
    /// stays single.
    pub fn extended_selection(mut self) -> Self {
        self.extended = true;
        self
    }
    pub fn row_height(mut self, height: f32) -> Self {
        self.row_height = height.max(1.0);
        self
    }
    pub fn viewport_height(mut self, height: f32) -> Self {
        self.viewport_height = height.max(1.0);
        self
    }
    pub fn selected(&self) -> &[String] {
        &self.selected
    }
    pub fn active(&self) -> Option<&str> {
        self.active.and_then(|i| self.items.get(i)).map(|v| v.id.as_str())
    }
    pub fn visible_range(&self, start: usize, count: usize) -> std::ops::Range<usize> {
        let start = start.min(self.items.len());
        start..start.saturating_add(count).min(self.items.len())
    }
    /// Legacy compatibility shim. GPUI now derives the rendered range from scroll position.
    #[deprecated(note = "visible rows are derived from the GPUI scroll position")]
    pub fn set_visible_window(&mut self, start: usize, _count: usize, cx: &mut Context<Self>) {
        self.list_scroll
            .scroll_to_item(start.min(self.items.len().saturating_sub(1)), ScrollStrategy::Top);
        cx.notify();
    }
    pub fn set_items(&mut self, items: Vec<ListItem>, cx: &mut Context<Self>) {
        self.items = Arc::new(items);
        self.selected.retain(|id| self.items.iter().any(|i| &i.id == id));
        self.anchor = self.anchor.take().filter(|id| self.items.iter().any(|i| &i.id == id));
        self.active = self
            .active
            .filter(|i| *i < self.items.len())
            .or_else(|| (!self.items.is_empty()).then_some(0));
        cx.notify();
    }
    pub fn set_selection(&mut self, selected: Vec<String>, cx: &mut Context<Self>) {
        self.selected = selected;
        cx.notify();
    }
    fn move_active(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.items.is_empty() {
            return;
        }
        let next = self.active.map_or(if delta > 0 { 0 } else { self.items.len() - 1 }, |i| {
            (i as isize + delta).clamp(0, self.items.len() as isize - 1) as usize
        });
        self.active = Some(next);
        cx.emit(ActiveChanged(self.active().map(str::to_owned)));
        self.list_scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }
    fn is_extended(&self) -> bool {
        self.extended && self.multi
    }
    /// Row a Shift range starts from: the anchor, else the active row, else the first row.
    fn range_origin(&self) -> Option<usize> {
        self.anchor
            .as_deref()
            .and_then(|id| self.items.iter().position(|item| item.id == id))
            .or(self.active.filter(|i| *i < self.items.len()))
            .or((!self.items.is_empty()).then_some(0))
    }
    /// Ask for `next` as the whole selection. A request that changes nothing is dropped.
    fn request_selection(&mut self, next: Vec<String>, cx: &mut Context<Self>) {
        if next == self.selected {
            return;
        }
        if !self.controlled {
            self.selected = next.clone();
        }
        cx.emit(SelectionChanged(next));
        cx.notify();
    }
    /// Ask for every row between `origin` and `to`, in list order, and pin the anchor on
    /// `origin`.
    fn request_range(&mut self, origin: usize, to: usize, cx: &mut Context<Self>) {
        let Some(last) = self.items.len().checked_sub(1) else {
            return;
        };
        let (origin, to) = (origin.min(last), to.min(last));
        self.anchor = Some(self.items[origin].id.clone());
        let next = self.items[origin.min(to)..=origin.max(to)]
            .iter()
            .map(|item| item.id.clone())
            .collect();
        self.request_selection(next, cx);
    }
    fn request_toggle(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.active().map(str::to_owned) else {
            return;
        };
        if self.is_extended() {
            self.anchor = Some(id.clone());
        }
        let mut next = self.selected.clone();
        if next.contains(&id) {
            next.retain(|v| v != &id);
        } else {
            if !self.multi {
                next.clear();
            }
            next.push(id);
        }
        self.request_selection(next, cx);
    }
    fn click_row(&mut self, index: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        if index >= self.items.len() {
            return;
        }
        // Resolved before the click moves the active row, which a first Shift-click ranges from.
        let origin = self.range_origin();
        if self.active != Some(index) {
            self.active = Some(index);
            cx.emit(ActiveChanged(self.active().map(str::to_owned)));
            cx.notify();
        }
        if !self.is_extended() || (modifiers.secondary() && !modifiers.shift) {
            self.request_toggle(cx);
        } else if modifiers.shift {
            self.request_range(origin.unwrap_or(index), index, cx);
        } else {
            let id = self.items[index].id.clone();
            self.anchor = Some(id.clone());
            let sole = self.selected.len() == 1 && self.selected[0] == id;
            self.request_selection(if sole { Vec::new() } else { vec![id] }, cx);
        }
    }
    /// Shift+arrow: move the active row and select from the anchor to it.
    fn extend_active(&mut self, delta: isize, cx: &mut Context<Self>) {
        if !self.is_extended() {
            cx.propagate();
            return;
        }
        let origin = self.range_origin();
        self.move_active(delta, cx);
        if let (Some(origin), Some(active)) = (origin, self.active) {
            self.request_range(origin, active, cx);
        }
    }
}
impl Focusable for VirtualList {
    fn focus_handle(&self, cx: &gpui_pre::App) -> FocusHandle {
        self.focus.clone().unwrap_or_else(|| cx.focus_handle())
    }
}

impl Render for VirtualList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let look = look(&theme);
        let focus = self.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        // `:focus-visible`: the active row outline shows for keyboard focus only.
        let focused = focus.is_focused(window) && window.last_input_was_keyboard();
        let items = self.items.clone();
        let entity = cx.entity();
        let list_id = entity.entity_id();
        let selected = self.selected.clone();
        let active = self.active;
        let count = items.len();
        let row_height = self.row_height;
        let hairline = px(theme.borders.hairline);
        let transparent = theme.colors.background.opacity(0.);
        let list = uniform_list(
            ("mkit-virtual-list-items", cx.entity().entity_id()),
            count,
            move |range, _, _| {
                range
                    .map(|i| {
                        let item = &items[i];
                        let entity = entity.clone();
                        let is_active = active == Some(i);
                        let is_selected = selected.contains(&item.id);
                        let fills_on_hover = !is_selected && !(focused && is_active);
                        // The detail follows the hover fill of its own row only.
                        let hover_group = (item.detail.is_some()
                            && fills_on_hover
                            && look.hover_bg.is_some())
                        .then(|| gpui_pre::SharedString::from(format!("{list_id}-{}", item.id)));
                        div()
                            .id(item.id.clone())
                            .debug_selector(|| format!("virtual-list-row-{}", item.id))
                            .role(gpui_pre::accesskit::Role::ListBoxOption)
                            .aria_label(item.accessible_name())
                            .aria_selected(is_selected)
                            .when(is_active, |row| row.aria_active_descendant())
                            .aria_position_in_set(i + 1)
                            .aria_size_of_set(items.len())
                            .on_click(move |event, _, cx| {
                                let modifiers = event.modifiers();
                                entity.update(cx, |list, cx| list.click_row(i, modifiers, cx));
                            })
                            .w_full()
                            .h(px(row_height))
                            .px(px(theme.spacing.small))
                            .flex()
                            .items_center()
                            .rounded(px(theme.radii.small))
                            .border(hairline)
                            .border_color(if focused && is_active {
                                look.focus
                            } else {
                                transparent
                            })
                            .text_size(px(theme.typography.body))
                            .when(is_selected, |row| {
                                row.bg(look.selected_bg).text_color(look.selected_text)
                            })
                            .when(!is_selected, |row| row.text_color(theme.colors.text))
                            .when(fills_on_hover, |row| {
                                row.hover(move |style| match look.hover_bg {
                                    Some(fill) => style.bg(fill),
                                    None => style.border_color(look.hover_border),
                                })
                            })
                            .when_some(hover_group.clone(), |row, group| row.group(group))
                            .map(|row| match &item.detail {
                                None => row.child(item.label.clone()),
                                Some(detail) => row
                                    .gap(px(theme.spacing.small))
                                    .child(
                                        div()
                                            .debug_selector(|| {
                                                format!("virtual-list-label-{}", item.id)
                                            })
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(item.label.clone()),
                                    )
                                    .child(
                                        div()
                                            .debug_selector(|| {
                                                format!("virtual-list-detail-{}", item.id)
                                            })
                                            .flex_none()
                                            .text_color(if is_selected {
                                                look.detail_on_fill
                                            } else {
                                                look.detail
                                            })
                                            .when_some(hover_group, |detail, group| {
                                                detail.group_hover(group, move |style| {
                                                    style.text_color(look.detail_on_fill)
                                                })
                                            })
                                            .child(detail.clone()),
                                    ),
                            })
                    })
                    .collect::<Vec<_>>()
            },
        )
        .track_scroll(&self.list_scroll)
        .w_full()
        .h(px(self.viewport_height))
        .p(px(theme.spacing.xsmall));

        div()
            .id(self.label.clone())
            .key_context(KEY_CONTEXT)
            .track_focus(&focus)
            .tab_index(0)
            .role(gpui_pre::accesskit::Role::ListBox)
            .aria_label(self.label.clone())
            .border(hairline)
            .border_color(look.border)
            .rounded(px(theme.radii.large))
            .overflow_hidden()
            .bg(theme.colors.surface)
            // With no rows there is no active-row outline, so the list itself shows focus.
            .when(focused && count == 0, |list| {
                list.border_color(look.focus).shadow(vec![focus_ring(look.ring)])
            })
            .on_action(cx.listener(|this, _: &Next, _, cx| this.move_active(1, cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.move_active(-1, cx)))
            .on_action(cx.listener(|this, _: &ToggleSelection, _, cx| this.request_toggle(cx)))
            .on_action(cx.listener(|this, _: &ExtendNext, _, cx| this.extend_active(1, cx)))
            .on_action(cx.listener(|this, _: &ExtendPrevious, _, cx| this.extend_active(-1, cx)))
            .on_action(cx.listener(|this, _: &First, _, cx| {
                if !this.items.is_empty() {
                    this.active = Some(0);
                    this.list_scroll.scroll_to_item(0, ScrollStrategy::Nearest);
                    cx.emit(ActiveChanged(this.active().map(str::to_owned)));
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &Last, _, cx| {
                if !this.items.is_empty() {
                    let last = this.items.len() - 1;
                    this.active = Some(last);
                    this.list_scroll.scroll_to_item(last, ScrollStrategy::Nearest);
                    cx.emit(ActiveChanged(this.active().map(str::to_owned)));
                    cx.notify();
                }
            }))
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visible_window_is_clamped_and_bounded() {
        let list = VirtualList::new(
            "items",
            (0..10).map(|i| ListItem::new(i.to_string(), "row")).collect(),
        );
        assert_eq!(list.visible_range(4, 3), 4..7);
        assert_eq!(list.visible_range(9, 8), 9..10);
        assert_eq!(list.visible_range(99, 8), 10..10);
    }

    #[test]
    fn detail_is_optional_and_joins_the_accessible_name() {
        let plain = ListItem::new("lens", "50mm f/1.8");
        assert_eq!(plain.detail, None);
        assert_eq!(plain.accessible_name(), "50mm f/1.8");
        let counted = plain.clone().detail("1,204");
        assert_eq!(counted.detail.as_deref(), Some("1,204"));
        assert_eq!(counted.accessible_name(), "50mm f/1.8, 1,204");
        assert_eq!((counted.id.as_str(), counted.label.as_str()), ("lens", "50mm f/1.8"));
        assert_ne!(plain, counted);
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
            assert!(rest >= target, "{}: detail on the list surface is {rest:.2}:1", theme.name);
            let selected = contrast_ratio(look.detail_on_fill, look.selected_bg);
            assert!(
                selected >= target,
                "{}: detail on the selected fill is {selected:.2}:1",
                theme.name
            );
            // Where hover fills the row the detail switches colour with it; where hover only
            // outlines the row the detail stays on the list surface.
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
}

#[cfg(test)]
mod gpui_tests {
    use super::*;
    use gpui_pre::{AppContext, Entity, Modifiers, ParentElement, TestAppContext, point};
    use std::{cell::RefCell, rc::Rc};

    struct Host {
        list: Option<Entity<VirtualList>>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let list = self.list.get_or_insert_with(|| {
                cx.new(|_| {
                    VirtualList::new(
                        "large-list",
                        (0..10_000)
                            .map(|i| ListItem::new(format!("item-{i}"), format!("Item {i}")))
                            .collect(),
                    )
                })
            });
            div().child(list.clone())
        }
    }

    #[gpui_pre::test]
    fn large_list_virtualizes_and_keyboard_navigation_scrolls_active_row(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let (host, visual) = cx.add_window_view(|_, _| Host { list: None });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let list = host.read_with(visual, |host, _| host.list.as_ref().unwrap().clone());
        visual.update(|window, cx| list.focus_handle(cx).focus(window, cx));
        visual.simulate_keystrokes("end");
        visual.update(|window, cx| window.draw(cx).clear(cx));
        list.read_with(visual, |list, _| {
            assert_eq!(list.active, Some(9_999));
            assert!(list.list_scroll.is_scrollable());
            assert_eq!(list.list_scroll.is_scrolled_to_end(), Some(true));
        });
    }

    #[gpui_pre::test]
    fn large_list_responds_to_pointer_wheel_scroll(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_light_theme);
        let (host, visual) = cx.add_window_view(|_, _| Host { list: None });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let list = host.read_with(visual, |host, _| host.list.as_ref().unwrap().clone());
        visual.simulate_mouse_move(gpui_pre::point(px(10.), px(100.)), None, Default::default());
        visual.simulate_event(gpui_pre::ScrollWheelEvent {
            position: gpui_pre::point(px(10.), px(100.)),
            delta: gpui_pre::ScrollDelta::Pixels(gpui_pre::point(px(0.), px(-10_000.))),
            modifiers: Default::default(),
            touch_phase: gpui_pre::TouchPhase::Moved,
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        list.read_with(visual, |list, _| {
            assert!(list.list_scroll.is_scrollable());
            assert!(!list.list_scroll.is_scrolled_to_end().unwrap_or(false));
            assert!(f32::from(list.list_scroll.0.borrow().base_handle.offset().y) < 0.0);
        });
    }

    #[gpui_pre::test]
    fn row_click_activates_and_toggles_selection(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_light_theme);
        let (list, visual) = cx.add_window_view(|_, _| {
            VirtualList::new("files", vec![ListItem::new("a", "Alpha"), ListItem::new("b", "Beta")])
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let row = point(px(12.), px(48.));
        visual.simulate_click(row, Modifiers::default());
        list.read_with(visual, |list, _| {
            assert_eq!(list.active(), Some("b"));
            assert_eq!(list.selected(), &["b".to_owned()]);
        });
        visual.simulate_click(row, Modifiers::default());
        list.read_with(visual, |list, _| {
            assert_eq!(list.active(), Some("b"));
            assert!(list.selected().is_empty());
        });
    }

    #[gpui_pre::test]
    fn controlled_row_click_waits_for_owner_selection(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_light_theme);
        let (list, visual) = cx.add_window_view(|_, _| {
            VirtualList::controlled(
                "files",
                vec![ListItem::new("a", "Alpha"), ListItem::new("b", "Beta")],
                vec!["a".to_owned()],
            )
            .single_selection()
        });
        let requests = Rc::new(RefCell::new(Vec::new()));
        let request_log = requests.clone();
        let _subscription = visual.update(|_, app| {
            app.subscribe(&list, move |_, event: &SelectionChanged, _| {
                request_log.borrow_mut().push(event.0.clone());
            })
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let row = point(px(12.), px(48.));
        visual.simulate_click(row, Modifiers::default());
        list.read_with(visual, |list, _| {
            assert_eq!(list.active(), Some("b"));
            assert_eq!(list.selected(), &["a".to_owned()]);
        });
        assert_eq!(*requests.borrow(), vec![vec!["b".to_owned()]]);
        list.update(visual, |list, cx| list.set_selection(vec!["b".to_owned()], cx));
        list.read_with(visual, |list, _| assert_eq!(list.selected(), &["b".to_owned()]));
    }

    type Log<T> = Rc<RefCell<Vec<T>>>;
    /// The list, its window, and the `SelectionChanged` and `ActiveChanged` payloads it emits.
    type Opened<'a> = (
        Entity<VirtualList>,
        &'a mut gpui_pre::VisualTestContext,
        Log<Vec<String>>,
        Log<Option<String>>,
    );

    /// Five rows, `a` to `e`; with `details` each carries a count.
    fn letters(details: bool) -> Vec<ListItem> {
        [("a", "Alpha"), ("b", "Beta"), ("c", "Gamma"), ("d", "Delta"), ("e", "Epsilon")]
            .into_iter()
            .enumerate()
            .map(|(index, (id, label))| {
                let item = ListItem::new(id, label);
                if details { item.detail(format!("{}", (index + 1) * 12)) } else { item }
            })
            .collect()
    }

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    /// Opens `list` as a window's root view and records every event it emits.
    fn open(cx: &mut TestAppContext, list: VirtualList) -> Opened<'_> {
        cx.update(mkit_core::theme::set_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let (list, visual) = cx.add_window_view(move |_, _| list);
        let selections: Log<Vec<String>> = Rc::default();
        let actives: Log<Option<String>> = Rc::default();
        let (selection_log, active_log) = (selections.clone(), actives.clone());
        visual.update(|_, app| {
            app.subscribe(&list, move |_, event: &SelectionChanged, _| {
                selection_log.borrow_mut().push(event.0.clone());
            })
            .detach();
            app.subscribe(&list, move |_, event: &ActiveChanged, _| {
                active_log.borrow_mut().push(event.0.clone());
            })
            .detach();
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        (list, visual, selections, actives)
    }

    /// Redraws, then clicks the centre of the element with this debug selector.
    fn click(visual: &mut gpui_pre::VisualTestContext, selector: &'static str, held: Modifiers) {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = visual.debug_bounds(selector).unwrap_or_else(|| panic!("no {selector}"));
        visual.simulate_click(bounds.center(), held);
    }

    fn selected(
        list: &Entity<VirtualList>,
        visual: &mut gpui_pre::VisualTestContext,
    ) -> Vec<String> {
        list.read_with(visual, |list, _| list.selected().to_vec())
    }

    fn active(
        list: &Entity<VirtualList>,
        visual: &mut gpui_pre::VisualTestContext,
    ) -> Option<String> {
        list.read_with(visual, |list, _| list.active().map(str::to_owned))
    }

    #[gpui_pre::test]
    fn default_mode_clicks_toggle_whatever_modifier_is_held(cx: &mut TestAppContext) {
        for details in [false, true] {
            let (list, visual, selections, actives) =
                open(cx, VirtualList::new("lenses", letters(details)));
            click(visual, "virtual-list-row-b", Modifiers::default());
            assert_eq!(selected(&list, visual), ids(&["b"]), "details: {details}");
            click(visual, "virtual-list-row-d", Modifiers::default());
            assert_eq!(selected(&list, visual), ids(&["b", "d"]));
            // Modifiers mean nothing without `extended_selection`: each click toggles its row.
            click(visual, "virtual-list-row-a", Modifiers::shift());
            assert_eq!(selected(&list, visual), ids(&["b", "d", "a"]));
            click(visual, "virtual-list-row-d", Modifiers::secondary_key());
            assert_eq!(selected(&list, visual), ids(&["b", "a"]));
            click(visual, "virtual-list-row-b", Modifiers::default());
            assert_eq!(selected(&list, visual), ids(&["a"]));
            assert_eq!(active(&list, visual).as_deref(), Some("b"));
            assert_eq!(
                *selections.borrow(),
                vec![
                    ids(&["b"]),
                    ids(&["b", "d"]),
                    ids(&["b", "d", "a"]),
                    ids(&["b", "a"]),
                    ids(&["a"])
                ]
            );
            assert_eq!(
                *actives.borrow(),
                ["b", "d", "a", "d", "b"].map(|id| Some(id.to_owned())).to_vec()
            );
            list.read_with(visual, |list, _| assert_eq!(list.anchor, None));
        }
    }

    #[gpui_pre::test]
    fn extended_plain_click_selects_only_that_row_and_a_second_click_clears(
        cx: &mut TestAppContext,
    ) {
        let (list, visual, selections, actives) =
            open(cx, VirtualList::new("lenses", letters(true)).extended_selection());
        click(visual, "virtual-list-row-b", Modifiers::default());
        assert_eq!(selected(&list, visual), ids(&["b"]));
        click(visual, "virtual-list-row-d", Modifiers::default());
        assert_eq!(selected(&list, visual), ids(&["d"]));
        assert_eq!(active(&list, visual).as_deref(), Some("d"));
        // The sole selected row: a second plain click clears.
        click(visual, "virtual-list-row-d", Modifiers::default());
        assert!(selected(&list, visual).is_empty());
        assert_eq!(active(&list, visual).as_deref(), Some("d"));
        // A plain click on one of several selected rows keeps just that row.
        list.update(visual, |list, cx| list.set_selection(ids(&["a", "c", "e"]), cx));
        click(visual, "virtual-list-row-c", Modifiers::default());
        assert_eq!(selected(&list, visual), ids(&["c"]));
        assert_eq!(*selections.borrow(), vec![ids(&["b"]), ids(&["d"]), Vec::new(), ids(&["c"])]);
        // `ActiveChanged` only when the active row changes.
        assert_eq!(*actives.borrow(), ["b", "d", "c"].map(|id| Some(id.to_owned())).to_vec());
    }

    #[gpui_pre::test]
    fn extended_secondary_click_toggles_one_row_and_leaves_the_rest(cx: &mut TestAppContext) {
        let (list, visual, selections, _) =
            open(cx, VirtualList::new("lenses", letters(false)).extended_selection());
        click(visual, "virtual-list-row-b", Modifiers::default());
        click(visual, "virtual-list-row-d", Modifiers::secondary_key());
        assert_eq!(selected(&list, visual), ids(&["b", "d"]));
        click(visual, "virtual-list-row-a", Modifiers::secondary_key());
        assert_eq!(selected(&list, visual), ids(&["b", "d", "a"]));
        assert_eq!(active(&list, visual).as_deref(), Some("a"));
        click(visual, "virtual-list-row-b", Modifiers::secondary_key());
        assert_eq!(selected(&list, visual), ids(&["d", "a"]));
        // A secondary click moves the anchor: the next Shift-click ranges from `b`.
        click(visual, "virtual-list-row-c", Modifiers::shift());
        assert_eq!(selected(&list, visual), ids(&["b", "c"]));
        assert_eq!(
            *selections.borrow(),
            vec![
                ids(&["b"]),
                ids(&["b", "d"]),
                ids(&["b", "d", "a"]),
                ids(&["d", "a"]),
                ids(&["b", "c"])
            ]
        );
    }

    #[gpui_pre::test]
    fn extended_shift_click_selects_the_range_from_the_anchor_in_list_order(
        cx: &mut TestAppContext,
    ) {
        let (list, visual, selections, actives) =
            open(cx, VirtualList::new("lenses", letters(true)).extended_selection());
        click(visual, "virtual-list-row-c", Modifiers::default());
        click(visual, "virtual-list-row-e", Modifiers::shift());
        assert_eq!(selected(&list, visual), ids(&["c", "d", "e"]));
        assert_eq!(active(&list, visual).as_deref(), Some("e"));
        // Upwards from the same anchor: Shift-click did not move it, and the order is the list's.
        click(visual, "virtual-list-row-a", Modifiers::shift());
        assert_eq!(selected(&list, visual), ids(&["a", "b", "c"]));
        assert_eq!(active(&list, visual).as_deref(), Some("a"));
        // The anchor row itself.
        click(visual, "virtual-list-row-c", Modifiers::shift());
        assert_eq!(selected(&list, visual), ids(&["c"]));
        // A repeat asks for what is already selected, so nothing is emitted.
        click(visual, "virtual-list-row-c", Modifiers::shift());
        // Shift wins when the secondary modifier is held as well.
        let both = Modifiers { shift: true, ..Modifiers::secondary_key() };
        click(visual, "virtual-list-row-d", both);
        assert_eq!(selected(&list, visual), ids(&["c", "d"]));
        assert_eq!(
            *selections.borrow(),
            vec![
                ids(&["c"]),
                ids(&["c", "d", "e"]),
                ids(&["a", "b", "c"]),
                ids(&["c"]),
                ids(&["c", "d"])
            ]
        );
        assert_eq!(
            *actives.borrow(),
            ["c", "e", "a", "c", "d"].map(|id| Some(id.to_owned())).to_vec()
        );
    }

    #[gpui_pre::test]
    fn extended_shift_click_without_an_anchor_ranges_from_the_active_row(cx: &mut TestAppContext) {
        // A new list: the first row is active and nothing has been clicked.
        let (list, visual, ..) =
            open(cx, VirtualList::new("lenses", letters(false)).extended_selection());
        click(visual, "virtual-list-row-d", Modifiers::shift());
        assert_eq!(selected(&list, visual), ids(&["a", "b", "c", "d"]));
        // The row the range started from is now the anchor, not the clicked row.
        click(visual, "virtual-list-row-b", Modifiers::shift());
        assert_eq!(selected(&list, visual), ids(&["a", "b"]));

        // The keyboard moved the active row to `c`; still no click.
        let (list, visual, ..) =
            open(cx, VirtualList::new("lenses", letters(false)).extended_selection());
        visual.update(|window, cx| list.focus_handle(cx).focus(window, cx));
        visual.simulate_keystrokes("down down");
        assert_eq!(active(&list, visual).as_deref(), Some("c"));
        click(visual, "virtual-list-row-a", Modifiers::shift());
        assert_eq!(selected(&list, visual), ids(&["a", "b", "c"]));
        click(visual, "virtual-list-row-e", Modifiers::shift());
        assert_eq!(selected(&list, visual), ids(&["c", "d", "e"]));

        // No active row at all falls back to the first row.
        let (list, visual, ..) =
            open(cx, VirtualList::new("lenses", letters(false)).extended_selection());
        list.update(visual, |list, _| list.active = None);
        click(visual, "virtual-list-row-c", Modifiers::shift());
        assert_eq!(selected(&list, visual), ids(&["a", "b", "c"]));
    }

    #[gpui_pre::test]
    fn controlled_extended_list_requests_and_waits_for_the_owner(cx: &mut TestAppContext) {
        let (list, visual, selections, actives) = open(
            cx,
            VirtualList::controlled("lenses", letters(true), ids(&["a"])).extended_selection(),
        );
        let apply = |visual: &mut gpui_pre::VisualTestContext, next: &[&str]| {
            list.update(visual, |list, cx| list.set_selection(ids(next), cx));
        };
        let last = || selections.borrow().last().cloned();

        // Plain click on another row asks for just that row.
        click(visual, "virtual-list-row-c", Modifiers::default());
        assert_eq!(last(), Some(ids(&["c"])));
        assert_eq!(selected(&list, visual), ids(&["a"]), "waits for set_selection");
        assert_eq!(active(&list, visual).as_deref(), Some("c"), "the active row moves at once");
        // The owner ignored it: asking again repeats the request.
        click(visual, "virtual-list-row-c", Modifiers::default());
        assert_eq!(*selections.borrow(), vec![ids(&["c"]), ids(&["c"])]);
        apply(visual, &["c"]);

        // Plain click on the sole selected row asks to clear.
        click(visual, "virtual-list-row-c", Modifiers::default());
        assert_eq!(last(), Some(Vec::new()));
        assert_eq!(selected(&list, visual), ids(&["c"]));

        // Secondary click asks to add, then to remove, one row.
        click(visual, "virtual-list-row-e", Modifiers::secondary_key());
        assert_eq!(last(), Some(ids(&["c", "e"])));
        assert_eq!(selected(&list, visual), ids(&["c"]));
        apply(visual, &["c", "e"]);
        click(visual, "virtual-list-row-c", Modifiers::secondary_key());
        assert_eq!(last(), Some(ids(&["e"])));
        assert_eq!(selected(&list, visual), ids(&["c", "e"]));

        // Shift-click asks for the range from the anchor (`c`, the last secondary click) in
        // list order, in both directions.
        click(visual, "virtual-list-row-a", Modifiers::shift());
        assert_eq!(last(), Some(ids(&["a", "b", "c"])));
        assert_eq!(selected(&list, visual), ids(&["c", "e"]));
        click(visual, "virtual-list-row-e", Modifiers::shift());
        assert_eq!(last(), Some(ids(&["c", "d", "e"])));
        assert_eq!(selected(&list, visual), ids(&["c", "e"]));
        apply(visual, &["c", "d", "e"]);
        assert_eq!(selected(&list, visual), ids(&["c", "d", "e"]));

        assert_eq!(selections.borrow().len(), 7);
        assert_eq!(
            *actives.borrow(),
            ["c", "e", "c", "a", "e"].map(|id| Some(id.to_owned())).to_vec()
        );
    }

    #[gpui_pre::test]
    fn set_items_drops_missing_selection_and_anchor(cx: &mut TestAppContext) {
        let (list, visual, ..) =
            open(cx, VirtualList::new("lenses", letters(true)).extended_selection());
        click(visual, "virtual-list-row-b", Modifiers::default());
        click(visual, "virtual-list-row-e", Modifiers::secondary_key());
        click(visual, "virtual-list-row-d", Modifiers::secondary_key());
        assert_eq!(selected(&list, visual), ids(&["b", "e", "d"]));
        list.read_with(visual, |list, _| assert_eq!(list.anchor.as_deref(), Some("d")));

        // `d` and `e` are gone; the anchor was on `d`.
        list.update(visual, |list, cx| {
            list.set_items(
                vec![
                    ListItem::new("x", "Xi"),
                    ListItem::new("b", "Beta"),
                    ListItem::new("c", "Gamma"),
                ],
                cx,
            );
        });
        assert_eq!(selected(&list, visual), ids(&["b"]));
        list.read_with(visual, |list, _| {
            assert_eq!(list.anchor, None);
            assert_eq!(list.active(), Some("x"), "the active index no longer exists");
        });
        // With the anchor gone the range starts at the active row.
        click(visual, "virtual-list-row-c", Modifiers::shift());
        assert_eq!(selected(&list, visual), ids(&["x", "b", "c"]));

        // A surviving anchor is kept and follows its row to its new position.
        click(visual, "virtual-list-row-b", Modifiers::default());
        list.update(visual, |list, cx| {
            list.set_items(
                vec![
                    ListItem::new("b", "Beta"),
                    ListItem::new("y", "Psi"),
                    ListItem::new("z", "Zeta"),
                ],
                cx,
            );
        });
        list.read_with(visual, |list, _| assert_eq!(list.anchor.as_deref(), Some("b")));
        click(visual, "virtual-list-row-z", Modifiers::shift());
        assert_eq!(selected(&list, visual), ids(&["b", "y", "z"]));

        // Emptying the list leaves nothing to range over; refilling it works again.
        list.update(visual, |list, cx| list.set_items(Vec::new(), cx));
        assert!(selected(&list, visual).is_empty());
        list.read_with(visual, |list, _| {
            assert_eq!((list.anchor.clone(), list.active), (None, None))
        });
        list.update(visual, |list, cx| list.set_items(letters(false), cx));
        click(visual, "virtual-list-row-b", Modifiers::shift());
        assert_eq!(selected(&list, visual), ids(&["a", "b"]));
    }

    #[gpui_pre::test]
    fn single_selection_stays_single_with_extended_selection(cx: &mut TestAppContext) {
        let (list, visual, ..) = open(
            cx,
            VirtualList::new("lenses", letters(false)).extended_selection().single_selection(),
        );
        click(visual, "virtual-list-row-b", Modifiers::default());
        click(visual, "virtual-list-row-d", Modifiers::shift());
        assert_eq!(selected(&list, visual), ids(&["d"]));
        click(visual, "virtual-list-row-a", Modifiers::secondary_key());
        assert_eq!(selected(&list, visual), ids(&["a"]));
        click(visual, "virtual-list-row-a", Modifiers::default());
        assert!(selected(&list, visual).is_empty());
        visual.update(|window, cx| list.focus_handle(cx).focus(window, cx));
        visual.simulate_keystrokes("shift-down");
        assert!(selected(&list, visual).is_empty());
        assert_eq!(active(&list, visual).as_deref(), Some("a"));
    }

    #[gpui_pre::test]
    fn extended_keyboard_selects_the_range_from_the_anchor(cx: &mut TestAppContext) {
        let (list, visual, selections, actives) =
            open(cx, VirtualList::new("lenses", letters(false)).extended_selection());
        visual.update(|window, cx| list.focus_handle(cx).focus(window, cx));
        // Space toggles the active row and sets the anchor there.
        visual.simulate_keystrokes("down down space");
        assert_eq!(selected(&list, visual), ids(&["c"]));
        visual.simulate_keystrokes("shift-down shift-down");
        assert_eq!(selected(&list, visual), ids(&["c", "d", "e"]));
        assert_eq!(active(&list, visual).as_deref(), Some("e"));
        // Back through the anchor and out the other side, still in list order.
        visual.simulate_keystrokes("shift-up shift-up shift-up");
        assert_eq!(selected(&list, visual), ids(&["b", "c"]));
        assert_eq!(active(&list, visual).as_deref(), Some("b"));
        // Plain arrows move the active row only; the anchor stays on `c`.
        visual.simulate_keystrokes("down down down");
        assert_eq!(selected(&list, visual), ids(&["b", "c"]));
        visual.simulate_keystrokes("shift-up");
        assert_eq!(selected(&list, visual), ids(&["c", "d"]));
        assert_eq!(
            *selections.borrow(),
            vec![
                ids(&["c"]),
                ids(&["c", "d"]),
                ids(&["c", "d", "e"]),
                ids(&["c", "d"]),
                ids(&["c"]),
                ids(&["b", "c"]),
                ids(&["c", "d"]),
            ]
        );
        assert_eq!(actives.borrow().len(), 11);

        // With no anchor the range starts at the row that was active.
        let (list, visual, ..) =
            open(cx, VirtualList::new("lenses", letters(false)).extended_selection());
        visual.update(|window, cx| list.focus_handle(cx).focus(window, cx));
        visual.simulate_keystrokes("down shift-down shift-down");
        assert_eq!(selected(&list, visual), ids(&["b", "c", "d"]));

        // Without `extended_selection` the two actions change nothing.
        let (list, visual, selections, actives) =
            open(cx, VirtualList::new("lenses", letters(false)));
        visual.update(|window, cx| list.focus_handle(cx).focus(window, cx));
        visual.simulate_keystrokes("shift-down shift-up shift-down");
        assert!(selected(&list, visual).is_empty());
        assert_eq!(active(&list, visual).as_deref(), Some("a"));
        assert!(selections.borrow().is_empty() && actives.borrow().is_empty());
    }

    struct Column {
        list: Entity<VirtualList>,
    }

    impl Render for Column {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(220.)).child(self.list.clone())
        }
    }

    #[gpui_pre::test]
    fn detail_sits_at_the_trailing_edge_and_the_label_gives_way(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_light_theme);
        let (_, visual) = cx.add_window_view(|_, cx| Column {
            list: cx.new(|_| {
                VirtualList::new(
                    "lenses",
                    vec![
                        ListItem::new("short", "50mm").detail("1,204"),
                        ListItem::new(
                            "long",
                            "A lens name far too long to fit beside its count in a narrow column",
                        )
                        .detail("1,204"),
                        ListItem::new("plain", "No detail"),
                    ],
                )
            }),
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let theme = mkit_core::theme::LIGHT;
        let inset = px(theme.spacing.small + theme.borders.hairline);

        let mut widths = Vec::new();
        for (row, label, detail) in [
            ("virtual-list-row-short", "virtual-list-label-short", "virtual-list-detail-short"),
            ("virtual-list-row-long", "virtual-list-label-long", "virtual-list-detail-long"),
        ] {
            let row = visual.debug_bounds(row).unwrap();
            let label = visual.debug_bounds(label).unwrap();
            let detail = visual.debug_bounds(detail).unwrap();
            assert_eq!(row.size.height, px(32.), "one line, the API row height");
            assert!(row.size.width < px(220.));
            // Label from the leading padding; detail flush with the trailing padding.
            assert_eq!(label.left(), row.left() + inset);
            assert_eq!(detail.right(), row.right() - inset);
            assert!(detail.size.width > px(0.) && detail.size.height > px(0.));
            assert_eq!(label.right() + px(theme.spacing.small), detail.left());
            assert!(detail.top() >= row.top() && detail.bottom() <= row.bottom());
            widths.push(detail.size.width);
        }
        // The long label truncated; it did not squeeze or push out the detail.
        assert_eq!(widths[0], widths[1]);

        // A row without a detail has neither wrapper: it renders as it always has.
        assert!(visual.debug_bounds("virtual-list-row-plain").is_some());
        assert!(visual.debug_bounds("virtual-list-label-plain").is_none());
        assert!(visual.debug_bounds("virtual-list-detail-plain").is_none());
    }
}
