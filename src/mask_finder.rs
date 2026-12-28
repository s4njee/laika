//! Finding what a mask asks for (L27): the subject, the sky, the background, people, an
//! object, and a photo's depth map.
//!
//! A found component says *what* to find; *where* it is, is a coverage map made from the
//! photo's own pixels ([`crate::imaging::detect`]). This file is the app's side of that:
//!
//! - a component without a map (just made, or pasted from another photo, or made for a file
//!   that has since been saved over) is looked up among what has been found before, and
//!   otherwise found in the background, once for each photo and thing;
//! - the map is then written into the photo's masks wherever they wait for it (its settings,
//!   and the history steps and snapshots that hold the same masks), so undo never lands on a
//!   mask that has to be found again;
//! - maps and what they were found for are kept with the catalog, so the next session finds
//!   nothing twice.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}};

use gpui_pre::Context;

use crate::app::Laika;
use crate::catalog::{Origin, Photo, PhotoId, load_source_with_proxies};
use crate::imaging::detect::{self, Detect, Map};
use crate::imaging::masks::{self, MaskSet, Masks, Range, Shape};
use crate::imaging::SourceImage;

/// The long edge of the pixels a detector is given.
pub const DETECT_EDGE: u32 = 1536;
/// What a photo's depth map goes by among the things found for it.
pub const DEPTH: &str = "depth";

/// What is being looked for: a thing in the photo, or the depth map in its file.
#[derive(Clone, Debug, PartialEq)]
enum Wanted {
    Thing(Detect),
    Depth(PathBuf),
}

impl Wanted {
    fn key(&self) -> String {
        match self {
            Wanted::Thing(what) => what.key(),
            Wanted::Depth(_) => DEPTH.into(),
        }
    }
}

pub struct Finder {
    /// Searches under way, by the photo's source stamp and the thing's key.
    running: HashSet<(String, String)>,
    /// Why the last search for a thing came back with nothing.
    pub failed: HashMap<(String, String), String>,
    failed_photos: HashSet<PhotoId>,
    /// The detectors. (Tests put their own here.)
    pub detector: fn(&Detect, &SourceImage) -> Result<Map, String>,
    pub depth: fn(&Path) -> Option<Map>,
    /// The photo and masks last looked through, so a frame with nothing new costs nothing.
    checked: Option<(PhotoId, MaskSet)>,
    /// The system's models have been asked once, so the first real search doesn't wait for them.
    warmed: bool,
}

impl Default for Finder {
    fn default() -> Self {
        Finder { running: HashSet::new(), failed: HashMap::new(), failed_photos: HashSet::new(), detector: detect::detect, depth: detect::depth_in, checked: None, warmed: false }
    }
}

impl Finder {
    pub(crate) fn clear_catalog(&mut self) {
        self.running.clear();
        self.failed.clear();
        self.failed_photos.clear();
        self.checked = None;
    }

    pub fn error(&self, stamp: &str, key: &str) -> Option<&str> {
        self.failed.get(&(stamp.to_string(), key.to_string())).map(String::as_str)
    }

    /// Look through the photo on show again, whatever was looked through before.
    pub fn look_again(&mut self) {
        self.checked = None;
    }
}

/// What a component is waiting for, if anything: the key of the thing, and what to look for.
fn waiting(shape: &Shape, stamp: &str, file: Option<&Path>) -> Option<Wanted> {
    match shape {
        Shape::Detected { what, map, of } if map.is_none() || of != stamp => Some(Wanted::Thing(*what)),
        Shape::Range { range: Range::Depth { .. }, map, of } if map.is_none() || of != stamp => file.map(|f| Wanted::Depth(f.to_path_buf())),
        _ => None,
    }
}

/// The names of active areas whose maps still need to be resolved.
pub(crate) fn unresolved_masks(set: MaskSet, origin: &Origin) -> Vec<String> {
    if set.is_none() { return Vec::new(); }
    let stamp = origin.cache_key();
    set.get().masks.iter().filter(|mask| mask.on && mask.adjust.amount() > 0
        && mask.components.iter().any(|component| match &component.shape {
            Shape::Detected { map, of, .. } | Shape::Range { range: Range::Depth { .. }, map, of } =>
                map.is_none() || *of != stamp,
            _ => false,
        })).map(|mask| mask.name.clone()).collect()
}

pub(crate) fn has_unresolved_masks(photo: &Photo) -> bool {
    !unresolved_masks(photo.settings.masks, &photo.origin).is_empty()
}

