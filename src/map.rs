//! The Library map. Web Mercator is shared by the bundled base and opt-in XYZ tiles.
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use gpui_pre::{
    AnyElement, AppContext, Bounds, Context, DispatchPhase, Entity, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderImage, ScrollDelta,
    ScrollWheelEvent, Window, canvas, div, fill, img, point, prelude::*, px, size,
};
use mkit::button::{Button, Size as ButtonSize, Variant};
use mkit::context_menu::MenuItem;
use mkit::text_field::TextField;

use crate::settings::ACCEPT_PLACE_NAMES;
use crate::app::{Laika, LibraryView};
use crate::catalog::PhotoId;
use crate::collections::DraggedPhotos;
use crate::geo::{Gps, Location, Provenance};
use crate::history::{Ask, MenuTarget};
use crate::places::{self, Match};
use crate::ui::{self, palette, theme};

pub const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));
const MAX_LAT: f64 = 85.051_128_78;
const START_ZOOM: f32 = 1.0;
const MAX_ZOOM: f32 = 19.0;
const EMPTY_BOX: &str = "No photos with a location in this view";

pub(crate) fn project(at: Gps) -> (f64, f64) {
    let lat = at.lat.clamp(-MAX_LAT, MAX_LAT).to_radians();
    (
        ((at.lon + 180.0) / 360.0).rem_euclid(1.0),
        (1.0 - lat.tan().asinh() / std::f64::consts::PI) / 2.0,
    )
}

fn unproject(x: f64, y: f64) -> Gps {
    let lat = (std::f64::consts::PI * (1.0 - y.clamp(0.0, 1.0) * 2.0))
        .sinh()
        .atan()
        .to_degrees();
    Gps::new(lat, x.rem_euclid(1.0) * 360.0 - 180.0).unwrap()
}

#[derive(Clone, Copy)]
struct Viewport {
    bounds: Bounds<Pixels>,
    center: (f64, f64),
    scale: f64,
}

impl Viewport {
    fn point(self, x: f64, y: f64) -> Point<Pixels> {
        let offset_x = (x - self.center.0 + 0.5).rem_euclid(1.0) - 0.5;
        self.bounds.center()
            + point(
                px((offset_x * self.scale) as f32),
                px(((y - self.center.1) * self.scale) as f32),
            )
    }

    fn world_at(self, at: Point<Pixels>) -> (f64, f64) {
        let delta = at - self.bounds.center();
        (
            self.center.0 + f64::from(delta.x.as_f32()) / self.scale,
            self.center.1 + f64::from(delta.y.as_f32()) / self.scale,
        )
    }

    fn local(self, at: Point<Pixels>) -> Point<Pixels> {
        at - self.bounds.origin
    }
}

fn city_labels(view: Viewport, zoom: f32) -> Vec<(&'static str, Point<Pixels>)> {
    if view.bounds.size.width <= px(1.0) {
        return Vec::new();
    }
    struct Label {
        name: &'static str,
        population: u32,
        x: f64,
        y: f64,
    }
    static LABELS: OnceLock<Vec<Label>> = OnceLock::new();
    let labels = LABELS.get_or_init(|| {
        let mut labels: Vec<_> = places::cities()
            .iter()
            .map(|city| {
                let (x, y) = project(city.at);
                Label {
                    name: city.name,
                    population: city.population,
                    x,
                    y,
                }
            })
            .collect();
        labels.sort_unstable_by_key(|label| std::cmp::Reverse(label.population));
        labels
    });
    let min_population = if zoom < 3.0 {
        2_500_000
    } else if zoom < 6.0 {
        300_000
    } else {
        15_000
    };
    let (_, top) = view.world_at(view.bounds.origin);
    let (_, bottom) = view.world_at(view.bounds.bottom_right());
    let mut occupied = HashSet::new();
    labels
        .iter()
        .take_while(|label| label.population >= min_population)
        .filter(|label| (top..=bottom).contains(&label.y))
        .filter_map(|label| {
            let pos = view.point(label.x, label.y);
            if !view.bounds.contains(&pos) {
                return None;
            }
            let local = view.local(pos);
            let key = (
                (local.x.as_f32() / 135.0) as i32,
                (local.y.as_f32() / 65.0) as i32,
            );
            occupied.insert(key).then_some((label.name, local))
        })
        .take(32)
        .collect()
}

type Grid = (i32, i32);

struct MapPoint {
    id: PhotoId,
    gps: Gps,
    world: (f64, f64),
}

impl MapPoint {
    fn new(id: PhotoId, gps: Gps) -> Self {
        Self {
            id,
            gps,
            world: project(gps),
        }
    }
}

struct Cluster {
    ids: Rc<[PhotoId]>,
    x: f64,
    y: f64,
    direction: Option<f64>,
}

struct ClusterLevel {
    clusters: HashMap<Grid, Rc<Cluster>>,
    by_photo: HashMap<PhotoId, Grid>,
    selected: Option<(u64, HashSet<Grid>)>,
}

impl ClusterLevel {
    fn new(points: &[MapPoint], cells: i32) -> Self {
        let mut grid = HashMap::<Grid, Vec<&MapPoint>>::new();
        let mut by_photo = HashMap::with_capacity(points.len());
        for point in points {
            let (x, y) = point.world;
            let key = (
                ((x * f64::from(cells)).floor() as i32).rem_euclid(cells),
                (y * f64::from(cells)).floor() as i32,
            );
            grid.entry(key).or_default().push(point);
            by_photo.insert(point.id, key);
        }
        let clusters = grid
            .into_iter()
            .map(|(cell, group)| {
                let n = group.len() as f64;
                let cluster = Cluster {
                    ids: group.iter().map(|item| item.id).collect(),
                    x: group.iter().map(|item| item.world.0).sum::<f64>() / n,
                    y: group.iter().map(|item| item.world.1).sum::<f64>() / n,
                    direction: (group.len() == 1)
                        .then_some(group[0].gps.direction)
                        .flatten(),
                };
                (cell, Rc::new(cluster))
            })
            .collect();
        Self {
            clusters,
            by_photo,
            selected: None,
        }
    }
}

struct Index {
    generation: u64,
    revision: u64,
    order: Rc<[PhotoId]>,
    points: Vec<MapPoint>,
    levels: HashMap<i32, ClusterLevel>,
}

