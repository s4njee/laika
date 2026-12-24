//! Albums: a page of photos arranged on a grid and exported as a static web album
//! (backlog-albums.md).
//!
//! An album is backed by a manual collection in the **Albums** group, keyed by that
//! collection's id. The collection says which photos are in the album and carries its name, so
//! adding, removing, renaming and undo all go through the collection code that already exists.
//! The album adds what a page needs: the order, which photos are on the page and how large,
//! and each photo's caption, alt text and crop.

// The placing tools (A05), Photo inspector (A06) and HTML output (A07) will use the remaining
// model editing calls.
#![cfg_attr(not(test), allow(dead_code))]

pub(crate) mod layout;
pub(crate) mod module;
pub(crate) mod canvas;
pub(crate) mod page;
pub(crate) mod page_editor;
pub(crate) mod interaction;
pub(crate) mod inspector;
pub(crate) mod output;
mod templates;
mod story;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod saved_templates;
pub(crate) mod theme;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod export;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use export::PublishAlbum;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod html;

use std::collections::HashSet;
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::catalog::{Catalog, Photo, PhotoId};
use templates::Template;
use layout::{Breakpoint, Grid, Item, Layout, Packing, Span, Width};

/// The Collections panel heading album collections are listed under.
pub(crate) const GROUP: &str = "Albums";
/// The layout template a new album starts with (A12).
pub(crate) const DEFAULT_TEMPLATE: &str = "mixed-spans";

/// How a photo fills its cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Fit {
    /// Cover the cell, cropped around the focal point.
    #[default]
    Fill,
    /// The whole photo, letterboxed in the cell.
    Fit,
}

impl Fit {
    fn id(self) -> &'static str {
        match self {
            Fit::Fill => "fill",
            Fit::Fit => "fit",
        }
    }

    fn from_id(id: &str) -> Self {
        if id == "fit" { Fit::Fit } else { Fit::Fill }
    }
}

/// One photo of an album.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cell {
    pub photo: PhotoId,
    /// On the page. An album's other photos are listed as Unplaced.
    pub placed: bool,
    /// A manual span. An empty value follows the template at the photo’s current position.
    pub span: Option<Span>,
    pub(super) responsive_spans: [Option<Span>; 2],
    /// The album's own caption. `None` shows the photo's catalog caption, else its title.
    pub caption: Option<String>,
    pub alt: String,
    pub decorative: bool,
    /// Where to keep in view when the photo is cropped to its cell: 0–1 across and down.
    pub focal: (f32, f32),
    pub fit: Fit,
    /// Clicking the photo in the exported album opens it full size.
    pub open_full: bool,
}

impl Cell {
    pub fn new(photo: PhotoId, placed: bool) -> Self {
        Cell { photo, placed, span: None, responsive_spans: [None; 2], caption: None, alt: String::new(), decorative: false, focal: (0.5, 0.5), fit: Fit::Fill, open_full: true }
    }

    pub fn needs_alt_text(&self) -> bool {
        self.placed && !self.decorative && self.alt.trim().is_empty()
    }

    /// The caption the page shows for `photo` (this cell's photo).
    pub fn caption_for<'a>(&'a self, photo: &'a Photo) -> &'a str {
        match &self.caption {
            Some(caption) => caption,
            None if !photo.caption.trim().is_empty() => &photo.caption,
            None => &photo.title,
        }
    }

    fn to_json(&self) -> Value {
        let mut stored = json!({ "photo": self.photo });
        if let Some(span) = self.span {
            stored["span"] = span_to_json(span);
        }
        if self.responsive_spans.iter().any(Option::is_some) {
            stored["responsive_spans"] = json!(self.responsive_spans.map(|span| span.map(span_to_json)));
        }
        if !self.placed {
            stored["unplaced"] = json!(true);
        }
        if let Some(caption) = &self.caption {
            stored["caption"] = json!(caption);
        }
        if !self.alt.is_empty() {
            stored["alt"] = json!(self.alt);
        }
        if self.decorative {
            stored["decorative"] = json!(true);
        }
        if self.focal != (0.5, 0.5) {
            stored["focal"] = json!([self.focal.0, self.focal.1]);
        }
        if self.fit != Fit::Fill {
            stored["fit"] = json!(self.fit.id());
        }
        if !self.open_full {
            stored["open_full"] = json!(false);
        }
        stored
    }