fn search(want: Wanted, origin: &Origin, detector: fn(&Detect, &SourceImage) -> Result<Map, String>,
          depth: fn(&Path) -> Option<Map>, proxies: Option<&crate::smart_preview::Proxies>) -> Result<Map, String> {
    match want {
        Wanted::Thing(what) => {
            let edge = if what == Detect::CutoutSubject { detect::CUTOUT_EDGE } else { DETECT_EDGE };
            let (source, _) = load_source_with_proxies(origin, Some(edge), proxies)?;
            detector(&what, &source)
        }
        Wanted::Depth(path) => depth(&path).ok_or_else(|| "This photo's file has no depth map".to_string()),
    }
}

/// `masks` with every waiting component given the map already known for this photo, and
/// every other waiting one marked as waiting for *this* photo (a map from another photo is
/// of no use). Returns what is still to be found.
fn settle(masks: &mut Masks, stamp: &str, file: Option<&Path>) -> Vec<Wanted> {
    let mut wanted: Vec<Wanted> = Vec::new();
    for mask in &mut masks.masks {
        for component in &mut mask.components {
            let Some(want) = waiting(&component.shape, stamp, file) else { continue };
            let known = masks::known_map(stamp, &want.key());
            if let Shape::Detected { map, of, .. } | Shape::Range { map, of, .. } = &mut component.shape {
                *map = known;
                *of = stamp.to_string();
            }
            if known.is_none() && !wanted.contains(&want) {
                wanted.push(want);
            }
        }
    }
    wanted
}

impl Laika {
    /// The first search in a process waits for macOS to load its models (seconds, the very
    /// first time on a Mac). Ask for nothing much when the Masks panel first opens, in the
    /// background, so that wait is over by the time something is asked for in earnest.
    pub(crate) fn warm_detectors(&mut self, cx: &mut Context<Self>) {
        if cfg!(test) || std::mem::replace(&mut self.finder.warmed, true) {
            return;
        }
        cx.background_executor()
            .spawn(async {
                // A light disc on a dark ground: something to look at, at next to no cost.
                let side = 96u32;
                let rgb = (0..side * side)
                    .flat_map(|i| {
                        let (x, y) = ((i % side) as f32 - 48.0, (i / side) as f32 - 48.0);
                        if x.hypot(y) < 28.0 { [220u8, 180, 150] } else { [40, 50, 60] }
                    })
                    .collect();
                let tiny = SourceImage { width: side, height: side, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None };
                let _ = detect::detect(&Detect::Subject, &tiny);
                let _ = detect::detect(&Detect::Person(detect::Part::Whole), &tiny);
            })
            .detach();
    }

    /// What tells one state of a photo's pixels from another: its file, as it was last
    /// written. A found mask belongs to one of these.
    pub fn source_stamp(&self, id: PhotoId) -> String {
        self.catalog.photo(id).origin.cache_key()
    }

    /// See that every found component of `id`'s masks has its map, finding in the
    /// background what has never been found for this photo.
    pub fn ensure_found(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        if !self.catalog.contains(id) {
            return;
        }
        let photo = self.catalog.photo(id);
        let before = photo.settings.masks;
        let needs = |shape: &Shape| matches!(shape, Shape::Detected { .. } | Shape::Range { range: Range::Depth { .. }, .. });
        if before.is_none() || !before.get().masks.iter().any(|m| m.components.iter().any(|c| needs(&c.shape))) {
            return;
        }
        let stamp = self.source_stamp(id);
        let file = match &photo.origin {
            Origin::File { path } | Origin::ApplePhotos { path, .. } => Some(path.clone()),
            Origin::Sample(_) => None,
        };
        let origin = photo.origin.clone();
        let name = photo.name.clone();
        let mut masks = (*before.get()).clone();
        let wanted = settle(&mut masks, &stamp, file.as_deref());
        let after = MaskSet::of(masks);
        if after != before {
            self.replace_masks(id, before, after);
            if let Some((base_id, base)) = &mut self.auto_sync_base
                && *base_id == id && base.masks == before
            {
                base.masks = after;
            }
            if id == self.selected {
                self.request_develop(cx);
            }
            self.save_now(cx);
            cx.notify();
        }
        for want in wanted {
            let key = (stamp.clone(), want.key());
            // One search at a time for a thing, and none again for what wasn't there.
            if self.finder.failed.contains_key(&key) || !self.finder.running.insert(key.clone()) {
                continue;
            }
            let (detector, depth, origin) = (self.finder.detector, self.finder.depth, origin.clone());
            let generation = self.generation;
            let cancel = Arc::new(AtomicBool::new(false));
            let activity = self.start_activity("Find mask", crate::activity::Meter::Unknown(cancel.clone()), cx);
            let name = name.clone();
            let proxies = crate::smart_preview::Proxies::current();
            let job = cx.background_executor().spawn(async move { search(want, &origin, detector, depth, proxies.as_ref()) });
            cx.spawn(async move |this, cx| {
                let result = job.await;
                this.update(cx, |this, cx| {
                    let cancelled = cancel.load(Relaxed);
                    let failures = result.as_ref().err().filter(|_| !cancelled).map(|why| {
                        crate::activity::Failure::new(Some(id), name, why.clone())
                    }).into_iter().collect();
                    let summary = if cancelled { "Mask search cancelled" } else if result.is_ok() { "Mask found" } else { "Mask search failed" };
                    this.finish_activity(activity, summary, failures, None, cx);
                    if this.generation == generation {
                        this.finder.running.remove(&key);
                        if cancelled {
                            this.finder.failed_photos.insert(id);
                            this.finder.failed.insert(key, "Search cancelled. Use Find Again to retry.".into());
                        } else { this.found(id, key, result, cx); }
                    }
                })
                .ok();
            })
            .detach();
            cx.notify();
        }
    }

