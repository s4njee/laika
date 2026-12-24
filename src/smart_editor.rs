//! The smart collection editor (L33): the dialog that names a smart collection and builds
//! its rules.
//!
//! What a rule is and which photos meet it is [`crate::smart`]. This is the dialog: a name,
//! whether every rule or any one has to hold, and a row for each rule with its field, its
//! operator and whatever value the two of them call for. Under the rows it says how many of
//! the catalog's photos match as the rules stand, so a rule can be tried before it is saved.
//!
//! The rows are held twice: as a [`Draft`] (plain rules, which is where every decision about
//! them is made and tested) and as the mkit controls that show it.

use chrono::NaiveDate;
use gpui_pre::{
    App, AppContext, Context, Entity, Focusable, FocusHandle, IntoElement, KeyDownEvent, Render, ScrollHandle,
    Subscription, WeakEntity, Window, div, prelude::*, px,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::dialog::{Dialog, OpenChanged};
use mkit::form_layout::{FormLayout, FormRow};
use mkit::icon_button::{IconButton, Size as IconSize, Variant as IconVariant};
use mkit::select::{self, OptionItem, Select};
use mkit::text_field::{self, TextField};

use crate::app::Laika;
use crate::assets::Icon;
use crate::catalog::{Photo, Source};
use crate::smart::{Field, Kind, Op, Rule, Smart};
use crate::ui::{self, icon, layout, palette, theme};

/// What a new smart collection is called until it is given a name.
const NEW_NAME: &str = "Smart collection";
/// The dialog's content, and the three controls of a rule row.
const WIDTH: f32 = 714.0;
const LABEL_WIDTH: f32 = 64.0;
const FIELD_WIDTH: f32 = 170.0;
const OP_WIDTH: f32 = 206.0;
const VALUE_WIDTH: f32 = 212.0;
/// How tall the name, the match and the rules get before they scroll (about seven rules).
const FORM_HEIGHT: f32 = 400.0;
/// Room around the form for the focus rings the scrolling would otherwise cut off.
const RING: f32 = 4.0;

// -------------------------------------------------------------------- the draft

/// What sits beside a rule's field and operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    /// A truth, and "is empty": there is nothing to give.
    None,
    Number,
    /// A date held against a number of days back from now.
    Days,
    Text,
    /// A date held against a day on the calendar, written `YYYY-MM-DD`.
    Day,
    Choice,
}

pub fn value_kind(field: Field, op: Op) -> ValueKind {
    if !op.takes_value() {
        return ValueKind::None;
    }
    match field.kind() {
        Kind::Number => ValueKind::Number,
        Kind::Text => ValueKind::Text,
        Kind::Date if op.takes_days() => ValueKind::Days,
        Kind::Date => ValueKind::Day,
        Kind::Choice => ValueKind::Choice,
        Kind::Truth => ValueKind::None,
    }
}

/// `text` as a number field takes it: digits and the first decimal point.
pub fn number_text(text: &str) -> String {
    let mut point = false;
    text.chars().filter(|c| c.is_ascii_digit() || (*c == '.' && !std::mem::replace(&mut point, true))).collect()
}

/// The number written in `text`, if that is all it is.
fn number(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    text.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// The day written in `text` as `YYYY-MM-DD`.
fn day(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").ok()
}

/// What a date field says under itself while what is typed in it is no day.
pub fn date_problem(text: &str) -> Option<String> {
    day(text).is_none().then(|| "Write the date as YYYY-MM-DD".to_string())
}

fn day_text(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

/// Today, as a rule's value: where "is after", "is before" and "is on" start.
fn today() -> String {
    day_text(chrono::Local::now().date_naive())
}

/// The value a row starts with when its operator begins to ask for another kind of value.
fn starting_value(field: Field, kind: ValueKind, today: &str, label_names: &[String; 5]) -> String {
    match kind {
        ValueKind::None | ValueKind::Text => String::new(),
        ValueKind::Day => today.to_string(),
        // The field's own first rule has the value: a number, a number of days or a choice.
        ValueKind::Number | ValueKind::Days | ValueKind::Choice => field.default_rule(label_names).value,
    }
}

/// What `rule` still needs before it can be saved, in words, or `None` if it is complete.
fn missing(rule: &Rule, label_names: &[String; 5]) -> Option<&'static str> {
    match value_kind(rule.field, rule.op) {
        ValueKind::None => None,
        ValueKind::Number => number(&rule.value).is_none().then_some("a number"),
        ValueKind::Days => number(&rule.value).is_none().then_some("a number of days"),
        ValueKind::Text => rule.value.trim().is_empty().then_some("some text"),
        ValueKind::Day => day(&rule.value).is_none().then_some("a date"),
        // "None" is one of a label's choices, and its value is empty.
        ValueKind::Choice => (!rule.field.choices(label_names).iter().any(|(value, _)| *value == rule.value)).then_some("a choice"),
    }
}

/// `rule` as it is saved: the value tidied (".5" is "0.5", a day is `YYYY-MM-DD`), and no
/// value kept where the operator takes none.
fn stored(rule: &Rule) -> Rule {
    let typed = rule.value.trim().to_string();
    let value = match value_kind(rule.field, rule.op) {
        ValueKind::None => String::new(),
        ValueKind::Number | ValueKind::Days => number(&typed).map_or(typed, |n| n.to_string()),
        ValueKind::Day => day(&typed).map_or(typed, day_text),
        ValueKind::Text => typed,
        ValueKind::Choice => rule.value.clone(),
    };
    Rule { field: rule.field, op: rule.op, value }
}

/// "12 of 240 photos match".
pub fn count_line(matching: usize, total: usize) -> String {
    format!("{matching} of {total} {} {}", if total == 1 { "photo" } else { "photos" }, if matching == 1 { "matches" } else { "match" })
}

/// A smart collection as the editor holds it: the name and the rows, as typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub name: String,
    pub match_all: bool,
    pub rules: Vec<Rule>,
}