#[derive(Clone)]
struct Pin {
    cluster: Rc<Cluster>,
    position: Point<Pixels>,
    selected: bool,
}

#[derive(Clone)]
struct Gesture {
    from: Point<Pixels>,
    center: (f64, f64),
    pin: Option<Rc<[PhotoId]>>,
    moved: bool,
}

struct Pending {
    generation: u64,
    ids: Rc<[PhotoId]>,
    at: Gps,
}

pub(crate) struct Map {
    bounds: Rc<Cell<Bounds<Pixels>>>,
    center: (f64, f64),
    zoom: f32,
    fit: bool,
    index: Option<Index>,
    pins: Vec<Pin>,
    gesture: Option<Gesture>,
    search: Option<Entity<TextField>>,
    query: String,
    results: Vec<Match>,
    recent: Vec<places::SavedPlace>,
    hover: Option<PhotoId>,
    pub(crate) untagged: bool,
    copy: Option<Gps>,
    menu_at: Option<Gps>,
    pending: Option<Pending>,
    route: bool,
    pending_suggestions: Option<(u64, Vec<(PhotoId, Option<Gps>)>)>,
    filmstrip: Option<(Rc<[PhotoId]>, Rc<[PhotoId]>)>,
    pub(crate) places_tree_open: bool,
    pub(crate) place_branches: HashSet<String>,
    place_tree: Option<(u64, u64, HashMap<String, Vec<PlaceRow>>)>,
    pub(crate) tiles: crate::tiles_net::Tiles,
    pub(crate) gpx: crate::gpx::Tracks,
}

impl Default for Map {
    fn default() -> Self {
        Self {
            bounds: Rc::default(),
            center: (0.5, 0.44),
            zoom: START_ZOOM,
            fit: true,
            index: None,
            pins: Vec::new(),
            gesture: None,
            search: None,
            query: String::new(),
            results: Vec::new(),
            recent: Vec::new(),
            hover: None,
            untagged: false,
            copy: None,
            menu_at: None,
            pending: None,
            route: false,
            pending_suggestions: None,
            filmstrip: None,
            places_tree_open: false,
            place_branches: HashSet::new(),
            place_tree: None,
            tiles: Default::default(),
            gpx: Default::default(),
        }
    }
}

impl Map {
    fn viewport(&self) -> Viewport {
        let bounds = self.bounds.get();
        Viewport {
            bounds,
            center: self.center,
            scale: 256.0 * 2_f64.powf(f64::from(self.zoom)),
        }
    }

    fn hit(&self, at: Point<Pixels>) -> Option<&Pin> {
        self.pins.iter().rev().find(|pin| {
            let delta = at - pin.position;
            delta.x.as_f32().abs() <= 22.0 && delta.y.as_f32().abs() <= 22.0
        })
    }

    fn zoom_at(&mut self, at: Point<Pixels>, delta: f32) {
        let old = self.viewport();
        let (x, y) = old.world_at(at);
        self.zoom = (self.zoom + delta).clamp(0.0, MAX_ZOOM);
        let (next_x, next_y) = self.viewport().world_at(at);
        self.center = (
            (self.center.0 + x - next_x).rem_euclid(1.0),
            (self.center.1 + y - next_y).clamp(0.0, 1.0),
        );
    }

    pub(crate) fn fit_points(&mut self, points: impl IntoIterator<Item = Gps>) {
        let points: Vec<_> = points.into_iter().map(project).collect();
        let Some(&(first, _)) = points.first() else {
            self.center = (0.5, 0.44);
            self.zoom = START_ZOOM;
            return;
        };
        let (mut left, mut right, mut top, mut bottom) = (1.0_f64, 0.0_f64, 1.0_f64, 0.0_f64);
        for (x, y) in points {
            let x = (x - first + 0.5).rem_euclid(1.0) - 0.5;
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
        }
        self.center = (
            (first + (left + right) / 2.0).rem_euclid(1.0),
            (top + bottom) / 2.0,
        );
        let bounds = self.bounds.get().size;
        let w = f64::from(bounds.width.as_f32().max(400.0)) * 0.75;
        let h = f64::from(bounds.height.as_f32().max(300.0)) * 0.75;
        let scale = (w / (right - left).max(1e-8)).min(h / (bottom - top).max(1e-8));
        self.zoom = ((scale / 256.0).log2() as f32).clamp(0.0, 11.0);
    }
}

pub(crate) fn image(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let mut rgba = image::load_from_memory(bytes).ok()?.to_rgba8();
    for pix in rgba.pixels_mut() {
        pix.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])))
}

fn base_map() -> Option<Arc<RenderImage>> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        static BASE: OnceLock<Option<Arc<RenderImage>>> = OnceLock::new();
        BASE.get_or_init(|| image(include_bytes!("../assets/places/world.jpg")))
            .clone()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    None
}

impl Laika {
    pub(crate) fn show_on_map(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        if !SUPPORTED || !self.catalog.contains(id) {
            return;
        }
        self.set_library_view(LibraryView::Map, cx);
        self.select(id, cx);
        if let Some(gps) = self.catalog.photo(id).gps() {
            self.map.center = project(gps);
            self.map.zoom = self.map.zoom.max(11.0);
            self.map.fit = false;
        } else {
            self.map.fit = true;
        }
        self.reveal_pending = true;
        cx.notify();
    }

