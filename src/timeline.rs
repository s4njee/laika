//! Timeline: the Library grouped by capture day, newest first, with a date scrubber on the right
//! that marks years and months, follows the scroll position, and jumps when clicked or dragged.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_pre::{
    AnyElement, Bounds, Context, CursorStyle, FontWeight, IntoElement, ListOffset, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, Window, canvas, div, list, prelude::*, px,
    relative,
};
use mkit::empty_state::EmptyState;

use crate::app::Laika;
use crate::assets::Icon;
use crate::catalog::PhotoId;
use crate::host;
use crate::ui::{self, icon, palette, theme};

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const SCRUBBER_WIDTH: f32 = 72.0;

#[derive(Clone, Debug, PartialEq)]
pub enum TimelineItem {
    Header { label: String, count: usize },
    Row { ids: Vec<PhotoId> },
}

pub struct TimelineModel {
    key: u64,
    pub items: Rc<Vec<TimelineItem>>,
    /// The (year, month) each item belongs to; month is 0-based.
    months: Vec<Option<(i32, u8)>>,
    /// The first item of each month, newest first.
    marks: Vec<(usize, i32, u8)>,
    pub item_of: HashMap<PhotoId, usize>,
}

/// "Sep 28, 2026 · 19:00" → "Sep 28, 2026".
fn day_of(captured: &str) -> &str {
    captured.split(" · ").next().unwrap_or(captured)
}

/// "Sep 28, 2026" → (2026, 8).
fn month_of(day: &str) -> Option<(i32, u8)> {
    let month = MONTHS.iter().position(|m| day.starts_with(m))? as u8;
    let year = day.rsplit(' ').next()?.parse().ok()?;
    Some((year, month))
}

/// Group photos (newest first, with their capture strings) into day headers and rows.
pub fn build(photos: &[(PhotoId, &str)], columns: usize) -> (Vec<TimelineItem>, Vec<Option<(i32, u8)>>) {
    let mut items = Vec::new();
    let mut months = Vec::new();
    let mut start = 0;
    while start < photos.len() {
        let day = day_of(photos[start].1);
        let end = start + photos[start..].iter().take_while(|(_, c)| day_of(c) == day).count();
        let month = month_of(day);
        items.push(TimelineItem::Header { label: day.to_string(), count: end - start });
        months.push(month);
        for chunk in photos[start..end].chunks(columns.max(1)) {
            items.push(TimelineItem::Row { ids: chunk.iter().map(|(id, _)| *id).collect() });
            months.push(month);
        }
        start = end;
    }
    (items, months)
}

impl Laika {
    pub fn timeline_columns(&self) -> usize {
        self.columns + 2
    }

    /// The grouped timeline for the visible photos, rebuilt (and the list reset) only when they
    /// or the column count change.
    fn timeline_model(&mut self, visible: &[PhotoId]) -> &TimelineModel {
        let columns = self.timeline_columns();
        let mut key = 0xcbf2_9ce4_8422_2325u64;
        for v in visible.iter().map(|&id| id as u64).chain([columns as u64]) {
            key = (key ^ v).wrapping_mul(0x0100_0000_01b3);
        }
        if self.timeline.as_ref().is_none_or(|m| m.key != key) {
            let photos: Vec<(PhotoId, &str)> =
                visible.iter().map(|&id| (id, self.catalog.photo(id).captured.as_str())).collect();
            let (items, months) = build(&photos, columns);
            let mut item_of = HashMap::new();
            for (ix, item) in items.iter().enumerate() {
                if let TimelineItem::Row { ids } = item {
                    item_of.extend(ids.iter().map(|&id| (id, ix)));
                }
            }
            let mut marks = Vec::new();
            for (ix, month) in months.iter().enumerate() {
                if let Some((year, m)) = *month
                    && marks.last().is_none_or(|&(_, y, mm)| (y, mm) != (year, m))
                {
                    marks.push((ix, year, m));
                }
            }
            self.timeline_list.reset(items.len());
            self.timeline = Some(TimelineModel { key, items: Rc::new(items), months, marks, item_of });
        }
        self.timeline.as_ref().expect("model just built")
    }