impl Draft {
    /// A new smart collection: one rule, the first field's usual one.
    pub fn new(label_names: &[String; 5]) -> Draft {
        Draft { name: NEW_NAME.into(), match_all: true, rules: vec![Field::ALL[0].default_rule(label_names)] }
    }

    /// An existing collection's name and rules. One without rules (they were all ones this
    /// build doesn't know) gets a row to start from.
    pub fn of(name: &str, smart: &Smart, label_names: &[String; 5]) -> Draft {
        let mut draft = Draft { name: name.to_string(), match_all: smart.match_all, rules: smart.rules.clone() };
        if draft.rules.is_empty() {
            draft.add_rule(label_names);
        }
        draft
    }

    /// Another row: the first field no row asks about yet.
    pub fn add_rule(&mut self, label_names: &[String; 5]) {
        let field = Field::ALL.into_iter().find(|field| !self.rules.iter().any(|rule| rule.field == *field)).unwrap_or(Field::ALL[0]);
        self.rules.push(field.default_rule(label_names));
    }

    /// Take a row out. The last one stays: a collection without rules holds nothing.
    pub fn remove_rule(&mut self, index: usize) -> bool {
        if self.rules.len() < 2 || index >= self.rules.len() {
            return false;
        }
        self.rules.remove(index);
        true
    }

    /// Another field for a row: its operator and value start over as that field's usual rule.
    pub fn set_field(&mut self, index: usize, field: Field, label_names: &[String; 5]) {
        if let Some(rule) = self.rules.get_mut(index).filter(|rule| rule.field != field) {
            *rule = field.default_rule(label_names);
        }
    }

    /// Another operator for a row. The value stays when the new one takes the same kind of
    /// value ("is at least" to "is at most"), and starts over when it doesn't ("is in the
    /// last" days to "is after" a day, which starts at `today`).
    pub fn set_op(&mut self, index: usize, op: Op, today: &str, label_names: &[String; 5]) {
        let Some(rule) = self.rules.get_mut(index).filter(|rule| rule.field.ops().contains(&op)) else { return };
        let (was, now) = (value_kind(rule.field, rule.op), value_kind(rule.field, op));
        if was != now {
            rule.value = starting_value(rule.field, now, today, label_names);
        }
        rule.op = op;
    }

    pub fn set_value(&mut self, index: usize, value: String) {
        if let Some(rule) = self.rules.get_mut(index) {
            rule.value = value;
        }
    }

    /// The rules as they are saved.
    pub fn smart(&self) -> Smart {
        Smart { match_all: self.match_all, rules: self.rules.iter().map(stored).collect() }
    }

    /// Why this can't be saved yet, or `None` when it can: it needs a name, and every rule
    /// that takes a value needs one that reads as what it is.
    pub fn problem(&self, label_names: &[String; 5]) -> Option<String> {
        if self.name.trim().is_empty() {
            return Some("Give the collection a name".into());
        }
        self.rules.iter().enumerate().find_map(|(index, rule)| {
            let what = missing(rule, label_names)?;
            Some(if self.rules.len() == 1 { format!("The rule needs {what}") } else { format!("Rule {} needs {what}", index + 1) })
        })
    }

    /// How many of `photos` the rules hold for at the time `now`.
    pub fn matching(&self, photos: &[Photo], now: i64, label_names: &[String; 5]) -> usize {
        let smart = self.smart();
        photos.iter().filter(|photo| smart.matches(photo, now, label_names)).count()
    }
}

// -------------------------------------------------------------------- the controls

/// What the dialog was opened for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    /// A new collection, inside this set if there is one.
    New { parent: Option<String> },
    /// The collection with this id.
    Edit(String),
}

/// The control beside a row's operator.
enum ValueControl {
    None,
    Text(Entity<TextField>),
    Choice(Entity<Select>),
}

/// The controls of one rule. `key` stays with the row as others come and go, so what its
/// controls report always finds it.
struct Row {
    key: usize,
    field: Entity<Select>,
    op: Entity<Select>,
    value: ValueControl,
    _field_subscription: Subscription,
    _op_subscription: Subscription,
    _value_subscription: Option<Subscription>,
}

/// The dialog's content.
pub struct SmartEditor {
    app: WeakEntity<Laika>,
    target: Target,
    draft: Draft,
    label_names: [String; 5],
    name: Entity<TextField>,
    matching: Entity<Select>,
    /// One for each of the draft's rules, in the same order.
    rows: Vec<Row>,
    next_key: usize,
    /// Where the name, the match and the rules are scrolled to, once there are many rules.
    scroll: ScrollHandle,
    /// The name field takes the focus when the dialog is first drawn.
    focus_name: bool,
    /// A menu that was open when the dialog thought it was being closed takes the focus back.
    refocus_menu: bool,
    _subscriptions: [Subscription; 2],
}