    fn from_json(stored: &Value) -> Option<Self> {
        let photo = stored["photo"].as_u64()? as PhotoId;
        let focal = match stored["focal"].as_array().map(Vec::as_slice) {
            Some([x, y]) => (unit(x.as_f64()), unit(y.as_f64())),
            _ => (0.5, 0.5),
        };
        Some(Cell {
            photo,
            placed: !stored["unplaced"].as_bool().unwrap_or(false),
            span: stored.get("span").map(span_from_json),
            responsive_spans: read_pair(&stored["responsive_spans"], span_from_json),
            caption: stored["caption"].as_str().map(String::from),
            alt: stored["alt"].as_str().unwrap_or_default().to_string(),
            decorative: stored["decorative"].as_bool().unwrap_or_default(),
            focal,
            fit: Fit::from_id(stored["fit"].as_str().unwrap_or_default()),
            open_full: stored["open_full"].as_bool().unwrap_or(true),
        })
    }
}

fn unit(value: Option<f64>) -> f32 {
    value.filter(|v| v.is_finite()).map_or(0.5, |v| v.clamp(0.0, 1.0) as f32)
}

fn span_to_json(span: Span) -> Value {
    match span.width {
        Width::Columns(columns) => json!([columns, span.rows]),
        Width::Full => json!(["full", span.rows]),
    }
}

fn span_from_json(stored: &Value) -> Span {
    let rows = stored[1].as_u64().unwrap_or(1).min(u64::from(layout::MAX_ROWS)) as u8;
    match &stored[0] {
        Value::String(full) if full == "full" => Span::full(rows),
        columns => Span::new(columns.as_u64().unwrap_or(1).min(u64::from(layout::MAX_COLUMNS)) as u8, rows),
    }
}

/// The words on the page around the photos.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PageText {
    pub eyebrow: String,
    /// Empty shows the album's name.
    pub title: String,
    pub lede: String,
    pub meta: String,
    pub site_name: String,
    pub back_label: String,
    pub back_url: String,
    pub published_url: String,
}

impl PageText {
    const FIELDS: [&str; 8] = ["eyebrow", "title", "lede", "meta", "site_name", "back_label", "back_url", "published_url"];

    fn fields(&self) -> [&String; 8] {
        [&self.eyebrow, &self.title, &self.lede, &self.meta, &self.site_name, &self.back_label, &self.back_url, &self.published_url]
    }

    fn fields_mut(&mut self) -> [&mut String; 8] {
        [&mut self.eyebrow, &mut self.title, &mut self.lede, &mut self.meta, &mut self.site_name, &mut self.back_label, &mut self.back_url, &mut self.published_url]
    }

    fn to_json(&self) -> Value {
        let mut stored = serde_json::Map::new();
        for (key, value) in Self::FIELDS.into_iter().zip(self.fields()) {
            if !value.is_empty() {
                stored.insert(key.into(), json!(value));
            }
        }
        Value::Object(stored)
    }

    fn from_json(stored: &Value) -> Self {
        let mut page = PageText::default();
        for (key, value) in Self::FIELDS.into_iter().zip(page.fields_mut()) {
            *value = stored[key].as_str().unwrap_or_default().to_string();
        }
        page
    }
}

/// Where and when an album was last exported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Exported {
    pub folder: PathBuf,
    /// Seconds since the Unix epoch.
    pub at: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Album {
    /// The id of the collection that holds the album's photos and name.
    pub collection: String,
    pub template: String,
    pub grid: Grid,
    pub(super) responsive_grids: [Option<Grid>; 2],
    pub(super) story: Vec<story::Block>,
    pub page: PageText,
    pub theme: theme::Theme,
    pub output: output::Settings,
    /// Every photo of the album, in album order, placed or not.
    pub cells: Vec<Cell>,
    pub exported: Option<Exported>,
    /// Something changed since the last export.
    pub changed: bool,
}

