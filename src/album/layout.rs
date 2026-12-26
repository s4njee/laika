//! Where each photo of an album goes on the page (backlog-albums.md A03).
//!
//! The canvas draws from these positions. The HTML writer emits grid coordinates or responsive
//! rectangles from the same layout at each breakpoint.
//!
//! An album stores its photo order, template and span overrides. Each view computes the layout
//! from those inputs so undo restores the same arrangement.

use super::page::STUDIO;
use crate::catalog::PhotoId;
use std::ops::Add;

/// The most columns a page can have.
pub(crate) const MAX_COLUMNS: u8 = 6;
/// The most rows one photo can span.
pub(crate) const MAX_ROWS: u8 = 6;

/// How wide a photo is on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Width {
    /// This many columns, at most the page's.
    Columns(u8),
    /// The whole row, whatever the page's column count.
    Full,
}

impl Width {
    fn columns(self, page: u8) -> u8 {
        match self {
            Width::Columns(n) => n.clamp(1, page),
            Width::Full => page,
        }
    }
}

/// A photo's size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Span {
    pub width: Width,
    pub rows: u8,
}

impl Span {
    pub const ONE: Span = Span {
        width: Width::Columns(1),
        rows: 1,
    };

    pub fn new(columns: u8, rows: u8) -> Self {
        Span {
            width: Width::Columns(columns.clamp(1, MAX_COLUMNS)),
            rows: rows.clamp(1, MAX_ROWS),
        }
    }

    pub fn full(rows: u8) -> Self {
        Span {
            width: Width::Full,
            rows: rows.clamp(1, MAX_ROWS),
        }
    }

    /// The span on a page of `page` columns when the album was arranged for `designed`. A
    /// photo narrowed to fit keeps roughly its shape: a 2 × 2 photo on a one-column phone page
    /// is 1 × 1, not a 1 × 2 sliver.
    pub(super) fn on(self, designed: u8, page: u8) -> (u8, u8) {
        let wanted = self.width.columns(designed);
        let columns = wanted.min(page);
        let rows = self.rows.clamp(1, MAX_ROWS);
        if columns == wanted {
            return (columns, rows);
        }
        let scaled = (f32::from(rows) * f32::from(columns) / f32::from(wanted)).round() as u8;
        (columns, scaled.max(1))
    }
}

/// How photos fill the grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Packing {
    /// Each photo goes in the first place it fits, so a later small photo can fill a gap a
    /// wide one left. No holes in the page.
    #[default]
    Dense,
    /// Each photo goes after the one before it, so the reading order is the album order even
    /// if that leaves a hole.
    Ordered,
}

/// The page's grid. Row height is a column's width times `row_ratio`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Grid {
    pub columns: u8,
    /// Space between cells, in CSS pixels.
    pub gutter: f32,
    pub row_ratio: f32,
    pub packing: Packing,
}

impl Default for Grid {
    fn default() -> Self {
        Grid {
            columns: 3,
            gutter: 12.0,
            row_ratio: 1.0,
            packing: Packing::Dense,
        }
    }
}

impl Grid {
    pub fn clamped(self) -> Self {
        Grid {
            columns: self.columns.clamp(1, MAX_COLUMNS),
            gutter: if self.gutter.is_finite() {
                self.gutter.clamp(0.0, 64.0)
            } else {
                12.0
            },
            row_ratio: if self.row_ratio.is_finite() {
                self.row_ratio.clamp(0.25, 4.0)
            } else {
                1.0
            },
            packing: self.packing,
        }
    }

    /// How many columns the page has at a breakpoint.
    pub fn columns_at(self, breakpoint: Breakpoint) -> u8 {
        let columns = self.columns.clamp(1, MAX_COLUMNS);
        match breakpoint {
            Breakpoint::Desktop => columns,
            Breakpoint::Tablet => columns.min(2),
            Breakpoint::Phone => 1,
        }
    }
}

/// The page widths an album is previewed and exported for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Breakpoint {
    Desktop,
    Tablet,
    Phone,
}