fn options(items: impl IntoIterator<Item = (String, String)>) -> Vec<OptionItem> {
    items.into_iter().map(|(id, label)| OptionItem::new(id, label)).collect()
}

fn field_select(key: usize, rule: &Rule, cx: &mut Context<SmartEditor>) -> (Entity<Select>, Subscription) {
    let items = options(Field::ALL.iter().map(|field| (field.id().to_string(), field.label().to_string())));
    let value = rule.field.id().to_string();
    let select = cx.new(|_| Select::new("Field", items, Some(value)));
    let subscription = cx.subscribe(&select, move |editor, _, e: &select::ValueChanged, cx| {
        if let Some(field) = e.0.as_deref().and_then(Field::from_id) {
            editor.field_chosen(key, field, cx);
        }
    });
    (select, subscription)
}

/// The operators of the rule's field. A select can't be given other options, so a row gets a
/// new one when its field changes.
fn op_select(key: usize, rule: &Rule, cx: &mut Context<SmartEditor>) -> (Entity<Select>, Subscription) {
    let kind = rule.field.kind();
    let items = options(rule.field.ops().iter().map(|op| (op.id().to_string(), op.label(kind).to_string())));
    let value = rule.op.id().to_string();
    let select = cx.new(|_| Select::new("Operator", items, Some(value)));
    let subscription = cx.subscribe(&select, move |editor, _, e: &select::ValueChanged, cx| {
        if let Some(op) = e.0.as_deref().and_then(Op::from_id) {
            editor.op_chosen(key, op, cx);
        }
    });
    (select, subscription)
}

/// The control the rule's field and operator call for, showing the rule's value.
fn value_control(key: usize, rule: &Rule, label_names: &[String; 5], cx: &mut Context<SmartEditor>) -> (ValueControl, Option<Subscription>) {
    let kind = value_kind(rule.field, rule.op);
    match kind {
        ValueKind::None => (ValueControl::None, None),
        ValueKind::Number | ValueKind::Days | ValueKind::Text | ValueKind::Day => {
            let placeholder = match kind {
                ValueKind::Number => "Number",
                ValueKind::Days => "Days",
                ValueKind::Day => "YYYY-MM-DD",
                ValueKind::Text if rule.field == Field::WithinLocation => "20 km of Lisbon",
                _ => "Text",
            };
            let (label, value) = (format!("{} value", rule.field.label()), rule.value.clone());
            let field = cx.new(|cx| {
                let mut field = TextField::new(cx).with_label(label).with_placeholder(placeholder);
                if kind == ValueKind::Day {
                    field.set_validation_message(date_problem(&value));
                }
                field.set_value(value, cx);
                field
            });
            let subscription = cx.subscribe(&field, move |editor, field, e: &text_field::InputChanged, cx| {
                let mut text = e.0.clone();
                match kind {
                    // A number field keeps only what a number is written with.
                    ValueKind::Number | ValueKind::Days if number_text(&text) != text => {
                        text = number_text(&text);
                        let kept = text.clone();
                        field.update(cx, |field, cx| field.set_value(kept, cx));
                    }
                    // A date is typed: one that doesn't read as a day is marked as it stands.
                    ValueKind::Day => {
                        let problem = date_problem(&text);
                        field.update(cx, |field, cx| {
                            field.set_validation_message(problem);
                            cx.notify();
                        });
                    }
                    _ => {}
                }
                editor.value_given(key, text, cx);
            });
            (ValueControl::Text(field), Some(subscription))
        }
        ValueKind::Choice => {
            let choices = rule.field.choices(label_names);
            // A value that is no longer one of the choices (a label since renamed) shows as
            // nothing chosen.
            let value = choices.iter().any(|(value, _)| *value == rule.value).then(|| rule.value.clone());
            let label = rule.field.label().to_string();
            let select = cx.new(|_| Select::new(label, options(choices), value));
            let subscription = cx.subscribe(&select, move |editor, _, e: &select::ValueChanged, cx| {
                if let Some(value) = e.0.clone() {
                    editor.value_given(key, value, cx);
                }
            });
            (ValueControl::Choice(select), Some(subscription))
        }
    }
}

impl SmartEditor {
    fn new(app: WeakEntity<Laika>, target: Target, draft: Draft, label_names: [String; 5], cx: &mut Context<Self>) -> Self {
        let typed = draft.name.clone();
        let name = cx.new(|cx| {
            let mut field = TextField::new(cx).with_label("Collection name").with_placeholder("Collection name");
            field.set_value(typed, cx);
            // Typing replaces the name it starts with.
            field.select_all();
            field
        });
        let all = if draft.match_all { "all" } else { "any" };
        let matching = cx.new(|_| {
            let items = options([("all", "all of the following rules"), ("any", "any of the following rules")].map(|(id, label)| (id.to_string(), label.to_string())));
            Select::new("Match", items, Some(all.to_string()))
        });
        let subscriptions = [
            cx.subscribe(&name, |editor, _, e: &text_field::InputChanged, cx| {
                editor.draft.name = e.0.clone();
                cx.notify();
            }),
            cx.subscribe(&matching, |editor, _, e: &select::ValueChanged, cx| {
                editor.draft.match_all = e.0.as_deref() != Some("any");
                cx.notify();
            }),
        ];
        let mut editor = SmartEditor {
            app,
            target,
            draft,
            label_names,
            name,
            matching,
            rows: Vec::new(),
            next_key: 0,
            scroll: ScrollHandle::new(),
            focus_name: true,
            refocus_menu: false,
            _subscriptions: subscriptions,
        };
        for index in 0..editor.draft.rules.len() {
            let row = editor.row(index, cx);
            editor.rows.push(row);
        }
        editor
    }