    pub(crate) fn mask_search_running(&self) -> bool { !self.finder.running.is_empty() }

    pub(crate) fn update_selected_masks(&mut self, cx: &mut Context<Self>) {
        self.update_masks(self.selected_photos(), cx);
    }

    pub(crate) fn retry_failed_masks(&mut self, cx: &mut Context<Self>) {
        let ids = self.catalog.photos().iter().filter(|photo| self.finder.failed_photos.contains(&photo.id))
            .map(|photo| photo.id).collect();
        self.update_masks(ids, cx);
    }

    pub(crate) fn update_masks(&mut self, ids: Vec<PhotoId>, cx: &mut Context<Self>) {
        let mut jobs = Vec::new();
        let mut requested = Vec::new();
        for id in ids.iter().copied().filter(|&id| self.catalog.contains(id)) {
            let photo = self.catalog.photo(id);
            if photo.settings.masks.is_none() { continue; }
            let stamp = photo.origin.cache_key();
            let mut masks = (*photo.settings.masks.get()).clone();
            masks.masks.retain(|mask| mask.on && mask.adjust.amount() > 0);
            for want in settle(&mut masks, &stamp, photo.origin.path()) {
                let key = (stamp.clone(), want.key());
                requested.push((id, key.clone()));
                if self.finder.running.insert(key.clone()) {
                    self.finder.failed.remove(&key);
                    jobs.push((id, key, want, photo.origin.clone(), photo.name.clone()));
                }
            }
        }
        // Also apply maps already on file, including maps shared with virtual copies.
        for &id in &ids {
            self.ensure_found(id, cx);
        }
        if jobs.is_empty() { return; }
        for &id in &ids {
            self.finder.failed_photos.remove(&id);
        }
        let generation = self.generation;
        let detector = self.finder.detector;
        let depth = self.finder.depth;
        let progress = Arc::new(crate::export::Progress::default());
        progress.total.store(jobs.len(), Relaxed);
        let activity = self.start_activity("Update masks", crate::activity::Meter::Files(progress.clone()), cx);
        let worker_progress = progress.clone();
        let work = cx.background_executor().spawn(async move {
            jobs.into_iter().map(|(id, key, want, origin, name)| {
                let result = if worker_progress.cancelled() { None } else {
                    let result = search(want.clone(), &origin, detector, depth, None);
                    worker_progress.done.fetch_add(1, Relaxed);
                    Some(result)
                };
                (id, key, want, name, result)
            }).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = work.await;
            this.update(cx, |this, cx| {
                let mut failures = Vec::new();
                let mut notes = Vec::new();
                let cancelled = progress.cancelled() || this.generation != generation;
                if this.generation == generation {
                    for (id, key, want, name, result) in results {
                        if cancelled {
                            this.finder.failed.insert(key.clone(), "Mask update cancelled. Use Update Masks to retry.".into());
                            this.finder.failed_photos.insert(id);
                        } else {
                            match result {
                                Some(Ok(map)) => masks::learn_map(&key.0, &key.1, masks::put_map(map)),
                                Some(Err(reason)) => {
                                    if matches!(want, Wanted::Thing(Detect::Sky | Detect::Subject | Detect::Background))
                                        && detect::empty_region(&reason)
                                    {
                                        // An empty selection is a finished detection and exports as it looks.
                                        let empty = Map { width: 1, height: 1, data: vec![0] };
                                        masks::learn_map(&key.0, &key.1, masks::put_map(empty));
                                        notes.push(crate::activity::Note { subject: name, detail: reason });
                                    } else {
                                        this.finder.failed.insert(key.clone(), reason.clone());
                                        failures.push(crate::activity::Failure::new(Some(id), name, reason));
                                    }
                                }
                                None => {}
                            }
                        }
                        this.finder.running.remove(&key);
                    }
                    for (id, key) in requested {
                        if this.finder.failed.contains_key(&key) {
                            this.finder.failed_photos.insert(id);
                        }
                    }
                    if !cancelled {
                        for id in ids {
                            this.ensure_found(id, cx);
                        }
                    }
                }
                let summary = if cancelled { "Mask update cancelled".to_string() } else {
                    format!("Masks updated · {} searches found no match · {} failed", notes.len(), failures.len())
                };
                this.activity_notes(activity, notes);
                this.finish_activity(activity, summary, failures, None, cx);
            }).ok();
        }).detach();
    }