impl Breakpoint {
    pub const ALL: [Breakpoint; 3] = [Breakpoint::Desktop, Breakpoint::Tablet, Breakpoint::Phone];

    pub fn id(self) -> &'static str {
        match self {
            Breakpoint::Desktop => "desktop",
            Breakpoint::Tablet => "tablet",
            Breakpoint::Phone => "phone",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Breakpoint::Desktop => "Desktop",
            Breakpoint::Tablet => "Tablet",
            Breakpoint::Phone => "Phone",
        }
    }

    pub(super) fn override_index(self) -> Option<usize> {
        match self {
            Self::Desktop => None,
            Self::Tablet => Some(0),
            Self::Phone => Some(1),
        }
    }

    /// The full page width the canvas previews at, in CSS pixels.
    pub fn preview_width(self) -> f32 {
        match self {
            Breakpoint::Desktop => 1200.0,
            Breakpoint::Tablet => 768.0,
            Breakpoint::Phone => 375.0,
        }
    }
}

/// One photo to place, in album order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Item {
    pub photo: PhotoId,
    pub span: Span,
    pub aspect: f32,
    pub caption: bool,
}

impl Item {
    pub fn new(photo: PhotoId, span: Span, aspect: f32, caption: bool) -> Self {
        let aspect = if aspect.is_finite() && aspect > 0.0 {
            aspect
        } else {
            1.0
        };
        Self {
            photo,
            span,
            aspect,
            caption,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Flow {
    Grid,
    Square,
    Masonry,
    Filmstrip,
}

impl Flow {
    pub fn scrolls_sideways(self, breakpoint: Breakpoint) -> bool {
        self == Self::Filmstrip && breakpoint != Breakpoint::Phone
    }

    pub fn caption_space(self, tile_height: f32, has_caption: bool, band: f32) -> f32 {
        match self {
            Self::Square => band,
            Self::Masonry | Self::Filmstrip => STUDIO.caption_space(f32::MAX, has_caption),
            Self::Grid => STUDIO.caption_space(tile_height, has_caption),
        }
    }
}

/// A responsive length expressed as a share of the gallery width plus a pixel offset.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Length {
    pub fraction: f64,
    pub pixels: f64,
}

impl Length {
    fn px(pixels: f32) -> Self {
        Self {
            fraction: 0.0,
            pixels: f64::from(pixels),
        }
    }

    pub fn at(self, width: f32) -> f32 {
        (self.fraction * f64::from(width) + self.pixels) as f32
    }

    fn times(self, factor: f32) -> Self {
        let factor = f64::from(factor);
        Self {
            fraction: self.fraction * factor,
            pixels: self.pixels * factor,
        }
    }

    // An upper bound for both lengths at any positive viewport width.
    fn envelope(self, other: Self) -> Self {
        Self {
            fraction: self.fraction.max(other.fraction),
            pixels: self.pixels.max(other.pixels),
        }
    }
}

impl Add for Length {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self {
            fraction: self.fraction + other.fraction,
            pixels: self.pixels + other.pixels,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    pub x: Length,
    pub y: Length,
    pub width: Length,
    pub height: Length,
}

impl Frame {
    fn at(self, content_width: f32) -> Rect {
        Rect {
            x: self.x.at(content_width),
            y: self.y.at(content_width),
            width: self.width.at(content_width),
            height: self.height.at(content_width),
        }
    }
}

/// Where a photo went: its first column and row (from 0) and how many it covers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placed {
    pub photo: PhotoId,
    pub column: u8,
    pub row: u32,
    pub columns: u8,
    pub rows: u8,
    pub(super) frame: Option<Frame>,
}

/// A rectangle on the page, in CSS pixels from the content's top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn intersects(self, other: Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }
}

/// A page's arrangement at one breakpoint.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Layout {
    pub grid: Grid,
    pub columns: u8,
    pub rows: u32,
    pub(super) flow: Flow,
    pub(super) caption_band: f32,
    pub(super) flow_height: Length,
    /// In album order.
    pub placed: Vec<Placed>,
}