    /// The controls for the draft's rule `index`.
    fn row(&mut self, index: usize, cx: &mut Context<Self>) -> Row {
        let key = self.next_key;
        self.next_key += 1;
        let rule = &self.draft.rules[index];
        let (field, field_subscription) = field_select(key, rule, cx);
        let (op, op_subscription) = op_select(key, rule, cx);
        let (value, value_subscription) = value_control(key, rule, &self.label_names, cx);
        Row { key, field, op, value, _field_subscription: field_subscription, _op_subscription: op_subscription, _value_subscription: value_subscription }
    }

    fn index(&self, key: usize) -> Option<usize> {
        self.rows.iter().position(|row| row.key == key)
    }

    fn field_chosen(&mut self, key: usize, field: Field, cx: &mut Context<Self>) {
        let Some(index) = self.index(key) else { return };
        if self.draft.rules[index].field == field {
            return;
        }
        self.draft.set_field(index, field, &self.label_names);
        let rule = self.draft.rules[index].clone();
        let (op, op_subscription) = op_select(key, &rule, cx);
        let (value, value_subscription) = value_control(key, &rule, &self.label_names, cx);
        let row = &mut self.rows[index];
        (row.op, row._op_subscription) = (op, op_subscription);
        (row.value, row._value_subscription) = (value, value_subscription);
        cx.notify();
    }

    fn op_chosen(&mut self, key: usize, op: Op, cx: &mut Context<Self>) {
        let Some(index) = self.index(key) else { return };
        let before = self.draft.rules[index].clone();
        self.draft.set_op(index, op, &today(), &self.label_names);
        let rule = self.draft.rules[index].clone();
        // The control stays, with what was typed in it, while the value is of the same kind.
        if value_kind(before.field, before.op) != value_kind(rule.field, rule.op) {
            let (value, value_subscription) = value_control(key, &rule, &self.label_names, cx);
            let row = &mut self.rows[index];
            (row.value, row._value_subscription) = (value, value_subscription);
        }
        cx.notify();
    }

    fn value_given(&mut self, key: usize, value: String, cx: &mut Context<Self>) {
        let Some(index) = self.index(key) else { return };
        self.draft.set_value(index, value);
        cx.notify();
    }

    fn add_rule(&mut self, cx: &mut Context<Self>) {
        self.draft.add_rule(&self.label_names);
        let row = self.row(self.draft.rules.len() - 1, cx);
        self.rows.push(row);
        // The new row is the last, with the button that added it under it.
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn remove_rule(&mut self, key: usize, cx: &mut Context<Self>) {
        let Some(index) = self.index(key) else { return };
        if self.draft.remove_rule(index) {
            self.rows.remove(index);
            cx.notify();
        }
    }

    /// The name and rules as they stand.
    #[cfg(test)]
    pub fn draft(&self) -> &Draft {
        &self.draft
    }

    /// How many of the catalog's photos match right now, and how many there are.
    pub fn matching(&self, cx: &App) -> (usize, usize) {
        let Some(app) = self.app.upgrade() else { return (0, 0) };
        let photos = app.read(cx).catalog.photos();
        (self.draft.matching(photos, chrono::Utc::now().timestamp(), &self.label_names), photos.len())
    }

    /// The focus of the select whose list is open, if one is.
    fn open_menu(&self, cx: &App) -> Option<FocusHandle> {
        let open = |select: &Entity<Select>| select.read(cx).is_open().then(|| select.read(cx).focus_handle(cx));
        open(&self.matching).or_else(|| {
            self.rows.iter().find_map(|row| {
                open(&row.field).or_else(|| open(&row.op)).or_else(|| match &row.value {
                    ValueControl::Choice(select) => open(select),
                    _ => None,
                })
            })
        })
    }

    /// A menu of the dialog's is open: a press on it is not a press outside the dialog,
    /// however far past the dialog's edge the menu hangs.
    fn has_open_menu(&self, cx: &App) -> bool {
        self.open_menu(cx).is_some()
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.problem(&self.label_names).is_some() {
            return;
        }
        let (target, name, smart) = (self.target.clone(), self.draft.name.trim().to_string(), self.draft.smart());
        self.app.update(cx, |app, cx| {
            app.finish_smart_editor(target, &name, smart, cx);
            window.focus(&app.focus, cx);
        }).ok();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| app.close_smart_editor(cx)).ok();
    }

    /// Escape reached a select, which keeps it to itself. With its list open it closes the
    /// list; with none open it means what it means in the rest of the dialog.
    fn escape(&mut self, cx: &mut Context<Self>) {
        if !self.has_open_menu(cx) {
            self.cancel(cx);
        }
    }
}