impl Album {
    /// A new album of `photos`, in that order, all on the page.
    pub fn new(collection: impl Into<String>, photos: impl IntoIterator<Item = PhotoId>) -> Self {
        let mut seen = HashSet::new();
        Album {
            collection: collection.into(),
            template: DEFAULT_TEMPLATE.into(),
            grid: Grid::default(),
            responsive_grids: [None; 2],
            story: Vec::new(),
            page: PageText::default(),
            theme: theme::Theme::default(),
            output: output::Settings::default(),
            cells: photos.into_iter().filter(|&photo| seen.insert(photo)).map(|photo| Cell::new(photo, true)).collect(),
            exported: None,
            changed: true,
        }
    }

    pub fn cell(&self, photo: PhotoId) -> Option<&Cell> {
        self.cells.iter().find(|cell| cell.photo == photo)
    }

    pub fn cell_mut(&mut self, photo: PhotoId) -> Option<&mut Cell> {
        self.changed = true;
        self.cells.iter_mut().find(|cell| cell.photo == photo)
    }

    pub fn placed_count(&self) -> usize {
        self.cells.iter().filter(|cell| cell.placed).count()
    }

    pub(super) fn layout_template(&self) -> Template {
        Template::from_id(&self.template)
    }

    pub(super) fn apply_template(&mut self, template: Template) -> bool {
        let grid = template.grid();
        if self.template == template.id() && self.grid == grid && self.cells.iter().all(|cell| cell.span.is_none()) {
            return false;
        }
        self.template = template.id().into();
        self.grid = grid;
        for cell in &mut self.cells {
            cell.span = None;
        }
        self.changed = true;
        true
    }

    pub(super) fn span_for(&self, cell: &Cell) -> Span {
        cell.span.unwrap_or_else(|| {
            let index = self.cells.iter().filter(|sibling| sibling.placed)
                .position(|sibling| sibling.photo == cell.photo);
            index.map_or(Span::ONE, |index| self.layout_template().span(index))
        })
    }

    pub(super) fn caption<'a>(&self, cell: &'a Cell, photo: &'a Photo) -> &'a str {
        if self.layout_template() == Template::Contact && cell.caption.is_none() {
            &photo.name
        } else {
            cell.caption_for(photo)
        }
    }

    pub(super) fn visible_caption<'a>(&self, cell: &'a Cell, photo: &'a Photo) -> &'a str {
        if self.theme.show_captions { self.caption(cell, photo) } else { "" }
    }

    pub(super) fn item(&self, cell: &Cell, photo: &Photo, index: usize) -> Item {
        Item::new(
            cell.photo,
            cell.span.unwrap_or_else(|| self.layout_template().span(index)),
            photo.display_aspect(),
            !self.visible_caption(cell, photo).trim().is_empty(),
        )
    }

    /// The photos on the page, in album order, as the layout takes them.
    pub fn items(&self, catalog: &Catalog) -> Vec<Item> {
        self.cells.iter().filter(|cell| cell.placed && catalog.contains(cell.photo))
            .enumerate()
            .map(|(index, cell)| self.item(cell, catalog.photo(cell.photo), index))
            .collect()
    }

    pub fn layout(&self, catalog: &Catalog, breakpoint: Breakpoint) -> Layout {
        let items = self.items(catalog);
        let (grid, columns, items) = self.layout_inputs(breakpoint, &items);
        layout::arrange_columns(grid, columns, &items, breakpoint, self.layout_template().flow())
    }

    pub(super) fn grid_override(&self, breakpoint: Breakpoint) -> Option<Grid> {
        self.responsive_grids[breakpoint.override_index()?]
    }