/// Place `items` in album order on `grid` at `breakpoint`.
pub(crate) fn layout(grid: Grid, items: &[Item], breakpoint: Breakpoint) -> Layout {
    arrange(grid, items, breakpoint, Flow::Grid)
}

pub(super) fn arrange(grid: Grid, items: &[Item], breakpoint: Breakpoint, flow: Flow) -> Layout {
    arrange_columns(grid, grid.columns_at(breakpoint), items, breakpoint, flow)
}

pub(super) fn arrange_columns(
    grid: Grid,
    columns: u8,
    items: &[Item],
    breakpoint: Breakpoint,
    flow: Flow,
) -> Layout {
    let grid = grid.clamped();
    if matches!(flow, Flow::Masonry | Flow::Filmstrip) {
        return ratio_layout(grid, columns, items, breakpoint, flow);
    }
    let caption_band = if flow == Flow::Square && items.iter().any(|item| item.caption) {
        STUDIO.caption_space(f32::MAX, true)
    } else {
        0.0
    };
    let mut taken = Occupancy::new(columns);
    let mut cursor = (0u32, 0u8);
    let mut placed = Vec::with_capacity(items.len());
    for item in items {
        let (width, height) = item.span.on(grid.columns, columns);
        let from = if breakpoint == Breakpoint::Desktop && grid.packing == Packing::Dense {
            (0, 0)
        } else {
            cursor
        };
        let (row, column) = taken.first_fit(from, width, height);
        taken.fill(row, column, width, height);
        cursor = (row, column + width);
        placed.push(Placed {
            photo: item.photo,
            column,
            row,
            columns: width,
            rows: height,
            frame: None,
        });
    }
    Layout {
        grid,
        columns,
        rows: taken.rows(),
        placed,
        flow,
        caption_band,
        flow_height: Length::default(),
    }
}

fn columns_width(columns: u8, span: u8, gutter: f32) -> Length {
    let fraction = f64::from(span) / f64::from(columns);
    Length {
        fraction,
        pixels: -f64::from(gutter) * (1.0 - fraction),
    }
}

fn ratio_layout(
    grid: Grid,
    columns: u8,
    items: &[Item],
    breakpoint: Breakpoint,
    flow: Flow,
) -> Layout {
    let across = !flow.scrolls_sideways(breakpoint);
    let lanes = if across { columns } else { 2 };
    let gutter = Length::px(grid.gutter);
    let caption_band = STUDIO.caption_space(f32::MAX, true);
    let column = columns_width(columns, 1, grid.gutter);
    let row = column.times(grid.row_ratio);
    let row_gap = Length::px(caption_band) + gutter;
    let reference = STUDIO.content_width(breakpoint);
    let mut ends = vec![Length::default(); usize::from(lanes)];
    let mut placed = Vec::with_capacity(items.len());
    let mut flow_height = Length::default();

    for item in items {
        let (width, height) = item.span.on(grid.columns, columns);
        let span = if across { width } else { height.min(lanes) };
        let (lane, start) = ends
            .windows(usize::from(span))
            .enumerate()
            .map(|(lane, ends)| {
                let start = ends.iter().copied().reduce(Length::envelope).unwrap();
                (lane, start)
            })
            .min_by(|a, b| a.1.at(reference).total_cmp(&b.1.at(reference)))
            .unwrap();
        let caption = Length::px(if item.caption { caption_band } else { 0.0 });
        let frame = if across {
            let photo_width = columns_width(columns, width, grid.gutter);
            let ratio = if flow == Flow::Filmstrip {
                1.0
            } else {
                grid.row_ratio
            };
            Frame {
                x: (column + gutter).times(lane as f32),
                y: start,
                width: photo_width,
                height: photo_width.times(ratio * f32::from(height) / item.aspect) + caption,
            }
        } else {
            let photo_height = (row + row_gap).times(f32::from(span - 1)) + row;
            Frame {
                x: start,
                y: (row + row_gap).times(lane as f32),
                width: photo_height.times(item.aspect * f32::from(width)),
                height: photo_height + caption,
            }
        };
        let end = if across {
            frame.y + frame.height
        } else {
            frame.x + frame.width
        };
        ends[lane..lane + usize::from(span)].fill(end + gutter);
        let bottom = frame.y + frame.height;
        flow_height = if placed.is_empty() {
            bottom
        } else {
            flow_height.envelope(bottom)
        };
        placed.push(Placed {
            photo: item.photo,
            column: if across { lane as u8 } else { 0 },
            row: if across { 0 } else { lane as u32 },
            columns: width,
            rows: if across { height } else { span },
            frame: Some(frame),
        });
    }
    Layout {
        grid,
        columns,
        rows: 0,
        placed,
        flow,
        caption_band,
        flow_height,
    }
}