impl Render for SmartEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_name) {
            self.name.read(cx).focus_handle(cx).focus(window, cx);
        }
        if std::mem::take(&mut self.refocus_menu)
            && let Some(focus) = self.open_menu(cx)
        {
            focus.focus(window, cx);
        }
        let p = palette(cx);
        let t = theme(cx);
        let problem = self.draft.problem(&self.label_names);
        let (matching, total) = self.matching(cx);
        let only = self.rows.len() == 1;

        let mut form = FormLayout::new()
            .id(ui::id("smart-editor-form"))
            .compact(true)
            .label_width(LABEL_WIDTH)
            .row(FormRow::new("Name", div().debug_selector(|| "smart-name".into()).child(self.name.clone())))
            .row(FormRow::new(
                "Match",
                div().w(px(FIELD_WIDTH + t.spacing.small + OP_WIDTH)).debug_selector(|| "smart-match".into()).child(self.matching.clone()),
            ));
        for (i, row) in self.rows.iter().enumerate() {
            let key = row.key;
            let value = match &row.value {
                ValueControl::None => None,
                ValueControl::Text(field) => Some(field.clone().into_any_element()),
                ValueControl::Choice(select) => Some(select.clone().into_any_element()),
            };
            let controls = div()
                .flex()
                .items_start()
                .gap(px(t.spacing.small))
                .debug_selector(move || format!("smart-rule-{i}"))
                .child(div().w(px(FIELD_WIDTH)).flex_none().debug_selector(move || format!("smart-rule-{i}-field")).child(row.field.clone()))
                .child(div().w(px(OP_WIDTH)).flex_none().debug_selector(move || format!("smart-rule-{i}-op")).child(row.op.clone()))
                .child(div().w(px(VALUE_WIDTH)).flex_none().debug_selector(move || format!("smart-rule-{i}-value")).children(value))
                .child(
                    div().flex_none().debug_selector(move || format!("smart-rule-{i}-remove")).child(
                        IconButton::new("Remove this rule", icon(Icon::X, layout::ICON_SMALL, if only { p.disabled } else { p.text_muted }))
                            .id(ui::id(&format!("smart-rule-remove-{key}")))
                            .variant(IconVariant::Ghost)
                            .size(IconSize::Default)
                            .disabled(only)
                            .on_click(cx.listener(move |editor, _, _, cx| editor.remove_rule(key, cx))),
                    ),
                );
            form = form.row(FormRow::new(if i == 0 { "Rules" } else { "" }, controls));
        }
        form = form.row(FormRow::new(
            "",
            // The button keeps its own width at the start of the row.
            div().flex().child(
                div().debug_selector(|| "smart-add-rule".into()).child(
                    Button::new("Add rule")
                        .id(ui::id("smart-add-rule"))
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Small)
                        .leading(icon(Icon::Plus, layout::ICON_SMALL, p.text))
                        .on_click(cx.listener(|editor, _, _, cx| editor.add_rule(cx))),
                ),
            ),
        ));

        div()
            .w(px(WIDTH))
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            .text_color(p.text)
            .text_size(px(t.typography.body))
            .debug_selector(|| "smart-editor".into())
            .on_key_down(cx.listener(|editor, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "enter" {
                    // Enter is the dialog's, whether or not there is anything to save yet.
                    cx.stop_propagation();
                    editor.confirm(window, cx);
                }
            }))
            .capture_action(cx.listener(|editor, _: &select::Close, _, cx| editor.escape(cx)))
            .child(div().id("smart-editor-rules").max_h(px(FORM_HEIGHT)).overflow_y_scroll().track_scroll(&self.scroll).p(px(RING)).child(form))
            .child(
                div()
                    .px(px(RING))
                    .flex()
                    .flex_col()
                    .gap(px(t.spacing.xsmall))
                    .child(div().debug_selector(|| "smart-count".into()).child(count_line(matching, total)))
                    .child(div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(self.draft.smart().describe())),
            )
            .child(
                div()
                    .px(px(RING))
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.small))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(t.typography.caption))
                            .text_color(p.text_muted)
                            .child(problem.clone().unwrap_or_default()),
                    )
                    .child(
                        div().debug_selector(|| "smart-cancel".into()).child(
                            Button::new("Cancel")
                                .id(ui::id("smart-cancel"))
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|editor, _, _, cx| editor.cancel(cx))),
                        ),
                    )
                    .child(
                        div().debug_selector(|| "smart-save".into()).child(
                            Button::new(if matches!(self.target, Target::New { .. }) { "Create" } else { "Save" })
                                .id(ui::id("smart-save"))
                                .variant(ButtonVariant::Default)
                                .size(ButtonSize::Small)
                                .disabled(problem.is_some())
                                .on_click(cx.listener(|editor, _, window, cx| editor.confirm(window, cx))),
                        ),
                    ),
            )
    }
}

// -------------------------------------------------------------------- the app's side

impl Laika {
    /// Open the editor for a new smart collection inside the set `parent` (top level for None).
    pub fn new_smart_collection(&mut self, parent: Option<String>, cx: &mut Context<Self>) {
        let draft = Draft::new(&self.catalog.label_names);
        self.open_smart_editor(Target::New { parent }, draft, cx);
    }

    /// Open the editor on an existing smart collection's name and rules.
    pub fn edit_smart_collection(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(collection) = self.catalog.collection(id) else { return };
        let Some(smart) = &collection.smart else { return };
        let draft = Draft::of(&collection.name, smart, &self.catalog.label_names);
        self.open_smart_editor(Target::Edit(id.to_string()), draft, cx);
    }