    pub(crate) fn apply_locations(
        &mut self,
        edits: &[(PhotoId, Option<Gps>)],
        source: Provenance,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> usize {
        let values: HashMap<_, _> = edits
            .iter()
            .filter(|(id, gps)| self.catalog.contains(*id) && self.catalog.photo(*id).gps() != *gps)
            .copied()
            .collect();
        let ids: Vec<_> = values.keys().copied().collect();
        if ids.is_empty() {
            return 0;
        }
        let names: HashMap<_, _> = values
            .iter()
            .filter_map(|(&id, &at)| {
                Some((id, places::Suggestion::at(at?, &self.catalog.saved_places)))
            })
            .collect();
        let accept = self.catalog_setting(&ACCEPT_PLACE_NAMES);
        self.mark_photos(&ids, label, None, cx, |photo| {
            photo.set_location(Some(Location {
                gps: values[&photo.id],
                source,
            }));
            photo.place_suggestion = names.get(&photo.id).cloned().map(Box::new);
            if accept && let Some(suggestion) = names.get(&photo.id) {
                suggestion.apply(photo);
            }
        });
        self.sync_metadata(cx);
        ids.len()
    }

    fn place_photos(&mut self, ids: &[PhotoId], at: Option<Gps>, cx: &mut Context<Self>) {
        let edits: Vec<_> = ids.iter().map(|&id| (id, at)).collect();
        let label = if at.is_some() {
            "place photos"
        } else {
            "remove location"
        };
        let count = self.apply_locations(&edits, Provenance::User, label, cx);
        if count > 0 {
            self.show_notice(format!("Updated location for {count} photos"), cx);
        }
    }

    pub(crate) fn map_menu(&self) -> Vec<MenuItem> {
        let selected = self.has_photos() && self.selection.len() > 0;
        let gps = self.has_photos() && self.photo().gps().is_some();
        vec![
            MenuItem::new("place", "Place selected photos here").disabled(!selected),
            MenuItem::new("copy", "Copy Location").disabled(!gps),
            MenuItem::new("paste", "Paste Location").disabled(self.map.copy.is_none() || !selected),
            MenuItem::new("remove", "Remove Location").disabled(!selected),
            MenuItem::new("save", "Save Place Here…"),
        ]
    }

    pub(crate) fn map_menu_action(&mut self, action: &str, cx: &mut Context<Self>) {
        match action {
            "place" => {
                if let Some(at) = self.map.menu_at {
                    self.place_photos(&self.selected_photos(), Some(at), cx);
                }
            }
            "copy" if self.has_photos() => self.map.copy = self.photo().gps(),
            "paste" => {
                if let Some(at) = self.map.copy {
                    let edits: Vec<_> = self
                        .selected_photos()
                        .into_iter()
                        .map(|id| (id, Some(at)))
                        .collect();
                    self.apply_locations(&edits, Provenance::Copied, "paste location", cx);
                }
            }
            "remove" => self.place_photos(&self.selected_photos(), None, cx),
            "save" => self.open_history_dialog(Ask::SaveMapPlace, "New place, 1".into(), cx),
            _ => {}
        }
    }

    pub(crate) fn finish_map_place(&mut self, input: &str, cx: &mut Context<Self>) {
        let Some(at) = self.map.menu_at else { return };
        let mut fields = input.split(',').map(str::trim);
        let name = fields.next().unwrap_or_default();
        let radius = fields.next().unwrap_or("1").parse::<f64>().unwrap_or(0.0);
        let private = fields
            .next()
            .is_some_and(|v| v.eq_ignore_ascii_case("private"));
        if name.is_empty() || !(0.001..=500.0).contains(&radius) {
            self.show_notice("Enter a place name and a radius in kilometres.", cx);
            return;
        }
        let before = self.catalog_before();
        self.catalog
            .saved_places
            .retain(|place| !place.name.eq_ignore_ascii_case(name));
        self.catalog.saved_places.push(places::SavedPlace {
            name: name.into(),
            at,
            radius,
            private,
        });
        self.record_catalog(before, "save place");
        self.catalog.invalidate_queries();
        self.catalog_dirty = true;
        self.save_now(cx);
        cx.notify();
    }

    pub(crate) fn confirm_move_pin(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.map.pending.take()
            && pending.generation == self.generation
        {
            self.place_photos(&pending.ids, Some(pending.at), cx);
        }
    }

    fn map_click(&mut self, pin: &Cluster, modifiers: gpui_pre::Modifiers, cx: &mut Context<Self>) {
        let first = pin.ids[0];
        if modifiers.shift || modifiers.platform || modifiers.control {
            let ids = self
                .selected_photos()
                .into_iter()
                .chain(pin.ids.iter().copied());
            self.selection = crate::selection::Selection::from_photos(ids);
        } else {
            self.selection = crate::selection::Selection::from_photos(pin.ids.iter().copied());
        }
        self.activate(first, cx);
        self.reveal_pending = true;
        cx.notify();
    }

    fn map_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        let at = event.position;
        if event.button == MouseButton::Right {
            let (x, y) = self.map.viewport().world_at(at);
            self.map.menu_at = Some(unproject(x, y));
            self.open_menu(MenuTarget::Map, at, window, cx);
            return;
        }
        if event.click_count >= 2 {
            if let Some(pin) = self.map.hit(at) {
                let ids = pin.cluster.ids.clone();
                let points: Vec<_> = ids
                    .iter()
                    .filter_map(|&id| self.catalog.photo(id).gps())
                    .collect();
                if points.len() > 1 {
                    let previous_zoom = self.map.zoom;
                    self.map.fit_points(points);
                    if self.map.zoom <= previous_zoom {
                        self.map.zoom_at(at, 2.0);
                    }
                } else {
                    self.map.zoom_at(at, 2.0);
                }
            } else {
                self.map.zoom_at(at, 2.0);
            }
            self.map.gesture = None;
            cx.notify();
            return;
        }
        self.map.gesture = Some(Gesture {
            from: at,
            center: self.map.center,
            pin: self.map.hit(at).map(|pin| pin.cluster.ids.clone()),
            moved: false,
        });
    }

    fn map_mouse_move(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(drag) = &mut self.map.gesture {
            let delta = at - drag.from;
            drag.moved |= delta.x.as_f32().abs() + delta.y.as_f32().abs() > 5.0;
            if drag.moved && drag.pin.is_none() {
                let scale = 256.0 * 2_f64.powf(f64::from(self.map.zoom));
                self.map.center = (
                    (drag.center.0 - f64::from(delta.x.as_f32()) / scale).rem_euclid(1.0),
                    (drag.center.1 - f64::from(delta.y.as_f32()) / scale).clamp(0.0, 1.0),
                );
                cx.notify();
            }
            return;
        }
        let hover = self.map.hit(at).map(|pin| pin.cluster.ids[0]);
        if self.map.hover != hover {
            self.map.hover = hover;
            cx.notify();
        }
    }