    pub(super) fn derived_grid(&self, breakpoint: Breakpoint) -> Grid {
        Grid {
            columns: self.grid.columns_at(breakpoint),
            packing: if breakpoint == Breakpoint::Desktop { self.grid.packing } else { Packing::Ordered },
            ..self.grid
        }
    }

    pub(super) fn layout_inputs<'a>(
        &self,
        breakpoint: Breakpoint,
        items: &'a [Item],
    ) -> (Grid, u8, std::borrow::Cow<'a, [Item]>) {
        let Some(grid) = self.grid_override(breakpoint) else {
            return (self.grid, self.grid.columns_at(breakpoint), items.into());
        };
        let index = breakpoint.override_index().expect("narrow breakpoint");
        let spans: std::collections::HashMap<_, _> = self.cells.iter()
            .filter_map(|cell| cell.responsive_spans[index].map(|span| (cell.photo, span)))
            .collect();
        let items = items.iter().map(|item| {
            let span = spans.get(&item.photo).copied()
                .unwrap_or_else(|| project_span(item.span, self.grid.columns, grid.columns));
            Item { span, ..*item }
        }).collect::<Vec<_>>();
        (grid, grid.columns, items.into())
    }

    pub(super) fn span_at(&self, cell: &Cell, breakpoint: Breakpoint) -> Span {
        let base = self.span_for(cell);
        let Some(grid) = self.grid_override(breakpoint) else { return base };
        let index = breakpoint.override_index().expect("narrow breakpoint");
        cell.responsive_spans[index].unwrap_or_else(|| project_span(base, self.grid.columns, grid.columns))
    }

    /// Make the album hold exactly `members`: photos no longer in it go, and new ones join at
    /// the end as Unplaced, in the order given. Whether anything changed.
    pub fn reconcile(&mut self, members: &HashSet<PhotoId>, order: impl IntoIterator<Item = PhotoId>) -> bool {
        let before = self.cells.len();
        if !self.story.is_empty() {
            let mut next = None;
            let mut replacements = std::collections::HashMap::new();
            for cell in self.cells.iter().rev() {
                if !members.contains(&cell.photo) {
                    replacements.insert(cell.photo, next);
                } else if cell.placed {
                    next = Some(cell.photo);
                }
            }
            for block in &mut self.story {
                if let Some(replacement) = block.before.and_then(|photo| replacements.get(&photo)) {
                    block.before = *replacement;
                }
            }
        }
        self.cells.retain(|cell| members.contains(&cell.photo));
        let mut changed = self.cells.len() != before;
        let mut have: HashSet<PhotoId> = self.cells.iter().map(|cell| cell.photo).collect();
        for photo in order {
            if members.contains(&photo) && have.insert(photo) {
                self.cells.push(Cell::new(photo, false));
                changed = true;
            }
        }
        self.changed |= changed;
        changed
    }

    /// Put `photo` on the page at `index` among the placed photos (clamped), with `span`. A
    /// placed photo moves there; an unplaced one is placed. Whether it is in the album.
    pub fn place(&mut self, photo: PhotoId, index: usize, span: Option<Span>) -> bool {
        let Some(from) = self.cells.iter().position(|cell| cell.photo == photo) else { return false };
        let mut cell = self.cells.remove(from);
        cell.placed = true;
        if let Some(span) = span {
            cell.span = Some(span);
        }
        // The `index`th placed photo's position in the whole list, or after the last placed.
        let at = placed_index(&self.cells, index);
        self.cells.insert(at, cell);
        self.changed = true;
        true
    }

    /// Insert the dragged photos as a block. The insertion index excludes the block itself.
    pub(super) fn place_block(&mut self, photos: &[PhotoId], index: usize) -> bool {
        let mut seen = HashSet::new();
        let mut block: Vec<_> = photos.iter().copied()
            .filter(|id| seen.insert(*id)).filter_map(|id| self.cell(id).cloned()).collect();
        if block.is_empty() { return false; }
        for cell in &mut block {
            if !cell.placed {
                cell.placed = true;
                cell.span = None;
            }
        }
        let mut next: Vec<_> = self.cells.iter().filter(|cell| !seen.contains(&cell.photo)).cloned().collect();
        let at = placed_index(&next, index);
        next.splice(at..at, block);
        if self.cells.iter().filter(|cell| cell.placed).eq(next.iter().filter(|cell| cell.placed)) { return false; }
        self.cells = next;
        self.changed = true;
        true
    }

    /// Take `photo` off the page. It stays in the album, under Unplaced.
    pub fn unplace(&mut self, photo: PhotoId) -> bool {
        let Some(cell) = self.cells.iter_mut().find(|cell| cell.photo == photo && cell.placed) else { return false; };
        cell.placed = false;
        self.changed = true;
        true
    }

    pub fn set_span(&mut self, photo: PhotoId, span: Span) -> bool {
        let Some(cell) = self.cells.iter_mut().find(|cell| cell.photo == photo && cell.span != Some(span)) else { return false; };
        cell.span = Some(span);
        self.changed = true;
        true
    }

    fn to_json(&self) -> Value {
        let mut stored = json!({
            "collection": self.collection,
            "template": self.template,
            "grid": grid_to_json(self.grid),
            "page": self.page.to_json(),
            "theme": self.theme.to_json(),
            "output": self.output.to_json(),
            "cells": self.cells.iter().map(Cell::to_json).collect::<Vec<_>>(),
            "changed": self.changed,
        });
        if self.responsive_grids.iter().any(Option::is_some) {
            stored["responsive_grids"] = json!(self.responsive_grids.map(|grid| grid.map(grid_to_json)));
        }
        if !self.story.is_empty() {
            stored["story"] = json!(self.story.iter().map(story::Block::to_json).collect::<Vec<_>>());
        }
        if let Some(exported) = &self.exported {
            stored["exported"] = json!({ "folder": exported.folder.to_string_lossy(), "at": exported.at });
        }
        stored
    }

    fn from_json(stored: &Value) -> Option<Self> {
        let collection = stored["collection"].as_str().filter(|id| !id.is_empty())?.to_string();
        let mut seen = HashSet::new();
        let cells = stored["cells"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Cell::from_json)
            .filter(|cell| seen.insert(cell.photo))
            .collect();
        let exported = stored["exported"]["folder"]
            .as_str()
            .filter(|folder| !folder.is_empty())
            .map(|folder| Exported { folder: PathBuf::from(folder), at: stored["exported"]["at"].as_i64().unwrap_or(0) });
        Some(Album {
            collection,
            template: stored["template"].as_str().unwrap_or(DEFAULT_TEMPLATE).to_string(),
            grid: grid_from_json(&stored["grid"]),
            responsive_grids: read_pair(&stored["responsive_grids"], grid_from_json),
            story: story::read_blocks(&stored["story"]),
            page: PageText::from_json(&stored["page"]),
            theme: theme::Theme::from_json(&stored["theme"]),
            output: output::Settings::from_json(&stored["output"]),
            cells,
            exported,
            changed: stored["changed"].as_bool().unwrap_or(true),
        })
    }
}

