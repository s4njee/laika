//! The Library filter bar (L32): Text, Attribute and Metadata above the photos, saved filter
//! presets, and the lock that keeps a filter from one source to the next.
//!
//! The filter itself, and what a photo has to be to pass it, is [`crate::filter`]. This is the
//! bar: its controls are mkit's (toggle buttons for the modes, selects, the search field, and
//! a virtual list for each metadata column), kept in step with the filter each frame.

use std::collections::HashMap;

use gpui_pre::{Context, Div, Entity, FontWeight, Subscription, div, prelude::*, px};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::icon_button::{IconButton, Size as IconSize, Variant as IconVariant};
use mkit::select::{self, OptionItem, Select};
use mkit::toggle_button::{self, ToggleButton};
use mkit::tooltip::Tooltip;
use mkit::virtual_list::{self, ListItem, VirtualList};

use crate::app::Laika;
use crate::assets::Icon;
use crate::catalog::Source;
use crate::dates::DateRange;
use crate::filter::{Column, ColumnKind, Compare, Facet, FilterPresets, LibraryFilter, MAX_COLUMNS, TextField, TextRule};
use crate::ui::{self, icon, layout, palette, theme};

/// The first row of a metadata column: every value.
const ALL: &str = "\u{1}all";
/// The preset menu's two commands, and what it reads when the filter is no preset.
const SAVE: &str = "\u{1}save";
const DELETE: &str = "\u{1}delete";
const CUSTOM: &str = "\u{1}custom";
/// A metadata column's list: how tall it is and each of its rows.
const LIST_HEIGHT: f32 = 132.0;
const ROW_HEIGHT: f32 = 24.0;

/// One metadata column's controls, and what its list was last given.
struct ColumnView {
    kind: ColumnKind,
    select: Entity<Select>,
    list: Entity<VirtualList>,
    shown: Vec<Facet>,
    selection: Vec<String>,
    _subscriptions: [Subscription; 2],
}

pub struct FilterBar {
    pub presets: FilterPresets,
    /// Keep the filter when another source is chosen. Unlocked, each source has its own.
    pub lock: bool,
    per_source: HashMap<Source, LibraryFilter>,
    /// The modes that were on when the filters were last switched off with ⌘L.
    resting: Option<([bool; 3], Option<DateRange>)>,
    /// ⌘F is waiting for the search field to be drawn (frames left to wait), and the frame
    /// it was last drawn in.
    pub(crate) focus_search: u8,
    pub(crate) search_drawn: u64,
    modes: [Entity<ToggleButton>; 3],
    field: Entity<Select>,
    rule: Entity<Select>,
    compare: Entity<Select>,
    preset: Entity<Select>,
    /// The names the preset menu was built with, and whether it offered Delete.
    preset_menu: (Vec<String>, bool),
    preset_subscription: Subscription,
    columns: Vec<ColumnView>,
    facet_query: Option<crate::library_index::QueryKey>,
}

fn preset_select(names: &[String], deletable: bool, cx: &mut Context<Laika>) -> (Entity<Select>, Subscription) {
    // The menu shows eight rows before it scrolls: the commands and the person's own presets
    // come first, so saving one and choosing one never need the scroll.
    let mut options = vec![OptionItem::new(CUSTOM, "Custom filter"), OptionItem::new(SAVE, "Save current filter as preset…")];
    if deletable {
        options.push(OptionItem::new(DELETE, "Delete this preset"));
    }
    options.extend(names.iter().map(|name| OptionItem::new(name.clone(), name.clone())));
    let select = cx.new(|_| Select::controlled("Filter preset", options, Some(CUSTOM.into())));
    let subscription = cx.subscribe(&select, |this, _, e: &select::ValueChanged, cx| match e.0.as_deref() {
        Some(SAVE) => this.ask_filter_preset_name(cx),
        Some(DELETE) => this.delete_current_filter_preset(cx),
        Some(CUSTOM) | None => cx.notify(),
        Some(name) => {
            let name = name.to_string();
            this.apply_filter_preset(&name, cx);
        }
    });
    (select, subscription)
}