    fn open_smart_editor(&mut self, target: Target, draft: Draft, cx: &mut Context<Self>) {
        if self.smart_editor.is_some() {
            return;
        }
        let title = if matches!(target, Target::New { .. }) { "New smart collection" } else { "Edit smart collection" };
        let app = cx.entity().downgrade();
        let label_names = self.catalog.label_names.clone();
        let editor = cx.new(|cx| SmartEditor::new(app, target, draft, label_names, cx));
        let focus = self.focus.clone();
        let content = editor.clone();
        // No fixed focus stops: the rows come and go, so Tab walks whatever is in the dialog.
        let dialog = cx.new(|_| Dialog::with_content(title, move || content.clone()).return_focus_to(&focus));
        let subscription = cx.subscribe(&dialog, |this, dialog, e: &OpenChanged, cx| {
            if e.0 {
                return;
            }
            // The dialog closes itself on a press outside its own box, and a select's list can
            // hang past that box. A press that left a list open was on the list, not outside:
            // the dialog stays, and the select has the focus again.
            let menu = this.smart_editor.as_ref().map(|(_, editor, _)| editor.clone()).filter(|editor| editor.read(cx).has_open_menu(cx));
            if let Some(editor) = menu {
                dialog.update(cx, |dialog, cx| dialog.set_open(true, cx));
                editor.update(cx, |editor, cx| {
                    editor.refocus_menu = true;
                    cx.notify();
                });
                return;
            }
            this.smart_editor = None;
            cx.notify();
        });
        self.smart_editor = Some((dialog, editor, subscription));
        cx.notify();
    }

    pub fn close_smart_editor(&mut self, cx: &mut Context<Self>) {
        self.smart_editor = None;
        cx.notify();
    }