    pub fn render_timeline_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let t = theme(cx);
        let visible = self.visible_photos();
        if visible.is_empty() {
            return div()
                .flex_1()
                .p(px(t.spacing.large))
                .child(
                    EmptyState::new("No photos match")
                        .id(ui::id("timeline-empty"))
                        .icon(icon(Icon::Search, 24.0, p.text_muted))
                        .description(if host::FILES {
                            "Try another filter, search or source, or import photos."
                        } else {
                            "Try another filter, search or source."
                        }),
                )
                .into_any_element();
        }
        let columns = self.timeline_columns();
        let items = self.timeline_model(&visible).items.clone();
        // A fresh list has no measured rows to reveal against, so jump straight to the selected
        // photo's day instead.
        if std::mem::take(&mut self.reveal_pending)
            && let Some(&ix) = self.timeline.as_ref().and_then(|t| t.item_of.get(&self.selected))
        {
            let model = self.timeline.as_ref().expect("checked above");
            let header = (0..=ix).rev().find(|&i| matches!(model.items[i], TimelineItem::Header { .. }));
            self.timeline_list.scroll_to(ListOffset { item_ix: header.unwrap_or(ix), offset_in_item: px(0.0) });
        }
        let gap = crate::gallery::GAP;
        // The list measures rows before their width is known, so size tiles explicitly.
        let width = f32::from(window.viewport_size().width)
            - crate::ui::layout::LEFT_PANEL
            - SCRUBBER_WIDTH
            - 2.0 * t.spacing.large;
        let tile = ((width - gap * (columns - 1) as f32) / columns as f32).floor().max(24.0);
        let rows = list(
            self.timeline_list.clone(),
            cx.processor(move |this, ix: usize, _window, cx| match &items[ix] {
                TimelineItem::Header { label, count } => div()
                    .pt(px(if ix == 0 { t.spacing.small } else { t.spacing.xlarge }))
                    .pb(px(t.spacing.small))
                    .flex()
                    .items_baseline()
                    .gap(px(t.spacing.small))
                    .child(
                        div()
                            .text_size(px(t.typography.heading_small))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(t.typography.caption))
                            .text_color(p.text_muted)
                            .child(if *count == 1 { "1 photo".to_string() } else { format!("{count} photos") }),
                    )
                    .into_any_element(),
                TimelineItem::Row { ids } => {
                    let mut tiles: Vec<AnyElement> = ids
                        .iter()
                        .map(|&id| this.photo_tile(id, cx).size(px(tile)).flex_none().into_any_element())
                        .collect();
                    while tiles.len() < columns {
                        tiles.push(div().size(px(tile)).flex_none().into_any_element());
                    }
                    div().flex().gap(px(gap)).pb(px(gap)).children(tiles).into_any_element()
                }
            }),
        )
        .size_full();
        div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .child(div().flex_1().min_w(px(0.0)).px(px(t.spacing.large)).child(rows))
            .child(self.render_scrubber(cx))
            .into_any_element()
    }

    fn render_scrubber(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let model = self.timeline.as_ref().expect("timeline model built before the scrubber");
        let total = model.items.len().max(1) as f32;
        let position = self.timeline_list.logical_scroll_top().item_ix as f32 / total;
        let fraction = |ix: usize| ix as f32 / total;

        // Year labels where they fit; a tick for every month.
        let mut years: Vec<(f32, i32)> = Vec::new();
        for &(ix, year, _) in &model.marks {
            let f = fraction(ix);
            if years.last().is_none_or(|&(_, y)| y != year) && years.last().is_none_or(|&(lf, _)| f - lf >= 0.035) {
                years.push((f, year));
            }
        }
        let ticks: Vec<(f32, bool)> = model
            .marks
            .iter()
            .enumerate()
            .map(|(i, &(ix, year, _))| (fraction(ix), i == 0 || model.marks[i - 1].1 != year))
            .collect();
        let hover_label = self.scrub_hover.and_then(|f| {
            let ix = ((f * total) as usize).min(model.months.len().saturating_sub(1));
            model.months.get(ix).copied().flatten().map(|(y, m)| format!("{} {y}", MONTHS[m as usize]))
        });
        let bounds = self.scrub_bounds.clone();

        div()
            .id("timeline-scrubber")
            .w(px(SCRUBBER_WIDTH))
            .flex_none()
            .relative()
            .my(px(t.spacing.medium))
            .cursor(CursorStyle::PointingHand)
            .child(
                canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().inset_0(),
            )
            // The rail.
            .child(div().absolute().top_0().bottom_0().right(px(t.spacing.large)).w(px(1.0)).bg(p.border))
            .children(ticks.into_iter().map(move |(f, year_start)| {
                div()
                    .absolute()
                    .top(relative(f))
                    .right(px(t.spacing.large - if year_start { 6.0 } else { 3.0 }))
                    .w(px(if year_start { 13.0 } else { 7.0 }))
                    .h(px(1.0))
                    .bg(if year_start { p.text_muted } else { p.border })
            }))
            .children(years.into_iter().map(move |(f, year)| {
                div()
                    .absolute()
                    .top(relative(f))
                    .mt(px(-7.0))
                    .left(px(t.spacing.small))
                    .text_size(px(t.typography.caption))
                    .text_color(p.text_muted)
                    .child(year.to_string())
            }))
            // Where the list is scrolled to.
            .child(
                div()
                    .absolute()
                    .top(relative(position.min(1.0)))
                    .right(px(t.spacing.large - 9.0))
                    .w(px(19.0))
                    .h(px(3.0))
                    .rounded(px(t.radii.pill))
                    .bg(p.text),
            )
            .when_some(self.scrub_hover.zip(hover_label), |e, (f, label)| {
                e.child(
                    div()
                        .absolute()
                        .top(relative(f))
                        .mt(px(-10.0))
                        .left(px(2.0))
                        .right(px(2.0))
                        .h(px(20.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(t.radii.pill))
                        .bg(p.text)
                        .text_color(p.background)
                        .text_size(px(t.typography.caption))
                        .font_weight(FontWeight::MEDIUM)
                        .child(label),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    this.scrubbing = true;
                    if let Some(f) = this.scrub_fraction(e.position) {
                        this.scrub_to(f, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                this.scrub_hover = this.scrub_fraction(e.position);
                if this.scrubbing && e.pressed_button == Some(MouseButton::Left) {
                    if let Some(f) = this.scrub_hover {
                        this.scrub_to(f, cx);
                    }
                } else {
                    this.scrubbing = false;
                }
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.scrubbing = false))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered {
                    this.scrub_hover = None;
                    cx.notify();
                }
            }))
    }

    fn scrub_fraction(&self, position: Point<Pixels>) -> Option<f32> {
        let bounds: Bounds<Pixels> = self.scrub_bounds.get()?;
        let height = f32::from(bounds.size.height);
        (height > 0.0).then(|| (f32::from(position.y - bounds.origin.y) / height).clamp(0.0, 1.0))
    }

    /// Scroll to the month at `fraction` of the scrubber, landing on that day's header.
    fn scrub_to(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let Some(model) = self.timeline.as_ref() else { return };
        let mut ix = ((fraction * model.items.len() as f32) as usize).min(model.items.len().saturating_sub(1));
        while ix > 0 && !matches!(model.items[ix], TimelineItem::Header { .. }) {
            ix -= 1;
        }
        self.timeline_list.scroll_to(ListOffset { item_ix: ix, offset_in_item: px(0.0) });
        cx.notify();
    }
}