fn project_span(span: Span, designed: u8, target: u8) -> Span {
    let (columns, rows) = span.on(designed, target);
    match span.width {
        Width::Full => Span::full(rows),
        Width::Columns(_) => Span::new(columns, rows),
    }
}

fn grid_to_json(grid: Grid) -> Value {
    json!({
        "columns": grid.columns,
        "gutter": grid.gutter,
        "row_ratio": grid.row_ratio,
        "packing": match grid.packing { Packing::Dense => "dense", Packing::Ordered => "ordered" },
    })
}

fn grid_from_json(grid: &Value) -> Grid {
    let defaults = Grid::default();
    Grid {
        columns: grid["columns"].as_u64().map_or(defaults.columns, |c| c.min(u64::from(layout::MAX_COLUMNS)) as u8),
        gutter: grid["gutter"].as_f64().map_or(defaults.gutter, |g| g as f32),
        row_ratio: grid["row_ratio"].as_f64().map_or(defaults.row_ratio, |r| r as f32),
        packing: if grid["packing"].as_str() == Some("ordered") { Packing::Ordered } else { Packing::Dense },
    }.clamped()
}

fn read_pair<T>(value: &Value, read: impl Fn(&Value) -> T) -> [Option<T>; 2] {
    [0, 1].map(|index| value.get(index).filter(|entry| !entry.is_null()).map(&read))
}