pub fn new_bar(cx: &mut Context<Laika>) -> (FilterBar, Vec<Subscription>) {
    let presets = FilterPresets::load(&crate::filter::presets_path());
    let modes = ["Text", "Attribute", "Metadata"].map(|label| cx.new(|_| ToggleButton::controlled(label, false)));
    let field = cx.new(|_| {
        Select::controlled("Search in", TextField::ALL.iter().map(|f| OptionItem::new(f.id(), f.label())).collect(), Some(TextField::Any.id().into()))
    });
    let rule = cx.new(|_| {
        Select::controlled("Search rule", TextRule::ALL.iter().map(|r| OptionItem::new(r.id(), r.label())).collect(), Some(TextRule::ContainsAll.id().into()))
    });
    let compare = cx.new(|_| {
        Select::controlled("Rating is", Compare::ALL.iter().map(|c| OptionItem::new(c.id(), c.label())).collect(), Some(Compare::AtLeast.id().into()))
    });
    let mut subscriptions = vec![
        cx.subscribe(&field, |this, _, e: &select::ValueChanged, cx| {
            let field = TextField::from_id(e.0.as_deref().unwrap_or_default());
            this.change_filter(cx, |f| f.field = field);
        }),
        cx.subscribe(&rule, |this, _, e: &select::ValueChanged, cx| {
            let rule = TextRule::from_id(e.0.as_deref().unwrap_or_default());
            this.change_filter(cx, |f| f.rule = rule);
        }),
        cx.subscribe(&compare, |this, _, e: &select::ValueChanged, cx| {
            let compare = Compare::from_id(e.0.as_deref().unwrap_or_default());
            this.change_filter(cx, |f| f.compare = compare);
        }),
    ];
    for (index, mode) in modes.iter().enumerate() {
        subscriptions.push(cx.subscribe(mode, move |this, _, e: &toggle_button::ValueChanged, cx| this.set_filter_mode(index, e.0, cx)));
    }
    let names = presets.menu_names();
    let (preset, preset_subscription) = preset_select(&names, false, cx);
    let bar = FilterBar {
        presets,
        lock: false,
        per_source: HashMap::new(),
        resting: None,
        focus_search: 0,
        search_drawn: 0,
        modes,
        field,
        rule,
        compare,
        preset,
        preset_menu: (names, false),
        preset_subscription,
        columns: Vec::new(),
        facet_query: None,
    };
    (bar, subscriptions)
}

impl Laika {
    /// Put `filter` in place of the current one and bring the photos and the bar up to date.
    pub fn set_filter(&mut self, filter: LibraryFilter, cx: &mut Context<Self>) {
        if self.filter == filter {
            return;
        }
        self.cancel_scrub_range(cx);
        let text_changed = self.filter.text != filter.text;
        let had_date_range = self.filter.date_range.is_some();
        self.filter = filter;
        if text_changed && self.search.read(cx).query() != self.filter.text {
            let text = self.filter.text.clone();
            self.search.update(cx, |search, cx| search.set_query(text, cx));
        }
        self.prune_selection(cx);
        if had_date_range || self.date_limited() {
            self.reconcile_date_selection(cx);
        }
        self.reveal_pending = true;
        cx.notify();
    }