    fn map_mouse_up(
        &mut self,
        at: Point<Pixels>,
        modifiers: gpui_pre::Modifiers,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.map.gesture.take() else {
            return;
        };
        let Some(ids) = drag.pin else { return };
        if drag.moved {
            if self.map.bounds.get().contains(&at) {
                let (x, y) = self.map.viewport().world_at(at);
                self.map.pending = Some(Pending {
                    generation: self.generation,
                    ids: ids.clone(),
                    at: unproject(x, y),
                });
                self.open_history_dialog(
                    Ask::MoveMapPin,
                    format!("Move {} photos to this location?", ids.len()),
                    cx,
                );
            }
        } else if let Some(pin) = self.map.hit(at) {
            let cluster = pin.cluster.clone();
            self.map_click(&cluster, modifiers, cx);
        }
    }

    fn map_zoom(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.map.zoom_at(self.map.bounds.get().center(), delta);
        cx.notify();
    }

    fn choose_map_result(&mut self, found: Match, cx: &mut Context<Self>) {
        self.map.center = project(found.at);
        self.map.zoom = f32::from(found.zoom);
        self.map.fit = false;
        self.map.results.clear();
        self.map.query = found.title.clone();
        if let Some(field) = &self.map.search {
            field.update(cx, |field, cx| field.set_value(found.title.clone(), cx));
        }
        self.map.recent.retain(|p| p.name != found.title);
        self.map.recent.insert(
            0,
            places::SavedPlace {
                name: found.title,
                at: found.at,
                radius: 1.0,
                private: false,
            },
        );
        self.map.recent.truncate(8);
        cx.notify();
    }

    fn prepare_map(&mut self) {
        let order = self.visible_order();
        let revision = self.catalog.revision();
        if self
            .map
            .filmstrip
            .as_ref()
            .is_some_and(|(previous, _)| !Rc::ptr_eq(previous, &order))
        {
            self.map.filmstrip = None;
        }
        if self.map.index.as_ref().is_none_or(|index| {
            index.generation != self.generation
                || index.revision != revision
                || !Rc::ptr_eq(&index.order, &order)
        }) {
            let points = order
                .iter()
                .filter_map(|&id| Some(MapPoint::new(id, self.catalog.photo(id).gps()?)))
                .collect();
            self.map.index = Some(Index {
                generation: self.generation,
                revision,
                order,
                points,
                levels: HashMap::new(),
            });
        }
        if self.map.fit && self.map.bounds.get().size.width > px(0.0) {
            self.map.fit_points(
                self.map
                    .index
                    .as_ref()
                    .unwrap()
                    .points
                    .iter()
                    .map(|point| point.gps)
                    .collect::<Vec<_>>(),
            );
            self.map.fit = false;
        }
        let view = self.map.viewport();
        let cells = 1 << (view.scale / 68.0).max(1.0).log2().floor() as u32;
        let selection_revision = self.selection.revision();
        let refresh_selection = self
            .map
            .index
            .as_ref()
            .unwrap()
            .levels
            .get(&cells)
            .and_then(|level| level.selected.as_ref())
            .is_none_or(|(revision, _)| *revision != selection_revision);
        let selected_ids = refresh_selection.then(|| self.selected_order());
        let index = self.map.index.as_mut().unwrap();
        if index.levels.len() >= 5 && !index.levels.contains_key(&cells) {
            index.levels.clear();
        }
        let level = index
            .levels
            .entry(cells)
            .or_insert_with(|| ClusterLevel::new(&index.points, cells));
        if let Some(ids) = selected_ids {
            let cells = ids
                .iter()
                .filter_map(|id| level.by_photo.get(id).copied())
                .collect();
            level.selected = Some((selection_revision, cells));
        }
        let selected = &level.selected.as_ref().unwrap().1;
        let (left, top) = view.world_at(view.bounds.origin);
        let (right, bottom) = view.world_at(view.bounds.bottom_right());
        let range = |a: f64, b: f64| {
            ((a * f64::from(cells)).floor() as i32 - 1)
                ..=((b * f64::from(cells)).floor() as i32 + 1)
        };
        let mut seen = HashSet::new();
        let mut pins = Vec::new();
        for x in range(left, right) {
            for y in range(top, bottom) {
                let key = (x.rem_euclid(cells), y);
                if !seen.insert(key) {
                    continue;
                }
                let Some(cluster) = level.clusters.get(&key) else {
                    continue;
                };
                let position = view.point(cluster.x, cluster.y);
                if view.bounds.contains(&position) {
                    pins.push(Pin {
                        cluster: cluster.clone(),
                        position,
                        selected: selected.contains(&key),
                    });
                }
            }
        }
        self.map.pins = pins;
    }