fn placed_index(cells: &[Cell], index: usize) -> usize {
    cells.iter().enumerate().filter(|(_, cell)| cell.placed).nth(index)
        .map(|(at, _)| at)
        .unwrap_or_else(|| cells.iter().rposition(|cell| cell.placed).map_or(0, |last| last + 1))
}

/// Every album in a catalog, in the order they were made.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Albums(Vec<Album>);

impl Albums {
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Album> {
        self.0.iter()
    }

    pub fn get(&self, collection: &str) -> Option<&Album> {
        self.0.iter().find(|album| album.collection == collection)
    }

    pub fn get_mut(&mut self, collection: &str) -> Option<&mut Album> {
        self.0.iter_mut().find(|album| album.collection == collection)
    }

    pub fn insert(&mut self, album: Album) {
        self.remove(&album.collection.clone());
        self.0.push(album);
    }

    pub fn remove(&mut self, collection: &str) -> Option<Album> {
        let at = self.0.iter().position(|album| album.collection == collection)?;
        Some(self.0.remove(at))
    }

    /// Drop albums whose collection is gone.
    pub fn keep_collections(&mut self, mut exists: impl FnMut(&str) -> bool) {
        self.0.retain(|album| exists(&album.collection));
    }

    /// Drop photos that left the catalog from every album.
    pub fn keep_photos(&mut self, mut keep: impl FnMut(PhotoId) -> bool) {
        for album in &mut self.0 {
            let before = album.cells.len();
            album.cells.retain(|cell| keep(cell.photo));
            album.changed |= album.cells.len() != before;
        }
    }

    pub fn to_json(&self) -> Value {
        Value::Array(self.0.iter().map(Album::to_json).collect())
    }