    /// A search came back: keep the map as found for this photo and write it into the masks
    /// that wait for it, or say why there is none.
    fn found(&mut self, id: PhotoId, key: (String, String), result: Result<Map, String>, cx: &mut Context<Self>) {
        match result {
            Ok(map) => {
                masks::learn_map(&key.0, &key.1, masks::put_map(map));
                // Every version of the file waits for the same map.
                let versions: Vec<PhotoId> = self.catalog.photos().iter().filter(|p| p.origin.cache_key() == key.0).map(|p| p.id).collect();
                for version in versions {
                    self.ensure_found(version, cx);
                }
                self.finder.look_again();
                // What was found goes to the catalog with the next write: see that there is one,
                // even if the mask that asked has been deleted meanwhile.
                if self.catalog.contains(id) { self.dirty.insert(id); }
                self.save_now(cx);
            }
            Err(message) => {
                self.finder.failed.insert(key, message.clone());
                self.finder.failed_photos.insert(id);
                if id == self.selected {
                    self.show_notice(message, cx);
                }
            }
        }
        cx.notify();
    }

    /// Put `new` wherever photo `id` holds the masks `old`: its settings, its history and its
    /// snapshots. Filling in a map is not an edit, so it makes no history step of its own.
    fn replace_masks(&mut self, id: PhotoId, old: MaskSet, new: MaskSet) {
        let photo = self.catalog.photo_mut(id);
        if photo.settings.masks == old {
            photo.settings.masks = new;
        }
        if let Some(before) = &mut photo.before_settings
            && before.masks == old
        {
            Arc::make_mut(before).masks = new;
        }
        for step in &mut photo.history {
            if step.settings.masks == old {
                step.settings.masks = new;
            }
        }
        for snapshot in &mut photo.snapshots {
            if snapshot.settings.masks == old {
                snapshot.settings.masks = new;
            }
        }
        self.dirty.insert(id);
    }

    /// Every frame: the photo on show gets its found masks looked through when it, or its
    /// masks, are not the ones looked through last (another photo, an undo, a paste).
    pub fn sync_finder(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        let now = (self.selected, self.photo().settings.masks);
        if self.finder.checked != Some(now) {
            self.finder.checked = Some(now);
            self.ensure_found(self.selected, cx);
            // What it filled in is looked through too, so the next frame has nothing to do.
            self.finder.checked = Some((self.selected, self.photo().settings.masks));
        }
    }

    /// Find the selected component's thing afresh, whatever was found before.
    pub fn find_again(&mut self, cx: &mut Context<Self>) {
        let Some((mask, component)) = self.selected_component() else { return };
        let stamp = self.source_stamp(self.selected);
        let mut masks = (*self.masks()).clone();
        let key = match &mut masks.masks[mask].components[component].shape {
            // A stamp no photo has: the map on record is passed over, and a new search made.
            Shape::Detected { what, map, of } => {
                (*map, *of) = (None, String::new());
                what.key()
            }
            Shape::Range { range: Range::Depth { .. }, map, of } => {
                (*map, *of) = (None, String::new());
                DEPTH.to_string()
            }
            _ => return,
        };
        self.finder.failed.remove(&(stamp.clone(), key.clone()));
        masks::forget_map(&stamp, &key);
        let (id, before) = (self.selected, self.photo().settings.masks);
        self.replace_masks(id, before, MaskSet::of(masks));
        self.finder.look_again();
        self.save_now(cx);
        self.request_develop(cx);
        cx.notify();
    }