impl Layout {
    pub fn column_width(&self, content_width: f32) -> f32 {
        let gutters = self.grid.gutter * f32::from(self.columns.saturating_sub(1));
        ((content_width - gutters) / f32::from(self.columns)).max(0.0)
    }

    pub fn row_height(&self, content_width: f32) -> f32 {
        self.column_width(content_width) * self.grid.row_ratio + self.caption_band
    }

    /// Where `placed` is on a page whose content is `content_width` wide.
    pub(super) fn width_rule(&self, placed: &Placed) -> Length {
        placed.frame.map_or_else(
            || columns_width(self.columns, placed.columns, self.grid.gutter),
            |frame| frame.width,
        )
    }

    pub fn rect(&self, placed: &Placed, content_width: f32) -> Rect {
        if let Some(frame) = placed.frame {
            return frame.at(content_width);
        }
        let column = self.column_width(content_width);
        let row = self.row_height(content_width);
        let gutter = self.grid.gutter;
        let columns = f32::from(placed.columns);
        let rows = f32::from(placed.rows);
        Rect {
            x: f32::from(placed.column) * (column + gutter),
            y: placed.row as f32 * (row + gutter),
            width: columns * column + (columns - 1.0) * gutter,
            height: rows * row + (rows - 1.0) * gutter,
        }
    }

    /// How tall the photo area is on a page `content_width` wide.
    pub fn height(&self, content_width: f32) -> f32 {
        if matches!(self.flow, Flow::Masonry | Flow::Filmstrip) {
            return self.flow_height.at(content_width);
        }
        if self.rows == 0 {
            return 0.0;
        }
        let rows = self.rows as f32;
        rows * self.row_height(content_width) + (rows - 1.0) * self.grid.gutter
    }

    pub fn find(&self, photo: PhotoId) -> Option<&Placed> {
        self.placed.iter().find(|placed| placed.photo == photo)
    }
}

/// Which cells are taken, row by row.
struct Occupancy {
    columns: u8,
    cells: Vec<Vec<bool>>,
}

impl Occupancy {
    fn new(columns: u8) -> Self {
        Occupancy {
            columns,
            cells: Vec::new(),
        }
    }

    fn rows(&self) -> u32 {
        self.cells.len() as u32
    }

    fn free(&self, row: u32, column: u8) -> bool {
        self.cells
            .get(row as usize)
            .is_none_or(|cells| !cells[usize::from(column)])
    }

    fn fits(&self, row: u32, column: u8, width: u8, height: u8) -> bool {
        column + width <= self.columns
            && (row..row + u32::from(height))
                .all(|r| (column..column + width).all(|c| self.free(r, c)))
    }

    /// The first top-left cell at or after `from`, in reading order, where a `width` ×
    /// `height` photo fits. There is always one: rows below the last are empty.
    fn first_fit(&self, from: (u32, u8), width: u8, height: u8) -> (u32, u8) {
        let (mut row, mut column) = from;
        loop {
            if column + width > self.columns {
                row += 1;
                column = 0;
                continue;
            }
            if self.fits(row, column, width, height) {
                return (row, column);
            }
            column += 1;
        }
    }