    pub(crate) fn render_map(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let t = theme(cx);
        if self.map.search.is_none() {
            let search = cx.new(|cx| {
                TextField::new(cx)
                    .with_label("Find a place")
                    .with_placeholder("City, region, country or coordinates")
            });
            cx.subscribe(
                &search,
                |app, field, _: &mkit::text_field::InputChanged, cx| {
                    let text = field.read(cx).text().to_owned();
                    if text != app.map.query {
                        let mut local = app.catalog.saved_places.clone();
                        local.extend(
                            app.map
                                .recent
                                .iter()
                                .filter(|recent| {
                                    !app.catalog
                                        .saved_places
                                        .iter()
                                        .any(|p| p.name == recent.name)
                                })
                                .cloned(),
                        );
                        app.map.results = places::search(&text, &local);
                        app.map.query = text;
                        cx.notify();
                    }
                },
            )
            .detach();
            self.map.search = Some(search);
        }
        self.prepare_map();
        self.update_gpx_preview(cx);
        let view = self.map.viewport();
        let base = base_map();
        let tiles = self.visible_map_tiles(view.center, view.scale, view.bounds.size, cx);
        let drop = cx.listener(|app, dragged: &DraggedPhotos, window, cx| {
            let (x, y) = app.map.viewport().world_at(window.mouse_position());
            app.place_photos(&dragged.ids, Some(unproject(x, y)), cx);
        });
        let marker_data = self.map.pins.clone();
        let pins: Vec<_> = marker_data
            .iter()
            .map(|pin| {
                let cluster = &pin.cluster;
                let first = cluster.ids[0];
                let at = view.local(pin.position);
                let image = (cluster.ids.len() == 1)
                    .then(|| self.thumb(first, cx))
                    .flatten();
                let label = if cluster.ids.len() == 1 {
                    self.catalog.photo(first).name.clone()
                } else {
                    format!("{} photos", cluster.ids.len())
                };
                let count = cluster.ids.len();
                div()
                    .id(("map-pin", first))
                    .absolute()
                    .left(at.x - px(19.0))
                    .top(at.y - px(19.0))
                    .size(px(38.0))
                    .rounded(px(12.0))
                    .border_2()
                    .border_color(if pin.selected {
                        t.colors.accent
                    } else {
                        p.text
                    })
                    .bg(p.elevated)
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .debug_selector(move || format!("map-pin-{first}"))
                    .role(gpui_pre::accesskit::Role::Button)
                    .aria_label(label)
                    .children(image.map(|image| {
                        img(image)
                            .size_full()
                            .object_fit(gpui_pre::ObjectFit::Cover)
                    }))
                    .when(count > 1, |pin| pin.child(count.to_string()))
                    .when_some(cluster.direction, |pin, direction| {
                        const ARROWS: [&str; 8] = ["↑", "↗", "→", "↘", "↓", "↙", "←", "↖"];
                        pin.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .right_0()
                                .bg(p.background)
                                .child(ARROWS[((direction / 45.0).round() as usize) % 8]),
                        )
                    })
            })
            .collect();
        let hover = self.map.hover.and_then(|id| {
            marker_data
                .iter()
                .find(|pin| pin.cluster.ids[0] == id && pin.cluster.ids.len() > 1)
        });
        let track_preview: Vec<_> = self
            .map
            .gpx
            .preview
            .iter()
            .filter_map(|&(_, at, _)| {
                let (x, y) = project(at);
                let anchor = view.point(x, y);
                view.bounds.contains(&anchor).then_some(view.local(anchor))
            })
            .collect();
        let preview = hover.map(|pin| {
            let at = view.local(pin.position);
            div()
                .absolute()
                .left((at.x - px(72.0)).max(px(8.0)))
                .top((at.y - px(65.0)).max(px(8.0)))
                .p(px(3.0))
                .rounded(px(t.radii.small))
                .bg(p.background)
                .flex()
                .gap(px(2.0))
                .children(pin.cluster.ids.iter().take(6).filter_map(|&id| {
                    self.thumb(id, cx).map(|image| {
                        img(image)
                            .size(px(40.0))
                            .object_fit(gpui_pre::ObjectFit::Cover)
                    })
                }))
        });
        let mut routes = self.map.gpx.paths();
        if self.map.route
            && self.has_photos()
            && let Some(target) = self.photo().capture_time
        {
            let mut route: Vec<_> = self
                .visible_order()
                .iter()
                .filter_map(|&id| {
                    let photo = self.catalog.photo(id);
                    let time = photo.capture_time?;
                    (time.day(self.timeline_starts_at_four)
                        == target.day(self.timeline_starts_at_four))
                    .then(|| photo.gps().map(|at| (time.order_seconds(), at)))
                    .flatten()
                })
                .collect();
            route.sort_unstable_by_key(|(time, _)| *time);
            let begin = route.first().map_or(0, |pt| pt.0);
            let span = route.last().map_or(1, |pt| (pt.0 - begin).max(1));
            routes.push(
                route
                    .into_iter()
                    .map(|(time, at)| (at, (time - begin) as f32 / span as f32))
                    .collect(),
            );
        }
        let stored_bounds = self.map.bounds.clone();
        let layout_app = cx.weak_entity();
        let input_app = cx.weak_entity();
        let places_on_map = self.catalog.saved_places.clone();
        let center = view.center;
        let scale = view.scale;
        let base_layer = canvas(
            move |bounds, window, cx| {
                if stored_bounds.replace(bounds) != bounds {
                    let app = layout_app.clone();
                    cx.defer(move |cx| {
                        app.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
                window.insert_hitbox(bounds, gpui_pre::HitboxBehavior::Normal)
            },
            move |bounds, hit, window, _| {
                let view = Viewport {
                    bounds,
                    center,
                    scale,
                };
                if let Some(base) = base {
                    window.paint_quad(fill(bounds, gpui_pre::rgb(0x708d9a)));
                    let mid = bounds.center();
                    for column in -1..=1 {
                        let origin = mid
                            + point(
                                px(((f64::from(column) - center.0) * scale) as f32),
                                px((-center.1 * scale) as f32),
                            );
                        let world = Bounds::new(origin, size(px(scale as f32), px(scale as f32)));
                        window
                            .paint_image(bounds, world, Default::default(), base.clone(), 0, false)
                            .ok();
                    }
                }
                for tile in tiles {
                    let at = view.point(tile.x + tile.width * 0.5, tile.y + tile.width * 0.5);
                    let edge = px((tile.width * scale) as f32);
                    let tile_bounds =
                        Bounds::new(at - point(edge / 2.0, edge / 2.0), size(edge, edge));
                    window
                        .paint_image(
                            bounds,
                            tile_bounds,
                            Default::default(),
                            tile.image,
                            0,
                            false,
                        )
                        .ok();
                }
                for place in places_on_map {
                    let (x, y) = project(place.at);
                    let at = view.point(x, y);
                    let radius = (place.radius
                        / (40_075.0 * place.at.lat.to_radians().cos().max(0.09))
                        * scale)
                        .clamp(3.0, 5000.0) as f32;
                    if !bounds.intersects(&Bounds::new(
                        at - point(px(radius), px(radius)),
                        size(px(radius * 2.0), px(radius * 2.0)),
                    )) {
                        continue;
                    }
                    let mut outline = gpui_pre::PathBuilder::stroke(px(2.0));
                    for i in 0..=32 {
                        let angle = i as f32 * std::f32::consts::TAU / 32.0;
                        let dot = at + point(px(radius * angle.cos()), px(radius * angle.sin()));
                        if i == 0 {
                            outline.move_to(dot);
                        } else {
                            outline.line_to(dot);
                        }
                    }
                    if let Ok(path) = outline.build() {
                        window.paint_path(
                            path,
                            if place.private {
                                gpui_pre::rgb(0xec7e58)
                            } else {
                                gpui_pre::rgb(0x4c87bc)
                            },
                        );
                    }
                }
                for route in routes {
                    for pair in route.windows(2) {
                        let (a, b) = (project(pair[0].0), project(pair[1].0));
                        let (start, end) = (view.point(a.0, a.1), view.point(b.0, b.1));
                        if (start.x - end.x).as_f32().abs() > scale as f32 / 2.0
                            || start.x.min(end.x) > bounds.right()
                            || start.x.max(end.x) < bounds.left()
                            || start.y.min(end.y) > bounds.bottom()
                            || start.y.max(end.y) < bounds.top()
                        {
                            continue;
                        }
                        let mut path = gpui_pre::PathBuilder::stroke(px(3.0));
                        path.move_to(start);
                        path.line_to(end);
                        if let Ok(path) = path.build() {
                            window.paint_path(
                                path,
                                gpui_pre::hsla(0.55 + pair[0].1 * 0.35, 0.8, 0.5, 0.88),
                            );
                        }
                    }
                }
                let app = input_app.clone();
                let capture = hit.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && capture.is_hovered_at(event.position, window)
                    {
                        app.update(cx, |app, cx| app.map_mouse_down(event, window, cx))
                            .ok();
                    }
                });
                let app = input_app.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble
                        && (bounds.contains(&event.position) || event.pressed_button.is_some())
                    {
                        app.update(cx, |app, cx| app.map_mouse_move(event.position, cx))
                            .ok();
                    }
                });
                let app = input_app.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        app.update(cx, |app, cx| {
                            app.map_mouse_up(event.position, event.modifiers, cx)
                        })
                        .ok();
                    }
                });
                let app = input_app.clone();
                let scroll = hit.clone();
                window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && scroll.should_handle_scroll(window) {
                        let delta = match event.delta {
                            ScrollDelta::Lines(value) => value.y * 0.3,
                            ScrollDelta::Pixels(value) => value.y.as_f32() / 160.0,
                        };
                        app.update(cx, |app, cx| {
                            app.map.zoom_at(event.position, delta);
                            cx.notify();
                        })
                        .ok();
                        cx.stop_propagation();
                    }
                });
                #[cfg(target_os = "macos")]
                window.on_mouse_event(move |event: &gpui_pre::PinchEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && hit.is_hovered_at(event.position, window)
                    {
                        input_app
                            .update(cx, |app, cx| {
                                app.map.zoom_at(event.position, event.delta * 2.0);
                                cx.notify();
                            })
                            .ok();
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0();

        let nearest_city_labels = city_labels(view, self.map.zoom);

        let lat = unproject(view.center.0, view.center.1).lat;
        let km = 40_075.0 * lat.to_radians().cos() / view.scale * 90.0;
        let region = self.prefs.region();
        let scale_label = format!("≈{}", region.distance_label(km));
        let altitude = self.has_photos().then(|| self.photo().gps()).flatten()
            .and_then(|gps| gps.altitude)
            .map(|height| format!("Altitude {}", region.altitude_label(height)));
        let results = self.map.results.clone();
        let saved = self.catalog.saved_places.clone();
        let btn = |label: &'static str| {
            Button::new(label)
                .id(ui::id(label))
                .size(ButtonSize::Small)
                .variant(Variant::Secondary)
        };
        let untagged = self.map.untagged;
        let online = self.online_map_tiles();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let offline = self.network.work_offline();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let offline = false;
        let show_route = self.map.route;
        let attribution = self.map_attribution();

        div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(t.spacing.xsmall))
                    .px(px(t.spacing.small))
                    .child(div().w(px(235.0)).child(self.map.search.clone().unwrap()))
                    .child(
                        btn("Zoom in").on_click(cx.listener(|app, _, _, cx| app.map_zoom(1.0, cx))),
                    )
                    .child(
                        btn("Zoom out")
                            .on_click(cx.listener(|app, _, _, cx| app.map_zoom(-1.0, cx))),
                    )
                    .child(btn("Fit photos").on_click(cx.listener(|app, _, _, cx| {
                        app.map.fit = true;
                        cx.notify();
                    })))
                    .child(
                        btn(if untagged { "Show all" } else { "Untagged" })
                            .on_click(cx.listener(|app, _, _, cx| app.toggle_untagged_map(cx))),
                    )
                    .child(
                        btn(if show_route {
                            "Hide route"
                        } else {
                            "Day route"
                        })
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.map.route = !app.map.route;
                            cx.notify();
                        })),
                    )
                    .child(
                        btn("GPX…")
                            .on_click(cx.listener(|app, _, window, cx| app.open_gpx(window, cx))),
                    )
                    .child(btn("Suggest locations").on_click(
                        cx.listener(|app, _, _, cx| app.suggest_map_locations(false, cx)),
                    ))
                    .child(
                        btn(if offline {
                            "Online detail paused…"
                        } else if online {
                            "Online detail on"
                        } else {
                            "Online detail…"
                        })
                        .on_click(cx.listener(|app, _, _, cx| app.toggle_map_online(cx))),
                    )
                    .child(
                        btn("Tile source…")
                            .on_click(cx.listener(|app, _, _, cx| app.configure_map_tiles(cx))),
                    )
                    .child(btn("Tile archive…").on_click(
                        cx.listener(|app, _, window, cx| app.open_map_archive(window, cx)),
                    )),
            )
            .when(!results.is_empty(), |e| {
                e.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(t.spacing.xsmall))
                        .px(px(t.spacing.small))
                        .children(results.into_iter().map(|found| {
                            Button::new(format!("{} · {}", found.title, found.detail))
                                .id(ui::id(&format!("map-result-{}", found.title)))
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.choose_map_result(found.clone(), cx)
                                }))
                        })),
                )
            })
            .when(!saved.is_empty(), |e| {
                e.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(t.spacing.xsmall))
                        .px(px(t.spacing.small))
                        .children(saved.into_iter().map(|place| {
                            let label = if place.private {
                                format!("At {} · Private", place.name)
                            } else {
                                format!("At {}", place.name)
                            };
                            Button::new(label)
                                .id(ui::id(&format!("map-place-{}", place.name)))
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.map.center = project(place.at);
                                    app.map.zoom = app.map.zoom.max(12.0);
                                    app.place_photos(&app.selected_photos(), Some(place.at), cx);
                                    cx.notify();
                                }))
                        })),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(100.0))
                    .overflow_hidden()
                    .bg(p.surface)
                    .id("map-viewport")
                    .debug_selector(|| "map-viewport".into())
                    .drag_over::<DraggedPhotos>(|style, _, _, _| {
                        style.border_2().border_color(gpui_pre::rgb(0x77c6ff))
                    })
                    .on_drop(drop)
                    .child(base_layer)
                    .children(nearest_city_labels.into_iter().map(|(name, at)| {
                        div()
                            .absolute()
                            .left(at.x)
                            .top(at.y)
                            .text_size(px(11.0))
                            .px(px(3.0))
                            .rounded(px(2.0))
                            .bg(gpui_pre::rgba(0xf4f5edda))
                            .text_color(gpui_pre::rgb(0x26333c))
                            .child(name)
                    }))
                    .children(track_preview.into_iter().map(|at| {
                        div()
                            .absolute()
                            .left(at.x - px(5.0))
                            .top(at.y - px(5.0))
                            .size(px(10.0))
                            .rounded_full()
                            .bg(gpui_pre::rgb(0x44d8be))
                            .border_1()
                            .border_color(p.background)
                    }))
                    .children(pins)
                    .children(preview)
                    .child(
                        div()
                            .absolute()
                            .bottom(px(10.0))
                            .left(px(10.0))
                            .bg(p.background)
                            .px(px(6.0))
                            .child(
                                div()
                                    .w(px(90.0))
                                    .border_b_2()
                                    .border_color(p.text)
                                    .child(scale_label),
                            )
                            .children(altitude.map(|label| {
                                div().text_size(px(t.typography.caption)).child(label)
                            })),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom(px(10.0))
                            .right(px(10.0))
                            .bg(p.background)
                            .px(px(6.0))
                            .text_size(px(t.typography.caption))
                            .child(attribution),
                    )
                    .when(
                        self.map
                            .index
                            .as_ref()
                            .is_some_and(|index| index.points.is_empty()),
                        |e| {
                            e.child(
                                div()
                                    .absolute()
                                    .top(px(10.0))
                                    .left(px(10.0))
                                    .bg(p.background)
                                    .p(px(6.0))
                                    .child(EMPTY_BOX),
                            )
                        },
                    ),
            )
            .children(self.render_gpx_controls(cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mercator_round_trip_and_cluster_partition() {
        let points: Vec<_> = (0..50_000)
            .map(|id| {
                let gps = Gps::new(
                    40.0 + (id % 500) as f64 / 1000.0,
                    -10.0 + (id / 500) as f64 / 1000.0,
                )
                .unwrap();
                let world = project(gps);
                assert!(gps.distance(unproject(world.0, world.1)) < 1e-8);
                MapPoint::new(id, gps)
            })
            .collect();
        let overview = ClusterLevel::new(&points, 8);
        let detail = ClusterLevel::new(&points, 32_768);
        assert_eq!(
            overview
                .clusters
                .values()
                .map(|pin| pin.ids.len())
                .sum::<usize>(),
            50_000
        );
        assert!(detail.clusters.len() > overview.clusters.len());
    }
}

impl Laika {
    #[cfg(test)]
    pub(crate) fn map_view_center(&self) -> (f64, f64) {
        self.map.center
    }

    #[cfg(test)]
    pub(crate) fn selected_map_pin(&self, id: PhotoId) -> Option<Point<Pixels>> {
        self.map
            .pins
            .iter()
            .find(|pin| pin.selected && pin.cluster.ids.contains(&id))
            .map(|pin| pin.position)
    }

    pub(crate) fn show_map_filmstrip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_map_filmstrip(cx);
        window.focus(&self.focus, cx);
    }

    pub(crate) fn has_location_copy(&self) -> bool {
        self.map.copy.is_some()
    }

    pub(crate) fn copy_photo_location(&mut self, id: PhotoId) {
        self.map.copy = self.catalog.photo(id).gps();
    }

    pub(crate) fn untagged_filmstrip(&mut self, order: &Rc<[PhotoId]>) -> Rc<[PhotoId]> {
        if let Some((previous, ids)) = &self.map.filmstrip
            && Rc::ptr_eq(previous, order)
        {
            return ids.clone();
        }
        let ids: Rc<[_]> = order
            .iter()
            .copied()
            .filter(|&id| self.catalog.photo(id).gps().is_none())
            .collect();
        self.map.filmstrip = Some((order.clone(), ids.clone()));
        ids
    }

    fn toggle_untagged_map(&mut self, cx: &mut Context<Self>) {
        self.map.untagged = !self.map.untagged;
        self.map.filmstrip = None;
        self.reveal_pending = true;
        cx.notify();
    }

    pub(crate) fn suggest_map_locations(&mut self, entire_event: bool, cx: &mut Context<Self>) {
        let mut ids = self.selected_photos();
        if entire_event && self.has_photos() {
            ids = self
                .timeline_event_index()
                .members_of(self.selected)
                .unwrap_or_default();
        }
        self.suggest_locations_for(&ids, cx);
    }

    pub(crate) fn suggest_locations_for(&mut self, ids: &[PhotoId], cx: &mut Context<Self>) {
        if !SUPPORTED || ids.is_empty() {
            return;
        }
        let events = self.timeline_event_index();
        let references: Vec<_> = self
            .catalog
            .photos()
            .iter()
            .filter_map(|p| {
                Some((
                    p.capture_time?.order_seconds(),
                    p.gps()?,
                    events.index(p.id),
                ))
            })
            .collect();
        let mut references = references;
        references.sort_unstable_by_key(|(time, _, _)| *time);
        let mut in_events = HashMap::<_, Vec<(i64, Gps)>>::new();
        for &(time, gps, event) in &references {
            if let Some(event) = event {
                in_events.entry(event).or_default().push((time, gps));
            }
        }
        let edits: Vec<_> = ids
            .iter()
            .copied()
            .filter_map(|id| {
                let photo = self.catalog.photo(id);
                if photo.gps().is_some() {
                    return None;
                }
                let time = photo.capture_time?.order_seconds();
                let index = references.partition_point(|(other, _, _)| *other < time);
                let quick = references
                    .get(index)
                    .into_iter()
                    .chain(index.checked_sub(1).and_then(|i| references.get(i)))
                    .min_by_key(|(other, _, _)| time.abs_diff(*other))
                    .filter(|(other, _, _)| time.abs_diff(*other) <= 900)
                    .map(|(_, gps, _)| *gps);
                let suggested = quick.or_else(|| {
                    let within = in_events.get(&events.index(id)?)?;
                    let ix = within.partition_point(|(other, _)| *other < time);
                    within
                        .get(ix)
                        .into_iter()
                        .chain(ix.checked_sub(1).and_then(|i| within.get(i)))
                        .min_by_key(|(other, _)| time.abs_diff(*other))
                        .map(|(_, gps)| *gps)
                })?;
                Some((id, Some(suggested)))
            })
            .collect();
        if edits.is_empty() {
            self.show_notice("No nearby located photos for this selection", cx);
            return;
        }
        let count = edits.len();
        self.map.pending_suggestions = Some((self.generation, edits));
        self.open_history_dialog(Ask::SuggestMapLocations, format!(
            "Use the nearest located capture in the same event or within 15 minutes for {count} untagged photos?"
        ), cx);
    }

    pub(crate) fn confirm_map_suggestions(&mut self, cx: &mut Context<Self>) {
        if let Some((generation, mut edits)) = self.map.pending_suggestions.take()
            && generation == self.generation
        {
            edits.retain(|(id, _)| {
                self.catalog.contains(*id) && self.catalog.photo(*id).gps().is_none()
            });
            let count =
                self.apply_locations(&edits, Provenance::Copied, "apply location suggestions", cx);
            self.show_notice(format!("Placed {count} photos"), cx);
        }
    }
}

