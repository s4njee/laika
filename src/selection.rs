//! Which photos are selected. One photo is always the *active* one ("most selected" in
//! Lightroom): the one the inspector, Develop and the loupe show. A selection never goes empty,
//! because every panel describes some photo.
//!
//! The rules are Lightroom's grid rules:
//! - a plain click selects one photo, or, inside a multi-selection, makes that photo active
//!   without dropping the others;
//! - ⌘-click adds or removes a photo;
//! - ⇧-click selects the run from the active photo to the clicked one, in the order shown.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::catalog::PhotoId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    Plain,
    /// ⌘-click.
    Toggle,
    /// ⇧-click.
    Range,
}

#[derive(Clone, Debug, Default)]
pub struct Selection {
    ids: HashSet<PhotoId>,
    revision: u64,
}

static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);

impl Selection {
    pub fn single(id: PhotoId) -> Self {
        Self::from_photos([id])
    }

    pub(crate) fn from_photos(ids: impl IntoIterator<Item = PhotoId>) -> Self {
        Self { ids: ids.into_iter().collect(), revision: NEXT_REVISION.fetch_add(1, Ordering::Relaxed) }
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub fn contains(&self, id: PhotoId) -> bool {
        self.ids.contains(&id)
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// Apply a click on `id`. `active` is updated in place; `visible` is the order on screen.
    pub fn click(&mut self, active: &mut PhotoId, id: PhotoId, click: Click, visible: &[PhotoId]) {
        self.revision = NEXT_REVISION.fetch_add(1, Ordering::Relaxed);
        match click {
            Click::Plain => {
                if !(self.ids.len() > 1 && self.ids.contains(&id)) {
                    self.ids = HashSet::from([id]);
                }
                *active = id;
            }
            Click::Toggle => {
                if !self.ids.contains(&id) {
                    self.ids.insert(id);
                    *active = id;
                } else if self.ids.len() > 1 {
                    self.ids.remove(&id);
                    if *active == id {
                        *active = self.nearest(id, visible);
                    }
                }
            }
            Click::Range => {
                let position = |target: PhotoId| visible.iter().position(|&v| v == target);
                match (position(*active), position(id)) {
                    (Some(a), Some(b)) => {
                        self.ids.extend(visible[a.min(b)..=a.max(b)].iter().copied());
                    }
                    _ => {
                        self.ids.insert(id);
                    }
                }
                *active = id;
            }
        }
    }

    /// The selected photo closest to `from` in the order shown (for when the active one leaves).
    fn nearest(&self, from: PhotoId, visible: &[PhotoId]) -> PhotoId {
        let at = visible.iter().position(|&v| v == from).unwrap_or(0);
        visible
            .iter()
            .enumerate()
            .filter(|(_, id)| self.ids.contains(id))
            .min_by_key(|(i, _)| i.abs_diff(at))
            .map(|(_, &id)| id)
            .or_else(|| self.ids.iter().next().copied())
            .unwrap_or(from)
    }

    pub fn select_all(&mut self, visible: &[PhotoId]) {
        self.revision = NEXT_REVISION.fetch_add(1, Ordering::Relaxed);
        self.ids.extend(visible.iter().copied());
    }

    /// Keep only photos still shown (after the source, filter or search changed). If the active
    /// photo is gone, the nearest remaining one, or the first shown, takes over.
    pub fn retain_visible(&mut self, active: &mut PhotoId, visible: &[PhotoId]) {
        self.revision = NEXT_REVISION.fetch_add(1, Ordering::Relaxed);
        let shown: HashSet<PhotoId> = visible.iter().copied().collect();
        self.ids.retain(|id| shown.contains(id));
        if !self.ids.contains(active) {
            if let Some(&next) = visible.iter().find(|id| self.ids.contains(id)).or(visible.first()) {
                *active = next;
            }
            self.ids.insert(*active);
        }
    }

    /// The selection in the order shown.
    pub fn ordered(&self, visible: &[PhotoId]) -> Vec<PhotoId> {
        visible.iter().copied().filter(|id| self.ids.contains(id)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(s: &Selection) -> Vec<PhotoId> {
        let mut ids: Vec<PhotoId> = s.ids.iter().copied().collect();
        ids.sort();
        ids
    }

    #[test]
    fn clicks_follow_the_grid_rules() {
        let visible: Vec<PhotoId> = (10..20).collect();
        let mut active = 10;
        let mut s = Selection::single(active);
        // ⇧-click selects the run from the active photo, in either direction.
        s.click(&mut active, 14, Click::Range, &visible);
        assert_eq!((sorted(&s), active), (vec![10, 11, 12, 13, 14], 14));
        // ⌘-click adds one that isn't adjacent, and removes one that is selected.
        s.click(&mut active, 18, Click::Toggle, &visible);
        s.click(&mut active, 12, Click::Toggle, &visible);
        assert_eq!((sorted(&s), active), (vec![10, 11, 13, 14, 18], 18));
        // A plain click inside the selection only changes the active photo.
        s.click(&mut active, 11, Click::Plain, &visible);
        assert_eq!((s.len(), active), (5, 11));
        // ⌘-clicking the active photo hands over to its nearest selected neighbour.
        s.click(&mut active, 11, Click::Toggle, &visible);
        assert_eq!((sorted(&s), active), (vec![10, 13, 14, 18], 10));
        // A plain click outside collapses to one.
        s.click(&mut active, 16, Click::Plain, &visible);
        assert_eq!((sorted(&s), active), (vec![16], 16));
        // The last photo can't be deselected.
        s.click(&mut active, 16, Click::Toggle, &visible);
        assert_eq!((sorted(&s), active), (vec![16], 16));
    }

    #[test]
    fn select_all_and_order_follow_what_is_shown() {
        let visible = vec![7, 3, 9, 1];
        let mut s = Selection::single(9);
        s.select_all(&visible);
        assert_eq!(s.ordered(&visible), visible);
        assert_eq!(s.ordered(&[1, 9]), vec![1, 9]);
    }

    #[test]
    fn hidden_photos_leave_the_selection() {
        let mut active = 4;
        let mut s = Selection::single(4);
        s.select_all(&[1, 2, 3, 4, 5]);
        // The active photo is filtered out: the first remaining selected one takes over.
        s.retain_visible(&mut active, &[2, 3, 8]);
        assert_eq!((sorted(&s), active), (vec![2, 3], 2));
        // Nothing selected is shown: the first photo shown is selected.
        s.retain_visible(&mut active, &[8, 9]);
        assert_eq!((sorted(&s), active), (vec![8], 8));
    }
}