    pub fn change_filter(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut LibraryFilter)) {
        let mut filter = self.filter.clone();
        f(&mut filter);
        self.set_filter(filter, cx);
    }

    /// Switch Text (0), Attribute (1) or Metadata (2) on or off.
    pub fn set_filter_mode(&mut self, mode: usize, on: bool, cx: &mut Context<Self>) {
        self.filter_bar.resting = None;
        self.change_filter(cx, |f| match mode {
            0 => f.text_on = on,
            1 => f.attribute_on = on,
            _ => f.metadata_on = on,
        });
        cx.notify();
    }

    /// The bar's None: every mode off, what was set in each kept for later.
    pub fn filter_none(&mut self, cx: &mut Context<Self>) {
        self.filter_bar.resting = None;
        self.set_filter(self.filter.switched_off(), cx);
    }

    /// ⌘L: the filters off, or back on as they were.
    pub fn toggle_filters(&mut self, cx: &mut Context<Self>) {
        let on = [self.filter.text_on, self.filter.attribute_on, self.filter.metadata_on];
        let range = self.filter.date_range;
        if on.contains(&true) || range.is_some() {
            self.set_filter(self.filter.switched_off(), cx);
            self.filter_bar.resting = Some((on, range));
        } else if let Some(([text, attribute, metadata], range)) = self.filter_bar.resting.take() {
            self.change_filter(cx, |f| (f.text_on, f.attribute_on, f.metadata_on, f.date_range) = (text, attribute, metadata, range));
        }
    }

    pub(crate) fn date_limited(&self) -> bool {
        self.filter.date_range.is_some() || matches!(self.source, Source::Dates(..) | Source::OnThisDay)
    }

    pub(crate) fn reconcile_date_selection(&mut self, cx: &mut Context<Self>) {
        let visible = self.visible_order();
        if !visible.contains(&self.selected) && let Some(&first) = visible.first() {
            self.select(first, cx);
        }
    }

    pub(crate) fn set_date_range(&mut self, range: Option<DateRange>, cx: &mut Context<Self>) {
        self.filter_bar.resting = None;
        self.change_filter(cx, |filter| filter.date_range = range);
        self.save_ui_state();
    }

    pub(crate) fn date_filter_chip(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let label = self.filter.date_range?.label(self.prefs.region().order);
        Some(div().debug_selector(|| "filter-date-range".into()).child(
            Button::new(format!("{label}  ×")).id(ui::id("filter-date-range")).size(ButtonSize::Small)
                .variant(ButtonVariant::Secondary).aria_label(format!("Clear date filter {label}"))
                .on_activate(crate::develop::toggler(cx, |app, cx| app.set_date_range(None, cx))),
        ))
    }

    /// ⌘F: the Text mode on and the search field ready to type in.
    pub fn find(&mut self, window: &mut gpui_pre::Window, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        self.set_module(crate::app::Module::Library, cx);
        // The gallery has no bar to type in.
        if self.library_view == crate::app::LibraryView::Gallery {
            self.set_library_view(crate::app::LibraryView::Grid, cx);
        }
        self.change_filter(cx, |f| f.text_on = true);
        // The field may not be on screen yet: it takes the focus once it has been drawn.
        self.filter_bar.focus_search = 4;
        self.focus_search_when_drawn(window, cx);
        cx.notify();
    }

    /// Give the search field the focus ⌘F asked for, once a frame has drawn it (its focus
    /// handle only exists from then on). Called at the start of each frame.
    pub(crate) fn focus_search_when_drawn(&mut self, window: &mut gpui_pre::Window, cx: &mut Context<Self>) {
        if self.filter_bar.focus_search == 0 {
            return;
        }
        if self.filter_bar.search_drawn + 1 >= self.frame && self.filter_bar.search_drawn > 0 {
            self.filter_bar.focus_search = 0;
            let focus = gpui_pre::Focusable::focus_handle(self.search.read(cx), cx);
            window.focus(&focus, cx);
        } else {
            // Not drawn last frame: look again after this one (a few times, then give up).
            self.filter_bar.focus_search -= 1;
            window.on_next_frame(|window, _| window.refresh());
        }
    }

    /// What was typed in the search field.
    pub(crate) fn filter_text_typed(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.to_string();
        self.change_filter(cx, |f| {
            // Typing is asking: the Text mode comes on with the first character.
            f.text_on = f.text_on || !text.trim().is_empty();
            f.text = text;
        });
    }

    pub fn toggle_filter_lock(&mut self, cx: &mut Context<Self>) {
        self.filter_bar.lock = !self.filter_bar.lock;
        cx.notify();
    }

    /// Another source is about to show. Unlocked, the filter stays with the source being left
    /// and the new source's own comes back (nothing switched on, for one not seen before).
    pub(crate) fn filter_for_source(&mut self, from: &Source, to: &Source, cx: &mut Context<Self>) {
        if self.filter_bar.lock || from == to {
            return;
        }
        self.filter_bar.per_source.insert(from.clone(), self.filter.clone());
        let next = self.filter_bar.per_source.get(to).cloned().unwrap_or_else(|| self.filter.switched_off());
        self.set_filter(next, cx);
    }

    pub fn apply_filter_preset(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(preset) = self.filter_bar.presets.all().into_iter().find(|p| p.name == name) else { return };
        self.filter_bar.resting = None;
        self.set_filter(preset.filter, cx);
        cx.notify();
    }

    /// Save the current filter under `name` and keep the file of saved filters up to date.
    pub fn save_filter_preset(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = self.filter_bar.presets.put(name, self.filter.clone());
        self.write_filter_presets(cx);
        self.show_notice(format!("Saved the filter preset “{name}”"), cx);
        cx.notify();
    }

    fn delete_current_filter_preset(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.filter_bar.presets.current(&self.filter).filter(|name| self.filter_bar.presets.is_user(name)) else {
            return cx.notify();
        };
        self.filter_bar.presets.remove(&name);
        self.write_filter_presets(cx);
        self.show_notice(format!("Deleted the filter preset “{name}”"), cx);
        cx.notify();
    }

    fn write_filter_presets(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = self.filter_bar.presets.save(&crate::filter::presets_path()) {
            self.show_notice(format!("Couldn't save the filter presets: {error}"), cx);
        }
    }

    /// A click on a star of the Attribute row: that many stars, or none if it is the one set.
    fn set_filter_stars(&mut self, stars: u8, cx: &mut Context<Self>) {
        self.change_filter(cx, |f| f.stars = if f.stars == stars { 0 } else { stars });
    }

    fn set_column_kind(&mut self, index: usize, kind: ColumnKind, cx: &mut Context<Self>) {
        self.change_filter(cx, |f| {
            if let Some(column) = f.columns.get_mut(index) {
                *column = Column::new(kind);
            }
        });
    }

    fn add_filter_column(&mut self, cx: &mut Context<Self>) {
        self.change_filter(cx, |f| {
            if f.columns.len() < MAX_COLUMNS {
                // The first kind not already listed.
                let kind = ColumnKind::ALL.into_iter().find(|k| !f.columns.iter().any(|c| c.kind == *k)).unwrap_or(ColumnKind::Keyword);
                f.columns.push(Column::new(kind));
            }
        });
    }

    fn remove_filter_column(&mut self, index: usize, cx: &mut Context<Self>) {
        self.change_filter(cx, |f| {
            if f.columns.len() > 1 && index < f.columns.len() {
                f.columns.remove(index);
            }
        });
    }

    /// A metadata column's list asks for `ids` to be its selection.
    fn column_selection_asked(&mut self, index: usize, ids: &[String], cx: &mut Context<Self>) {
        let Some(column) = self.filter.columns.get(index) else { return };
        let was_all = column.selected.is_empty();
        let others: Vec<String> = ids.iter().filter(|id| *id != ALL).cloned().collect();
        // The first row is "all": choosing it lets go of the rest, and choosing anything else
        // while it stands lets go of it.
        let chosen = if ids.iter().any(|id| id == ALL) && (others.is_empty() || !was_all) { Vec::new() } else { others };
        self.change_filter(cx, |f| f.columns[index].selected = chosen.into_iter().collect());
        cx.notify();
    }

    /// Each frame: the bar's controls say what the filter is.
    pub fn sync_filter_bar(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter.clone();
        let on = [filter.text_on, filter.attribute_on, filter.metadata_on];
        for (mode, on) in self.filter_bar.modes.clone().iter().zip(on) {
            if mode.read(cx).is_pressed() != on {
                mode.update(cx, |mode, cx| mode.set_pressed(on, cx));
            }
        }
        let set = |select: &Entity<Select>, id: &str, cx: &mut Context<Self>| {
            if select.read(cx).value() != Some(id) {
                select.update(cx, |select, cx| select.set_value(Some(id.to_string()), cx));
            }
        };
        set(&self.filter_bar.field.clone(), filter.field.id(), cx);
        set(&self.filter_bar.rule.clone(), filter.rule.id(), cx);
        set(&self.filter_bar.compare.clone(), filter.compare.id(), cx);

        // The preset menu: rebuilt when the presets change, or when Delete comes or goes.
        let current = self.filter_bar.presets.current(&filter);
        let names = self.filter_bar.presets.menu_names();
        let deletable = current.as_ref().is_some_and(|name| self.filter_bar.presets.is_user(name));
        if self.filter_bar.preset_menu != (names.clone(), deletable) {
            let (select, subscription) = preset_select(&names, deletable, cx);
            self.filter_bar.preset = select;
            self.filter_bar.preset_subscription = subscription;
            self.filter_bar.preset_menu = (names, deletable);
        }
        set(&self.filter_bar.preset.clone(), current.as_deref().unwrap_or(CUSTOM), cx);

        if !filter.metadata_on || self.module != crate::app::Module::Library {
            return;
        }
        let query = self.library_query();
        if self.filter_bar.facet_query.as_ref() == Some(&query) {
            return;
        }
        self.filter_bar.facet_query = Some(query);
        // The columns: one list each, rebuilt when a column changes what it lists.
        let kinds: Vec<ColumnKind> = filter.columns.iter().map(|c| c.kind).collect();
        if self.filter_bar.columns.iter().map(|c| c.kind).ne(kinds.iter().copied()) {
            self.filter_bar.columns = kinds.iter().enumerate().map(|(index, &kind)| self.column_view(index, kind, cx)).collect();
        }
        let in_source = self.catalog.matcher(&self.source);
        let facets = filter.facets(self.catalog.photos().iter().filter(|p| in_source(p)), &self.catalog.label_names);
        drop(in_source);
        for (index, facets) in facets.into_iter().enumerate() {
            let column = &filter.columns[index];
            let view = &mut self.filter_bar.columns[index];
            let selection: Vec<String> = if column.selected.is_empty() { vec![ALL.to_string()] } else { column.selected.iter().cloned().collect() };
            let list = view.list.clone();
            if view.shown != facets {
                let photos: usize = if column.kind == ColumnKind::Keyword { 0 } else { facets.iter().map(|f| f.count).sum() };
                let mut items = vec![ListItem::new(ALL, column.kind.all_label(facets.len())).detail(if photos > 0 { photos.to_string() } else { String::new() })];
                items.extend(facets.iter().map(|f| ListItem::new(f.value.clone(), f.value.clone()).detail(f.count.to_string())));
                view.shown = facets;
                // New items drop a selection they don't hold: give it again below.
                view.selection.clear();
                list.update(cx, |list, cx| list.set_items(items, cx));
            }
            if view.selection != selection {
                view.selection = selection.clone();
                list.update(cx, |list, cx| list.set_selection(selection, cx));
            }
        }
    }

    fn column_view(&mut self, index: usize, kind: ColumnKind, cx: &mut Context<Self>) -> ColumnView {
        let select = cx.new(|_| {
            Select::controlled(format!("Column {}", index + 1), ColumnKind::ALL.iter().map(|k| OptionItem::new(k.id(), k.label())).collect(), Some(kind.id().into()))
        });
        let list = cx.new(|_| {
            VirtualList::controlled(format!("{} values", kind.label()), Vec::new(), vec![ALL.to_string()])
                .extended_selection()
                .row_height(ROW_HEIGHT)
                .viewport_height(LIST_HEIGHT)
        });
        let subscriptions = [
            cx.subscribe(&select, move |this, _, e: &select::ValueChanged, cx| {
                if let Some(kind) = e.0.as_deref().and_then(ColumnKind::from_id) {
                    this.set_column_kind(index, kind, cx);
                }
            }),
            cx.subscribe(&list, move |this, _, e: &virtual_list::SelectionChanged, cx| this.column_selection_asked(index, &e.0, cx)),
        ];
        ColumnView { kind, select, list, shown: Vec::new(), selection: Vec::new(), _subscriptions: subscriptions }
    }

    // ---------------------------------------------------------------- the bar

    /// The bar's first row: the modes, None, the presets and the lock.
    pub fn render_filter_modes(&mut self, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        let off = !(self.filter.text_on || self.filter.attribute_on || self.filter.metadata_on || self.filter.date_range.is_some());
        let lock = self.filter_bar.lock;
        let shown = self.visible_order().len();
        let of = self.source_count(&self.source);
        div()
            .flex()
            .min_w(px(0.0))
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(t.spacing.small))
            .debug_selector(|| "filter-bar".into())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(t.spacing.xsmall))
                    .child(div().mr(px(t.spacing.small)).text_color(p.text_muted).child("Filter"))
                    .children(["filter-text", "filter-attribute", "filter-metadata"].into_iter().zip(self.filter_bar.modes.clone()).map(|(selector, mode)| {
                        div().debug_selector(move || selector.into()).child(mode)
                    }))
                    .child(
                        div().debug_selector(|| "filter-none".into()).child(
                            Button::new("None")
                                .id(ui::id("filter-none"))
                                .variant(if off { ButtonVariant::Secondary } else { ButtonVariant::Ghost })
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| this.filter_none(cx))),
                        ),
                    )
                    .children(self.date_filter_chip(cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.small))
                    .child(
                        div()
                            .debug_selector(|| "filter-count".into())
                            .whitespace_nowrap()
                            .text_size(px(t.typography.caption))
                            .text_color(p.text_muted)
                            .child(if self.filter.is_off() { format!("{of} photos") } else { format!("{shown} of {of}") }),
                    )
                    .child(div().w(px(190.0)).debug_selector(|| "filter-preset".into()).child(self.filter_bar.preset.clone()))
                    .child(
                        div().debug_selector(|| "filter-lock".into()).child(
                            Tooltip::new(
                                if lock { "The filter stays when you change source" } else { "Each source keeps its own filter" },
                                IconButton::new("Lock the filter", icon(if lock { Icon::Lock } else { Icon::LockOpen }, layout::ICON, if lock { p.text } else { p.text_muted }))
                                    .id(ui::id("filter-lock"))
                                    .variant(if lock { IconVariant::Secondary } else { IconVariant::Ghost })
                                    .size(IconSize::Small)
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_filter_lock(cx))),
                            )
                            .id(ui::id("filter-lock-tip")),
                        ),
                    ),
            )
    }

    /// The rows under it, one for each mode that is on.
    pub fn render_filter_rows(&mut self, cx: &mut Context<Self>) -> Vec<Div> {
        let mut rows = Vec::new();
        if self.filter.text_on {
            rows.push(self.render_filter_text(cx));
        }
        if self.filter.attribute_on {
            rows.push(self.render_filter_attributes(cx));
        }
        if self.filter.metadata_on {
            rows.push(self.render_filter_metadata(cx));
        }
        rows
    }

    fn filter_row(&self, name: &'static str, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(t.spacing.medium))
            .px(px(t.spacing.large))
            .py(px(t.spacing.xsmall))
            .bg(p.surface)
            .border_b_1()
            .border_color(p.border)
            .debug_selector(move || name.into())
    }

    fn group(&self, label: &'static str, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        div()
            .flex()
            .items_center()
            .gap(px(t.spacing.xsmall))
            .child(div().mr(px(2.0)).text_size(px(t.typography.caption)).text_color(p.text_muted).child(label))
    }

    fn render_filter_text(&mut self, cx: &mut Context<Self>) -> Div {
        self.filter_bar.search_drawn = self.frame;
        self.filter_row("filter-text-row", cx)
            .flex_wrap()
            .child(div().w(px(190.0)).flex_none().child(self.filter_bar.field.clone()))
            .child(div().w(px(150.0)).flex_none().child(self.filter_bar.rule.clone()))
            .child(div().flex_1().min_w(px(120.0)).debug_selector(|| "filter-search".into()).child(self.search.clone()))
    }

    /// A small button that reads as on or off.
    fn chip(&self, key: String, label: &'static str, on: bool, cx: &mut Context<Self>, toggle: impl Fn(&mut LibraryFilter) + 'static) -> gpui_pre::AnyElement {
        let selector = key.clone();
        div()
            .debug_selector(move || selector.clone())
            .child(
                Button::new(label)
                    .id(ui::id(&key))
                    .variant(if on { ButtonVariant::Secondary } else { ButtonVariant::Ghost })
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(move |this, _, _, cx| this.change_filter(cx, &toggle))),
            )
            .into_any_element()
    }

    fn render_filter_attributes(&mut self, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        let filter = self.filter.clone();
        let flags = [("Picked", Icon::FlagFilled), ("Unflagged", Icon::Flag), ("Rejected", Icon::FlagRejected)].into_iter().enumerate().map(|(i, (label, glyph))| {
            let on = filter.flags[i];
            div().debug_selector(move || format!("filter-flag-{i}")).child(
                Tooltip::new(
                    label,
                    IconButton::new(label, icon(glyph, layout::ICON, if on { p.text } else { p.text_muted }))
                        .id(ui::id(&format!("filter-flag-{i}")))
                        .variant(if on { IconVariant::Secondary } else { IconVariant::Ghost })
                        .size(IconSize::Small)
                        .on_click(cx.listener(move |this, _, _, cx| this.change_filter(cx, |f| f.flags[i] = !f.flags[i]))),
                )
                .id(ui::id(&format!("filter-flag-{i}-tip"))),
            )
        });
        let flags: Vec<_> = flags.collect();
        let stars: Vec<_> = (1..=5u8)
            .map(|n| {
                let filled = n <= filter.stars;
                div().debug_selector(move || format!("filter-star-{n}")).child(
                    IconButton::new(if n == 1 { "1 star".to_string() } else { format!("{n} stars") }, icon(if filled { Icon::StarFilled } else { Icon::Star }, 14.0, if filled { p.text } else { p.disabled }))
                        .id(ui::id(&format!("filter-star-{n}")))
                        .variant(IconVariant::Ghost)
                        .size(IconSize::Small)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_filter_stars(n, cx))),
                )
            })
            .collect();
        let names = self.catalog.label_names.clone();
        let labels: Vec<_> = (0..6usize)
            .map(|i| {
                let on = filter.labels[i];
                let name = names.get(i).cloned().unwrap_or_else(|| "No label".into());
                Tooltip::new(
                    name,
                    div()
                        .id(("filter-label", i))
                        .debug_selector(move || format!("filter-label-{i}"))
                        .size(px(18.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(9.0))
                        .cursor_pointer()
                        .border_1()
                        .border_color(if on { p.text } else { gpui_pre::transparent_black().into() })
                        .child(if i < 5 {
                            ui::label_dot(i, 10.0)
                        } else {
                            // No label: an empty ring.
                            div().size(px(10.0)).rounded(px(5.0)).border_1().border_color(p.text_muted)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.change_filter(cx, |f| f.labels[i] = !f.labels[i]))),
                )
                .id(ui::id(&format!("filter-label-{i}-tip")))
            })
            .collect();
        let edited = [
            self.chip("filter-edited".into(), "Edited", filter.edited == Some(true), cx, |f| f.edited = if f.edited == Some(true) { None } else { Some(true) }),
            self.chip("filter-unedited".into(), "Unedited", filter.edited == Some(false), cx, |f| f.edited = if f.edited == Some(false) { None } else { Some(false) }),
        ];
        let kinds = [
            self.chip("filter-masters".into(), "Masters", filter.copies == Some(false), cx, |f| f.copies = if f.copies == Some(false) { None } else { Some(false) }),
            self.chip("filter-copies".into(), "Copies", filter.copies == Some(true), cx, |f| f.copies = if f.copies == Some(true) { None } else { Some(true) }),
        ];
        let masks = self.chip("filter-unresolved-masks".into(), "Pending or failed masks", filter.unresolved_masks, cx,
            |f| f.unresolved_masks = !f.unresolved_masks);
        self.filter_row("filter-attribute-row", cx)
            .flex_wrap()
            .gap(px(t.spacing.small))
            .child(self.group("Flag", cx).children(flags))
            .child(
                self.group("Rating", cx)
                    .child(div().w(px(58.0)).flex_none().debug_selector(|| "filter-compare".into()).child(self.filter_bar.compare.clone()))
                    .child(div().flex().children(stars)),
            )
            .child(self.group("Label", cx).gap(px(t.spacing.small)).children(labels))
            .child(self.group("Edits", cx).children(edited).child(masks))
            .child(self.group("Kind", cx).children(kinds))
    }

    fn render_filter_metadata(&mut self, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        let count = self.filter_bar.columns.len();
        let columns: Vec<_> = self
            .filter_bar
            .columns
            .iter()
            .enumerate()
            .map(|(index, view)| {
                let chosen = self.filter.columns.get(index).is_some_and(|c| !c.selected.is_empty());
                div()
                    .flex_1()
                    .min_w(px(120.0))
                    .flex()
                    .flex_col()
                    .gap(px(t.spacing.xsmall))
                    .debug_selector(move || format!("filter-column-{index}"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(div().flex_1().min_w(px(0.0)).font_weight(if chosen { FontWeight::MEDIUM } else { FontWeight::NORMAL }).child(view.select.clone()))
                            .when(count > 1, |e| {
                                e.child(
                                    IconButton::new("Remove this column", icon(Icon::X, layout::ICON_SMALL, p.text_muted))
                                        .id(ui::id(&format!("filter-column-remove-{index}")))
                                        .variant(IconVariant::Ghost)
                                        .size(IconSize::Small)
                                        .on_click(cx.listener(move |this, _, _, cx| this.remove_filter_column(index, cx))),
                                )
                            }),
                    )
                    .child(div().debug_selector(move || format!("filter-list-{index}")).child(view.list.clone()))
            })
            .collect();
        self.filter_row("filter-metadata-row", cx).items_start().gap(px(t.spacing.small)).children(columns).when(count < MAX_COLUMNS, |e| {
            e.child(
                div().flex_none().debug_selector(|| "filter-column-add".into()).child(
                    Tooltip::new(
                        "Add a column",
                        IconButton::new("Add a column", icon(Icon::Plus, layout::ICON_SMALL, p.text_muted))
                            .id(ui::id("filter-column-add"))
                            .variant(IconVariant::Ghost)
                            .size(IconSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| this.add_filter_column(cx))),
                    )
                    .id(ui::id("filter-column-add-tip")),
                ),
            )
        })
    }
}