#[derive(Clone)]
pub(crate) struct PlaceRow {
    pub path: String,
    pub title: String,
    pub count: usize,
    pub depth: usize,
}

impl Laika {
    pub(crate) fn places_rows(&mut self) -> Vec<(PlaceRow, bool)> {
        let revision = self.catalog.revision();
        if self
            .map
            .place_tree
            .as_ref()
            .is_none_or(|(generation, before, _)| {
                *generation != self.generation || *before != revision
            })
        {
            let mut counts = std::collections::BTreeMap::<String, PlaceRow>::new();
            for photo in self.catalog.photos() {
                let names = places::names_of(photo);
                for (depth, title) in names.iter().enumerate() {
                    let path = names[..=depth].join(" › ");
                    counts
                        .entry(path.clone())
                        .and_modify(|row| row.count += 1)
                        .or_insert(PlaceRow {
                            path,
                            title: title.clone(),
                            count: 1,
                            depth,
                        });
                }
            }
            let mut children = HashMap::<String, Vec<PlaceRow>>::new();
            for row in counts.into_values() {
                let parent = row
                    .path
                    .rsplit_once(" › ")
                    .map(|(parent, _)| parent)
                    .unwrap_or_default()
                    .to_owned();
                children.entry(parent).or_default().push(row);
            }
            self.map.place_tree = Some((self.generation, revision, children));
        }
        fn rows(
            parent: &str,
            children: &HashMap<String, Vec<PlaceRow>>,
            open: &HashSet<String>,
            result: &mut Vec<(PlaceRow, bool)>,
        ) {
            for row in children.get(parent).into_iter().flatten() {
                result.push((row.clone(), children.contains_key(&row.path)));
                if open.contains(&row.path) {
                    rows(&row.path, children, open, result);
                }
            }
        }
        let mut result = Vec::new();
        rows(
            "",
            &self.map.place_tree.as_ref().unwrap().2,
            &self.map.place_branches,
            &mut result,
        );
        result
    }