    fn fill(&mut self, row: u32, column: u8, width: u8, height: u8) {
        let end = (row + u32::from(height)) as usize;
        if self.cells.len() < end {
            self.cells
                .resize_with(end, || vec![false; usize::from(self.columns)]);
        }
        for cells in &mut self.cells[row as usize..end] {
            for cell in &mut cells[usize::from(column)..usize::from(column + width)] {
                *cell = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(spans: &[Span]) -> Vec<Item> {
        spans
            .iter()
            .enumerate()
            .map(|(photo, &span)| Item::new(photo, span, 1.0, false))
            .collect()
    }

    fn cells(layout: &Layout) -> Vec<(u8, u32, u8, u8)> {
        layout
            .placed
            .iter()
            .map(|p| (p.column, p.row, p.columns, p.rows))
            .collect()
    }

    fn grid(columns: u8, packing: Packing) -> Grid {
        Grid {
            columns,
            packing,
            ..Grid::default()
        }
    }

    /// No two photos share a cell, every photo is inside the page, and the order is kept.
    fn check(layout: &Layout, count: usize) {
        assert_eq!(layout.placed.len(), count);
        let mut seen = std::collections::HashSet::new();
        for (index, placed) in layout.placed.iter().enumerate() {
            assert_eq!(placed.photo, index);
            assert!(placed.columns >= 1 && placed.rows >= 1);
            assert!(
                placed.column + placed.columns <= layout.columns,
                "{placed:?} is outside {} columns",
                layout.columns
            );
            assert!(placed.row + u32::from(placed.rows) <= layout.rows);
            for row in placed.row..placed.row + u32::from(placed.rows) {
                for column in placed.column..placed.column + placed.columns {
                    assert!(
                        seen.insert((row, column)),
                        "{placed:?} overlaps another photo"
                    );
                }
            }
        }
    }

    #[test]
    fn one_by_one_photos_fill_rows_in_order() {
        for columns in 1..=MAX_COLUMNS {
            for packing in [Packing::Dense, Packing::Ordered] {
                let layout = layout(
                    grid(columns, packing),
                    &items(&[Span::ONE; 7]),
                    Breakpoint::Desktop,
                );
                check(&layout, 7);
                for (index, placed) in layout.placed.iter().enumerate() {
                    assert_eq!(
                        (placed.column, placed.row),
                        (
                            (index % usize::from(columns)) as u8,
                            (index / usize::from(columns)) as u32
                        )
                    );
                }
                assert_eq!(layout.rows, 7u32.div_ceil(u32::from(columns)));
            }
        }
    }

    #[test]
    fn spans_at_every_column_count_never_overlap() {
        let spans = [
            Span::new(2, 1),
            Span::ONE,
            Span::new(2, 2),
            Span::ONE,
            Span::full(1),
            Span::new(3, 2),
            Span::ONE,
            Span::new(1, 2),
            Span::new(6, 1),
            Span::ONE,
        ];
        for columns in 1..=MAX_COLUMNS {
            for packing in [Packing::Dense, Packing::Ordered] {
                for breakpoint in Breakpoint::ALL {
                    let layout = layout(grid(columns, packing), &items(&spans), breakpoint);
                    check(&layout, spans.len());
                }
            }
        }
    }

    #[test]
    fn the_designs_mixed_spans_page() {
        // 1a: a 2 × 1 photo, three 1 × 1 photos and a full-width photo on three columns.
        let spans = [
            Span::new(2, 1),
            Span::ONE,
            Span::ONE,
            Span::ONE,
            Span::full(1),
        ];
        let layout = layout(Grid::default(), &items(&spans), Breakpoint::Desktop);
        assert_eq!(
            cells(&layout),
            vec![
                (0, 0, 2, 1),
                (2, 0, 1, 1),
                (0, 1, 1, 1),
                (1, 1, 1, 1),
                (0, 2, 3, 1)
            ]
        );
    }

    #[test]
    fn a_wider_span_pushes_later_photos_down() {
        let mut spans = vec![Span::ONE; 6];
        let before = layout(Grid::default(), &items(&spans), Breakpoint::Desktop);
        spans[1] = Span::new(2, 1);
        let after = layout(Grid::default(), &items(&spans), Breakpoint::Desktop);
        assert_eq!(cells(&before)[..2], [(0, 0, 1, 1), (1, 0, 1, 1)]);
        assert_eq!(
            cells(&after),
            vec![
                (0, 0, 1, 1),
                (1, 0, 2, 1),
                (0, 1, 1, 1),
                (1, 1, 1, 1),
                (2, 1, 1, 1),
                (0, 2, 1, 1)
            ]
        );
        // Putting the span back gives back the same layout: what undo relies on.
        spans[1] = Span::ONE;
        assert_eq!(
            layout(Grid::default(), &items(&spans), Breakpoint::Desktop),
            before
        );
    }

    #[test]
    fn dense_fills_the_gap_a_wide_photo_leaves_and_ordered_keeps_it() {
        let spans = [Span::new(2, 1), Span::new(2, 1), Span::ONE];
        let dense = layout(grid(3, Packing::Dense), &items(&spans), Breakpoint::Desktop);
        assert_eq!(
            cells(&dense),
            vec![(0, 0, 2, 1), (0, 1, 2, 1), (2, 0, 1, 1)]
        );
        assert_eq!(dense.rows, 2);
        let ordered = layout(
            grid(3, Packing::Ordered),
            &items(&spans),
            Breakpoint::Desktop,
        );
        assert_eq!(
            cells(&ordered),
            vec![(0, 0, 2, 1), (0, 1, 2, 1), (2, 1, 1, 1)]
        );
    }

    #[test]
    fn tall_photos_hold_their_rows() {
        let spans = [Span::new(1, 2), Span::ONE, Span::ONE, Span::ONE, Span::ONE];
        let layout = layout(Grid::default(), &items(&spans), Breakpoint::Desktop);
        assert_eq!(
            cells(&layout),
            vec![
                (0, 0, 1, 2),
                (1, 0, 1, 1),
                (2, 0, 1, 1),
                (1, 1, 1, 1),
                (2, 1, 1, 1)
            ]
        );
    }

    #[test]
    fn spans_wider_than_the_page_are_clamped() {
        let spans = [Span::new(5, 1), Span::new(4, 2)];
        let layout = layout(grid(3, Packing::Dense), &items(&spans), Breakpoint::Desktop);
        // Arranged for three columns, a span of five is three: the page's own width.
        assert_eq!(cells(&layout), vec![(0, 0, 3, 1), (0, 1, 3, 2)]);
    }

    #[test]
    fn tablet_and_phone_follow_the_desktop_order_and_keep_shape() {
        let spans = [Span::new(2, 2), Span::new(2, 1), Span::ONE, Span::full(1)];
        let grid = Grid {
            columns: 4,
            ..Grid::default()
        };
        let tablet = layout(grid, &items(&spans), Breakpoint::Tablet);
        assert_eq!(tablet.columns, 2);
        assert_eq!(
            cells(&tablet),
            vec![(0, 0, 2, 2), (0, 2, 2, 1), (0, 3, 1, 1), (0, 4, 2, 1)]
        );
        let phone = layout(grid, &items(&spans), Breakpoint::Phone);
        assert_eq!(phone.columns, 1);
        // 2 × 2 → 1 × 1, 2 × 1 → 1 × 1 (never less than a row), full → the one column.
        assert_eq!(
            cells(&phone),
            vec![(0, 0, 1, 1), (0, 1, 1, 1), (0, 2, 1, 1), (0, 3, 1, 1)]
        );
        // A 2 × 4 photo is still twice as tall as wide on a phone.
        let tall = layout(grid, &items(&[Span::new(2, 4)]), Breakpoint::Phone);
        assert_eq!(cells(&tall), vec![(0, 0, 1, 2)]);
    }

    #[test]
    fn album_tablet_reflows_dense_desktop_spans_in_reading_order() {
        let spans = [Span::ONE, Span::new(2, 1), Span::ONE];
        let grid = grid(3, Packing::Dense);
        let tablet = layout(grid, &items(&spans), Breakpoint::Tablet);
        assert_eq!(cells(&tablet), [(0, 0, 1, 1), (0, 1, 2, 1), (0, 2, 1, 1)]);
    }

    #[test]
    fn the_breakpoint_never_changes_the_stored_items() {
        let spans = [Span::new(2, 1), Span::ONE, Span::new(3, 1)];
        let stored = items(&spans);
        let copy = stored.clone();
        for breakpoint in Breakpoint::ALL {
            let _ = layout(Grid::default(), &stored, breakpoint);
        }
        assert_eq!(stored, copy);
        assert_eq!(
            layout(Grid::default(), &stored, Breakpoint::Desktop),
            layout(Grid::default(), &copy, Breakpoint::Desktop)
        );
    }

    #[test]
    fn rectangles_follow_the_column_width_and_gutter() {
        // 760 px wide, three columns, 12 px gutter: the design's page at 1a.
        let spans = [Span::new(2, 1), Span::ONE, Span::ONE];
        let layout = layout(Grid::default(), &items(&spans), Breakpoint::Desktop);
        let column = (760.0 - 24.0) / 3.0;
        assert_eq!(layout.column_width(760.0), column);
        let wide = layout.rect(&layout.placed[0], 760.0);
        assert_eq!(
            (wide.x, wide.y, wide.width, wide.height),
            (0.0, 0.0, 2.0 * column + 12.0, column)
        );
        let third = layout.rect(&layout.placed[2], 760.0);
        assert_eq!((third.x, third.y), (0.0, column + 12.0));
        assert_eq!(layout.height(760.0), 2.0 * column + 12.0);
        // A wider row ratio makes rows taller and nothing else.
        let tall = super::layout(
            Grid {
                row_ratio: 1.5,
                ..Grid::default()
            },
            &items(&spans),
            Breakpoint::Desktop,
        );
        assert_eq!(tall.rect(&tall.placed[0], 760.0).height, column * 1.5);
    }

    #[test]
    fn an_empty_album_has_no_rows() {
        let layout = layout(Grid::default(), &[], Breakpoint::Desktop);
        assert_eq!(layout.rows, 0);
        assert_eq!(layout.height(1200.0), 0.0);
    }

    #[test]
    fn out_of_range_grids_are_clamped() {
        let wild = Grid {
            columns: 0,
            gutter: f32::NAN,
            row_ratio: 99.0,
            packing: Packing::Dense,
        };
        let layout = layout(wild, &items(&[Span::ONE, Span::ONE]), Breakpoint::Desktop);
        assert_eq!(layout.columns, 1);
        assert_eq!(layout.grid.gutter, 12.0);
        assert_eq!(layout.grid.row_ratio, 4.0);
        check(&layout, 2);
    }

    #[test]
    fn random_albums_never_overlap() {
        // A small fixed generator, so the test is the same on every run.
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = |below: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % below
        };
        for _ in 0..200 {
            let columns = 1 + next(u64::from(MAX_COLUMNS)) as u8;
            let packing = if next(2) == 0 {
                Packing::Dense
            } else {
                Packing::Ordered
            };
            let count = next(40) as usize;
            let spans: Vec<Span> = (0..count)
                .map(|_| {
                    if next(10) == 0 {
                        Span::full(1 + next(2) as u8)
                    } else {
                        Span::new(1 + next(4) as u8, 1 + next(3) as u8)
                    }
                })
                .collect();
            for breakpoint in Breakpoint::ALL {
                let layout = layout(grid(columns, packing), &items(&spans), breakpoint);
                check(&layout, count);
            }
        }
    }
}