    pub fn from_json(stored: &Value) -> Self {
        let mut albums = Albums::default();
        for album in stored.as_array().into_iter().flatten().filter_map(Album::from_json) {
            if albums.get(&album.collection).is_none() {
                albums.0.push(album);
            }
        }
        albums
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(album: &Album) -> Vec<PhotoId> {
        album.cells.iter().filter(|cell| cell.placed).map(|cell| cell.photo).collect()
    }

    #[test]
    fn a_new_album_places_its_photos_once_in_order() {
        let album = Album::new("user:3", [4, 2, 4, 9]);
        assert_eq!(placed(&album), vec![4, 2, 9]);
        assert_eq!(album.items(&Catalog::sample()).len(), 3);
        assert_eq!(album.template, DEFAULT_TEMPLATE);
    }

    #[test]
    fn reconcile_follows_the_collection() {
        let mut album = Album::new("user:1", [1, 2, 3]);
        album.changed = false;
        let members: HashSet<PhotoId> = [2, 3, 7, 5].into();
        assert!(album.reconcile(&members, [5, 7, 3]));
        assert_eq!(album.cells.iter().map(|c| (c.photo, c.placed)).collect::<Vec<_>>(), vec![(2, true), (3, true), (5, false), (7, false)]);
        assert!(album.changed);
        album.changed = false;
        assert!(!album.reconcile(&members, [7, 5]));
        assert!(!album.changed);
    }

    #[test]
    fn place_moves_and_places_among_placed_photos() {
        let mut album = Album::new("user:1", [1, 2, 3]);
        album.reconcile(&[1, 2, 3, 4].into(), [4]);
        assert!(album.place(4, 1, Some(Span::new(2, 1))));
        assert_eq!(placed(&album), vec![1, 4, 2, 3]);
        assert_eq!(album.cell(4).unwrap().span, Some(Span::new(2, 1)));
        assert!(album.place(1, 99, None));
        assert_eq!(placed(&album), vec![4, 2, 3, 1]);
        assert!(album.unplace(2));
        assert_eq!(placed(&album), vec![4, 3, 1]);
        assert!(album.place(2, 0, None));
        assert_eq!(placed(&album), vec![2, 4, 3, 1]);
        assert!(!album.place(42, 0, None));
    }

    #[test]
    fn captions_fall_back_to_the_photos_own() {
        let mut photo = crate::catalog::Catalog::sample().photos()[0].clone();
        photo.title.clear();
        photo.caption.clear();
        let mut cell = Cell::new(photo.id, true);
        photo.title = "Harbour".into();
        assert_eq!(cell.caption_for(&photo), "Harbour");
        photo.caption = "Shirahama, 06:40".into();
        assert_eq!(cell.caption_for(&photo), "Shirahama, 06:40");
        cell.caption = Some(String::new());
        assert_eq!(cell.caption_for(&photo), "", "an album caption cleared on purpose stays empty");
    }

    #[test]
    fn albums_round_trip_through_json() {
        let mut album = Album::new("user:7", [3, 1, 2]);
        album.reconcile(&[1, 2, 3, 8].into(), [8]);
        album.grid = Grid { columns: 4, gutter: 20.0, row_ratio: 0.75, packing: Packing::Ordered };
        album.page = PageText { eyebrow: "TRAVEL · 2026".into(), title: "Hokkaidō, February".into(), back_url: "../".into(), ..PageText::default() };
        album.set_span(3, Span::new(2, 1));
        album.set_span(1, Span::full(2));
        let cell = album.cell_mut(2).unwrap();
        cell.caption = Some("Otaru <canal>".into());
        cell.alt = "A canal at dusk".into();
        cell.decorative = true;
        cell.focal = (0.25, 0.8);
        cell.fit = Fit::Fit;
        cell.open_full = false;
        album.exported = Some(Exported { folder: "/tmp/hokkaido".into(), at: 1_797_000_000 });
        album.changed = false;
        let mut albums = Albums::default();
        albums.insert(album);
        albums.insert(Album::new("user:9", []));
        let stored = albums.to_json();
        let text = stored.to_string();
        assert_eq!(Albums::from_json(&serde_json::from_str(&text).unwrap()), albums);
    }

    #[test]
    fn damaged_json_loads_what_it_can() {
        let stored = json!([
            { "collection": "user:1", "grid": { "columns": 40, "gutter": "wide" }, "cells": [
                { "photo": 1, "span": [9, 99], "focal": [4, -1] },
                { "photo": 1 },
                { "span": [1, 1] },
                { "photo": 2, "span": ["full", 0] },
            ] },
            { "collection": "" },
            { "collection": "user:1" },
            "nonsense",
        ]);
        let albums = Albums::from_json(&stored);
        assert_eq!(albums.iter().count(), 1);
        let album = albums.get("user:1").unwrap();
        assert_eq!(album.grid.columns, layout::MAX_COLUMNS);
        assert_eq!(album.grid.gutter, Grid::default().gutter);
        assert_eq!(album.cells.len(), 2);
        assert_eq!(album.cells[0].span, Some(Span::new(layout::MAX_COLUMNS, layout::MAX_ROWS)));
        assert_eq!(album.cells[0].focal, (1.0, 0.0));
        assert_eq!(album.cells[1].span, Some(Span::full(1)));
    }

    #[test]
    fn photos_and_collections_that_go_take_their_albums_with_them() {
        let mut albums = Albums::default();
        albums.insert(Album::new("user:1", [1, 2, 3]));
        albums.insert(Album::new("user:2", [3]));
        albums.keep_photos(|id| id != 3);
        assert_eq!(albums.get("user:1").unwrap().cells.len(), 2);
        assert!(albums.get("user:2").unwrap().cells.is_empty());
        albums.keep_collections(|id| id != "user:2");
        assert!(albums.get("user:2").is_none());
    }
}