    pub(crate) fn map_saved_place_menu(&self, index: usize) -> Vec<MenuItem> {
        let Some(place) = self.catalog.saved_places.get(index) else {
            return Vec::new();
        };
        vec![
            MenuItem::new(
                "at-place",
                format!("Place selected photos at {}", place.name),
            )
            .disabled(!self.has_photos()),
            MenuItem::new(
                "private",
                if place.private {
                    "Make Place Public"
                } else {
                    "Mark as Private"
                },
            ),
            MenuItem::new("remove-place", "Remove Saved Place"),
        ]
    }

    pub(crate) fn saved_place_action(
        &mut self,
        index: usize,
        action: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(place) = self.catalog.saved_places.get(index) else {
            return;
        };
        if action == "at-place" {
            self.place_photos(&self.selected_photos(), Some(place.at), cx);
            return;
        }
        let before = self.catalog_before();
        let label = match action {
            "private" => {
                self.catalog.saved_places[index].private = !place.private;
                "change place privacy"
            }
            "remove-place" => {
                self.catalog.saved_places.remove(index);
                "remove saved place"
            }
            _ => return,
        };
        self.record_catalog(before, label);
        self.catalog.invalidate_queries();
        self.catalog_dirty = true;
        self.save_now(cx);
        cx.notify();
    }