    /// The editor was confirmed: make the collection or change it, write the catalog and show
    /// what the rules hold.
    fn finish_smart_editor(&mut self, target: Target, name: &str, smart: Smart, cx: &mut Context<Self>) {
        self.close_smart_editor(cx);
        let before = self.catalog_before();
        match target {
            Target::New { parent } => {
                let id = self.catalog.create_collection(name, parent.as_deref(), false, Some(smart));
                // Made inside a folded set, it would be out of sight.
                if let Some(parent) = &parent {
                    self.collections_panel.collapsed.remove(parent);
                }
                let made = self.catalog.collection(&id).map(|c| c.name.clone()).unwrap_or_default();
                self.record_catalog(before, "create smart collection");
                self.catalog_dirty = true;
                self.save_now(cx);
                self.set_source(Source::Collection(id), cx);
                self.show_notice(format!("Created the smart collection “{made}”"), cx);
            }
            Target::Edit(id) => {
                // It may have been deleted while the dialog was open.
                self.catalog.invalidate_queries();
                let Some(collection) = self.catalog.collections.iter_mut().find(|c| c.id == id) else { return };
                let renamed = collection.name != name;
                collection.smart = Some(smart);
                if renamed {
                    self.catalog.rename_collection(&id, name);
                }
                let saved = self.catalog.collection(&id).map(|c| c.name.clone()).unwrap_or_default();
                self.record_catalog(before, "edit smart collection");
                self.catalog_dirty = true;
                self.save_now(cx);
                self.show_notice(format!("Saved the smart collection “{saved}”"), cx);
                // The collection showing (this one, or a set it is in) may hold other photos
                // now: the selection follows, and so do the views laid out from what was shown.
                if matches!(self.source, Source::Collection(_)) {
                    self.set_source(self.source.clone(), cx);
                    self.gallery = None;
                    self.timeline = None;
                }
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Catalog, default_label_names};

    const TODAY: &str = "2026-10-05";

    fn rule(field: Field, op: Op, value: &str) -> Rule {
        Rule { field, op, value: value.into() }
    }

    #[test]
    fn a_new_draft_has_a_name_and_one_rule_and_can_be_saved() {
        let names = default_label_names();
        let draft = Draft::new(&names);
        assert_eq!(draft.name, "Smart collection");
        assert!(draft.match_all);
        assert_eq!(draft.rules, [rule(Field::Rating, Op::AtLeast, "3")]);
        assert_eq!(draft.problem(&names), None);
        assert_eq!(draft.smart().describe(), "Rating is at least 3");
    }

    /// The backlog's example, built the way the dialog builds it: a row's field chosen, a row
    /// added.
    #[test]
    fn the_rows_become_the_collection_s_rules() {
        let names = default_label_names();
        let mut draft = Draft::new(&names);
        draft.set_field(0, Field::EditDate, &names);
        draft.add_rule(&names);
        assert_eq!(draft.rules, [rule(Field::EditDate, Op::InLast, "7"), rule(Field::Rating, Op::AtLeast, "3")], "the added row is the first field not asked about yet");
        let smart = draft.smart();
        assert_eq!(smart, Smart { match_all: true, rules: draft.rules.clone() });
        assert_eq!(smart.describe(), "Edit date is in the last 7 days and Rating is at least 3");
        draft.match_all = false;
        assert_eq!(draft.smart().describe(), "Edit date is in the last 7 days or Rating is at least 3");
    }

    #[test]
    fn another_field_starts_the_row_over() {
        let names = default_label_names();
        let mut draft = Draft { name: "x".into(), match_all: true, rules: vec![rule(Field::Rating, Op::AtMost, "1")] };
        draft.set_field(0, Field::Keywords, &names);
        assert_eq!(draft.rules[0], rule(Field::Keywords, Op::Contains, ""));
        draft.set_value(0, "aurora".into());
        draft.set_field(0, Field::Label, &names);
        assert_eq!(draft.rules[0], rule(Field::Label, Op::Is, &names[0]), "a choice starts at its first");
        draft.set_field(0, Field::HasEdits, &names);
        assert_eq!(draft.rules[0], rule(Field::HasEdits, Op::IsTrue, ""));
        // Choosing the field a row already has changes nothing.
        let mut same = Draft { name: "x".into(), match_all: true, rules: vec![rule(Field::Rating, Op::Is, "5")] };
        same.set_field(0, Field::Rating, &names);
        assert_eq!(same.rules[0], rule(Field::Rating, Op::Is, "5"));
        // Every field's first rule is one that can be saved, but for text, which is typed.
        for field in Field::ALL {
            let first = field.default_rule(&names);
            assert_eq!(missing(&first, &names).is_some(), field.kind() == Kind::Text, "{field:?}");
        }
    }

    #[test]
    fn another_operator_keeps_a_value_of_the_same_kind() {
        let names = default_label_names();
        let mut draft = Draft { name: "x".into(), match_all: true, rules: vec![rule(Field::Iso, Op::AtLeast, "1600"), rule(Field::CaptureDate, Op::InLast, "30"), rule(Field::Title, Op::Contains, "dawn"), rule(Field::Flag, Op::Is, "rejected")] };
        draft.set_op(0, Op::AtMost, TODAY, &names);
        assert_eq!(draft.rules[0], rule(Field::Iso, Op::AtMost, "1600"));
        // Days stay days; a day on the calendar is another kind of value and starts at today.
        draft.set_op(1, Op::NotInLast, TODAY, &names);
        assert_eq!(draft.rules[1], rule(Field::CaptureDate, Op::NotInLast, "30"));
        draft.set_op(1, Op::After, TODAY, &names);
        assert_eq!(draft.rules[1], rule(Field::CaptureDate, Op::After, TODAY));
        draft.set_value(1, "2026-01-31".into());
        draft.set_op(1, Op::Before, TODAY, &names);
        assert_eq!(draft.rules[1], rule(Field::CaptureDate, Op::Before, "2026-01-31"));
        draft.set_op(1, Op::InLast, TODAY, &names);
        assert_eq!(draft.rules[1], rule(Field::CaptureDate, Op::InLast, "7"), "back to days: the field's usual number");
        // Text stays while text is asked for, and goes when nothing is.
        draft.set_op(2, Op::StartsWith, TODAY, &names);
        assert_eq!(draft.rules[2], rule(Field::Title, Op::StartsWith, "dawn"));
        draft.set_op(2, Op::IsEmpty, TODAY, &names);
        assert_eq!(draft.rules[2], rule(Field::Title, Op::IsEmpty, ""));
        draft.set_op(2, Op::Is, TODAY, &names);
        assert_eq!(draft.rules[2], rule(Field::Title, Op::Is, ""));
        draft.set_op(3, Op::IsNot, TODAY, &names);
        assert_eq!(draft.rules[3], rule(Field::Flag, Op::IsNot, "rejected"));
        // An operator the field can't do is not taken.
        draft.set_op(3, Op::Contains, TODAY, &names);
        assert_eq!(draft.rules[3], rule(Field::Flag, Op::IsNot, "rejected"));
    }

    #[test]
    fn it_can_be_saved_with_a_name_and_every_value_given() {
        let names = default_label_names();
        let mut draft = Draft::new(&names);
        draft.name = "   ".into();
        assert_eq!(draft.problem(&names).as_deref(), Some("Give the collection a name"));
        draft.name = "Keepers".into();
        assert_eq!(draft.problem(&names), None);
        draft.set_value(0, String::new());
        assert_eq!(draft.problem(&names).as_deref(), Some("The rule needs a number"));
        draft.set_value(0, ".".into());
        assert!(draft.problem(&names).is_some(), "a point alone is no number");
        draft.set_value(0, "4".into());
        draft.rules.push(rule(Field::Keywords, Op::Contains, "  "));
        assert_eq!(draft.problem(&names).as_deref(), Some("Rule 2 needs some text"));
        draft.rules[1] = rule(Field::Keywords, Op::IsNotEmpty, "");
        assert_eq!(draft.problem(&names), None, "nothing to give for \"isn't empty\"");
        draft.rules[1] = rule(Field::EditDate, Op::InLast, "");
        assert_eq!(draft.problem(&names).as_deref(), Some("Rule 2 needs a number of days"));
        draft.rules[1] = rule(Field::EditDate, Op::After, "next week");
        assert_eq!(draft.problem(&names).as_deref(), Some("Rule 2 needs a date"));
        draft.rules[1] = rule(Field::EditDate, Op::After, "2026-02-30");
        assert!(draft.problem(&names).is_some(), "no such day");
        draft.rules[1] = rule(Field::EditDate, Op::After, "2026-02-28");
        assert_eq!(draft.problem(&names), None);
        draft.rules[1] = rule(Field::Label, Op::Is, "Teal");
        assert_eq!(draft.problem(&names).as_deref(), Some("Rule 2 needs a choice"));
        draft.rules[1] = rule(Field::Label, Op::Is, "");
        assert_eq!(draft.problem(&names), None, "no label is one of the choices");
        draft.rules[1] = rule(Field::IsCopy, Op::IsFalse, "");
        assert_eq!(draft.problem(&names), None);
    }

    #[test]
    fn values_are_tidied_when_saved() {
        let draft = Draft {
            name: "x".into(),
            match_all: true,
            rules: vec![
                rule(Field::Aperture, Op::AtMost, ".5"),
                rule(Field::Rating, Op::Is, "4."),
                rule(Field::CaptureDate, Op::NotInLast, " 14 "),
                rule(Field::CaptureDate, Op::Before, " 2026-3-9 "),
                rule(Field::Camera, Op::StartsWith, "  Sony "),
                rule(Field::Lens, Op::IsEmpty, "left over"),
                rule(Field::HasEdits, Op::IsTrue, "left over"),
                rule(Field::Label, Op::IsNot, ""),
            ],
        };
        let values: Vec<String> = draft.smart().rules.into_iter().map(|r| r.value).collect();
        assert_eq!(values, ["0.5", "4", "14", "2026-03-09", "Sony", "", "", ""]);
        // What was typed is not touched: the rows show it as it is.
        assert_eq!(draft.rules[0].value, ".5");
    }

    #[test]
    fn a_number_field_takes_digits_and_one_point() {
        assert_eq!(number_text("5.6"), "5.6");
        assert_eq!(number_text("ƒ/5.6 or so"), "5.6");
        assert_eq!(number_text("1.2.3"), "1.23");
        assert_eq!(number_text("-7 days"), "7");
        assert_eq!(number_text("abc"), "");
        assert_eq!(number("12"), Some(12.0));
        assert_eq!(number("12a"), None);
        assert_eq!(number(""), None);
        // A date field takes anything and says when it is no day.
        assert_eq!(date_problem("2026-10-05"), None);
        assert_eq!(date_problem(" 2026-1-5 "), None);
        for bad in ["", "tomorrow", "2026-13-01", "05/10/2026"] {
            assert_eq!(date_problem(bad).as_deref(), Some("Write the date as YYYY-MM-DD"), "{bad:?}");
        }
    }

    #[test]
    fn rows_are_added_and_removed_but_never_the_last() {
        let names = default_label_names();
        let mut draft = Draft::new(&names);
        assert!(!draft.remove_rule(0), "the only rule stays");
        draft.add_rule(&names);
        draft.add_rule(&names);
        let fields: Vec<Field> = draft.rules.iter().map(|r| r.field).collect();
        assert_eq!(fields, [Field::Rating, Field::Flag, Field::Label], "each added row asks about something new");
        assert!(!draft.remove_rule(3));
        assert!(draft.remove_rule(0));
        assert_eq!(draft.rules.len(), 2);
        draft.add_rule(&names);
        assert_eq!(draft.rules[2].field, Field::Rating, "a field let go of is free again");
        // With every field asked about, another row starts at the first.
        let mut full = Draft { name: "x".into(), match_all: true, rules: Field::ALL.iter().map(|f| f.default_rule(&names)).collect() };
        full.add_rule(&names);
        assert_eq!(full.rules.last().map(|r| r.field), Some(Field::Rating));
    }

    #[test]
    fn the_count_is_the_photos_the_rules_hold_for() {
        let names = default_label_names();
        let catalog = Catalog::sample();
        let now = chrono::Utc::now().timestamp();
        let mut draft = Draft::new(&names);
        let three_up = catalog.photos().iter().filter(|p| p.rating >= 3).count();
        assert!(three_up > 0 && three_up < catalog.photos().len());
        assert_eq!(draft.matching(catalog.photos(), now, &names), three_up);
        draft.add_rule(&names);
        draft.set_value(1, "rejected".into());
        let neither = catalog.photos().iter().filter(|p| p.rating >= 3 && p.flag == crate::catalog::Flag::Rejected).count();
        assert_eq!(draft.matching(catalog.photos(), now, &names), neither);
        draft.match_all = false;
        let either = catalog.photos().iter().filter(|p| p.rating >= 3 || p.flag == crate::catalog::Flag::Rejected).count();
        assert_eq!(draft.matching(catalog.photos(), now, &names), either);
        assert_eq!(count_line(12, 240), "12 of 240 photos match");
        assert_eq!(count_line(1, 240), "1 of 240 photos matches");
        assert_eq!(count_line(0, 1), "0 of 1 photo match");
    }

    #[test]
    fn an_existing_collection_opens_as_it_is() {
        let names = default_label_names();
        let smart = Smart { match_all: false, rules: vec![rule(Field::Keywords, Op::Contains, "aurora"), rule(Field::CaptureDate, Op::After, "2026-01-01")] };
        let draft = Draft::of("Northern lights", &smart, &names);
        assert_eq!((draft.name.as_str(), draft.match_all), ("Northern lights", false));
        assert_eq!(draft.smart(), smart, "saved untouched, it is the same collection");
        // One whose rules were all dropped still has a row to start from.
        let empty = Draft::of("Old", &Smart { match_all: true, rules: Vec::new() }, &names);
        assert_eq!(empty.rules, [rule(Field::Rating, Op::AtLeast, "3")]);
        // What each pair of field and operator shows beside it.
        assert_eq!(value_kind(Field::Rating, Op::AtLeast), ValueKind::Number);
        assert_eq!(value_kind(Field::EditDate, Op::InLast), ValueKind::Days);
        assert_eq!(value_kind(Field::EditDate, Op::Is), ValueKind::Day);
        assert_eq!(value_kind(Field::Title, Op::EndsWith), ValueKind::Text);
        assert_eq!(value_kind(Field::Title, Op::IsNotEmpty), ValueKind::None);
        assert_eq!(value_kind(Field::Flag, Op::IsNot), ValueKind::Choice);
        assert_eq!(value_kind(Field::IsCopy, Op::IsTrue), ValueKind::None);
    }
}