    /// How a found component stands, for the panel: found, being found, or why not.
    pub fn found_state(&self, shape: &Shape) -> Option<String> {
        let (key, map, of) = match shape {
            Shape::Detected { what, map, of } => (what.key(), map, of),
            Shape::Range { range: Range::Depth { .. }, map, of } => (DEPTH.to_string(), map, of),
            _ => return None,
        };
        let stamp = self.source_stamp(self.selected);
        Some(if map.is_some() && *of == stamp {
            if map.and_then(masks::map).is_some_and(|m| m.width == 1 && m.height == 1 && m.data == [0]) {
                "No matching region".into()
            } else {
                "Found for this photo".into()
            }
        } else if let Some(error) = self.finder.error(&stamp, &key) {
            error.to_string()
        } else {
            "Looking…".into()
        })
    }
}

/// A map every byte of which is `value`; tests and stand-ins use it.
#[cfg(test)]
pub fn flat_map(width: u32, height: u32, value: u8) -> Map {
    Map { width, height, data: vec![value; (width * height) as usize] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::detect::Part;
    use crate::imaging::masks::{Blend, Component, Mask};

    fn mask_of(shapes: Vec<Shape>) -> Masks {
        let components = shapes.into_iter().map(|shape| Component { shape, blend: Blend::Add, invert: false }).collect();
        Masks { masks: vec![Mask { name: "Mask 1".into(), preset: None, on: true, invert: false, components, adjust: Default::default() }] }
    }

    #[test]
    fn a_component_waits_for_a_map_of_its_own_photo() {
        let stamp = "finder-test-photo-a";
        let sky = masks::put_map(flat_map(4, 3, 200));
        masks::learn_map(stamp, &Detect::Sky.key(), sky);
        let mut masks = mask_of(vec![
            // Never found: the sky is on record for this photo, the subject is not.
            Shape::Detected { what: Detect::Sky, map: None, of: String::new() },
            Shape::Detected { what: Detect::Subject, map: None, of: String::new() },
            // Found for another photo (a paste): that map is of no use here.
            Shape::Detected { what: Detect::Person(Part::Hair), map: Some(sky), of: "finder-test-photo-b".into() },
            // A depth range needs the file's depth map; the other ranges need nothing.
            Shape::Range { range: Range::Depth { near: 0.0, far: 0.4, feather: 0.1 }, map: None, of: String::new() },
            Shape::Range { range: Range::Luminance { low: 0.5, high: 1.0, feather: 0.1 }, map: None, of: String::new() },
            Shape::Linear { from: [0.5, 0.1], to: [0.5, 0.6] },
        ]);
        let wanted = settle(&mut masks, stamp, Some(Path::new("/photos/a.heic")));
        assert_eq!(wanted, [Wanted::Thing(Detect::Subject), Wanted::Thing(Detect::Person(Part::Hair)), Wanted::Depth("/photos/a.heic".into())]);
        let shapes: Vec<&Shape> = masks.masks[0].components.iter().map(|c| &c.shape).collect();
        assert_eq!(shapes[0], &Shape::Detected { what: Detect::Sky, map: Some(sky), of: stamp.into() }, "what is on record is used");
        assert_eq!(shapes[2], &Shape::Detected { what: Detect::Person(Part::Hair), map: None, of: stamp.into() }, "another photo's map is let go");
        assert!(matches!(shapes[4], Shape::Range { map: None, of, .. } if of.is_empty()), "a luminance range waits for nothing");
        // Settled once, there is nothing new to do for what is found, and the rest is still wanted.
        let again = settle(&mut masks.clone(), stamp, Some(Path::new("/photos/a.heic")));
        assert_eq!(again, wanted);
        // A photo with no file has no depth map to wait for.
        let mut sample = mask_of(vec![Shape::Range { range: Range::Depth { near: 0.0, far: 0.4, feather: 0.1 }, map: None, of: String::new() }]);
        assert!(settle(&mut sample, "sample-3", None).is_empty());
        // When the file is saved over, its stamp changes, and what was found is wanted again.
        let mut saved = mask_of(vec![Shape::Detected { what: Detect::Sky, map: Some(sky), of: stamp.into() }]);
        assert!(settle(&mut saved.clone(), stamp, None).is_empty());
        assert_eq!(settle(&mut saved, "finder-test-photo-a-saved", None), [Wanted::Thing(Detect::Sky)]);
    }
}