    pub(crate) fn accept_suggested_names(&mut self, ids: &[PhotoId], cx: &mut Context<Self>) {
        let names: HashMap<_, _> = ids
            .iter()
            .filter_map(|&id| {
                let photo = self.catalog.photo(id);
                Some((
                    id,
                    places::Suggestion::at(photo.gps()?, &self.catalog.saved_places),
                ))
            })
            .collect();
        let ids: Vec<_> = names.keys().copied().collect();
        self.mark_photos(&ids, "accept place names", None, cx, |photo| {
            let suggestion = &names[&photo.id];
            suggestion.apply(photo);
            photo.place_suggestion = Some(Box::new(suggestion.clone()));
        });
        self.sync_metadata(cx);
    }
}

pub(crate) fn mini_map(at: Gps) -> impl IntoElement {
    let base = base_map();
    let (x, y) = project(at);
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            if let Some(base) = base {
                let scale = px(30_000.0);
                let origin = bounds.center() - point(scale * x as f32, scale * y as f32);
                window
                    .paint_image(
                        bounds,
                        Bounds::new(origin, size(scale, scale)),
                        Default::default(),
                        base,
                        0,
                        false,
                    )
                    .ok();
            }
            let pin = Bounds::new(
                bounds.center() - point(px(4.0), px(4.0)),
                size(px(8.0), px(8.0)),
            );
            window.paint_quad(fill(pin, gpui_pre::rgb(0xc73d48)));
        },
    )
    .h(px(75.0))
    .w_full()
}

impl Laika {
    pub(crate) fn go_to_saved_place(&mut self, at: Gps, cx: &mut Context<Self>) {
        self.map.center = project(at);
        self.map.zoom = self.map.zoom.max(12.0);
        self.map.fit = false;
        cx.notify();
    }
}