/// Shared state the scrubber reads during paint.
pub type ScrubBounds = Rc<Cell<Option<Bounds<Pixels>>>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_by_day_into_headers_and_rows() {
        let photos = [
            (1, "Sep 28, 2026 · 21:00"),
            (2, "Sep 28, 2026 · 19:00"),
            (3, "Sep 28, 2026 · 18:00"),
            (4, "Aug 2, 2026 · 10:00"),
            (5, "Dec 31, 2025 · 23:59"),
        ];
        let (items, months) = build(&photos, 2);
        assert_eq!(
            items,
            vec![
                TimelineItem::Header { label: "Sep 28, 2026".into(), count: 3 },
                TimelineItem::Row { ids: vec![1, 2] },
                TimelineItem::Row { ids: vec![3] },
                TimelineItem::Header { label: "Aug 2, 2026".into(), count: 1 },
                TimelineItem::Row { ids: vec![4] },
                TimelineItem::Header { label: "Dec 31, 2025".into(), count: 1 },
                TimelineItem::Row { ids: vec![5] },
            ]
        );
        assert_eq!(months[0], Some((2026, 8)));
        assert_eq!(months[6], Some((2025, 11)));
    }

    #[test]
    fn unknown_dates_still_group() {
        let (items, months) = build(&[(1, "Unknown"), (2, "Unknown")], 4);
        assert_eq!(items.len(), 2);
        assert_eq!(months[0], None);
    }
}
