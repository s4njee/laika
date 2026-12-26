//! Catalog stacks and their presentation in the Library.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

pub(crate) const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));

use gpui_pre::{AnyElement, App, Context, Div, IntoElement, div, prelude::*, px};
use mkit::context_menu::MenuItem;

use crate::shortcuts::Command;
use serde_json::{Value, json};

use crate::app::{Laika, LibraryView, Module};
use crate::catalog::{Catalog, Origin, Photo, PhotoId};
use crate::ui::{palette, theme};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stack {
    /// The first photo is the cover. The rest follow it when expanded.
    pub members: Vec<PhotoId>,
    pub expanded: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Stacks(Vec<Stack>);

impl Stacks {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn containing(&self, id: PhotoId) -> Option<&Stack> {
        self.0.iter().find(|stack| stack.members.contains(&id))
    }

    fn containing_mut(&mut self, id: PhotoId) -> Option<&mut Stack> {
        self.0.iter_mut().find(|stack| stack.members.contains(&id))
    }

    pub fn keep(&mut self, mut keep: impl FnMut(PhotoId) -> bool) {
        for stack in &mut self.0 {
            stack.members.retain(|&id| keep(id));
        }
        self.0.retain(|stack| stack.members.len() > 1);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn merge_catalog(&mut self, incoming: &Self, photos: &HashMap<PhotoId, PhotoId>) {
        let mut by_member: HashMap<_, _> = self.0.iter().enumerate()
            .flat_map(|(index, stack)| stack.members.iter().map(move |id| (*id, index))).collect();
        for stack in &incoming.0 {
            let mut seen = HashSet::new();
            let members: Vec<_> = stack.members.iter().filter_map(|id| photos.get(id).copied())
                .filter(|id| seen.insert(*id)).collect();
            if members.len() < 2 {
                continue;
            }
            let existing: HashSet<_> = members.iter().filter_map(|id| by_member.get(id).copied()).collect();
            if existing.len() > 1 {
                continue; // A transfer must not join two independently managed local stacks.
            }
            if let Some(&index) = existing.iter().next() {
                for id in members {
                    if by_member.insert(id, index).is_none() {
                        self.0[index].members.push(id);
                    }
                }
            } else {
                let index = self.0.len();
                by_member.extend(members.iter().map(|id| (*id, index)));
                self.insert(members, stack.expanded);
            }
        }
    }

    fn insert(&mut self, members: Vec<PhotoId>, expanded: bool) {
        if members.len() > 1 {
            self.0.push(Stack { members, expanded });
        }
    }

    pub fn stack_edit(&mut self, original: PhotoId, edit: PhotoId) {
        if let Some(stack) = self.containing_mut(original) {
            stack.members.push(edit);
            stack.expanded = true;
        } else {
            self.insert(vec![original, edit], true);
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn stack_merge(&mut self, sources: &[PhotoId], result: PhotoId) {
        let mut seen = HashSet::from([result]);
        let mut members = Vec::new();
        for &source in sources {
            let group = self.containing(source).map(|stack| stack.members.as_slice())
                .unwrap_or(std::slice::from_ref(&source));
            members.extend(group.iter().copied().filter(|id| seen.insert(*id)));
        }
        self.keep(|id| !seen.contains(&id));
        members.push(result);
        self.insert(members, true);
    }

    /// Keep the still first and preserve any existing stack membership.
    pub(crate) fn pair_motion(&mut self, still: PhotoId, clip: PhotoId, collapse: bool) -> bool {
        if still == clip || self.containing(clip).is_some() {
            return false;
        }
        if let Some(stack) = self.containing_mut(still) {
            stack.members.push(clip);
        } else {
            self.insert(vec![still, clip], !collapse);
        }
        true
    }

    /// An exported motion pair is a short MOV/MP4 and a unique still with the
    /// same basename in the original source directory.
    pub(crate) fn pair_motion_files<'a>(
        &mut self,
        photos: impl Iterator<Item = (&'a Photo, &'a std::path::Path)>,
        incoming: &HashSet<PhotoId>,
        collapse: bool,
    ) -> bool {
        let mut videos = HashSet::new();
        let mut names: HashMap<_, (Vec<PhotoId>, Vec<PhotoId>)> = HashMap::new();
        for (photo, path) in photos {
            if photo.exif.video.is_some() {
                videos.insert(photo.id);
            }
            if photo.is_virtual_copy() || !matches!(photo.origin, Origin::File { .. }) {
                continue;
            }
            let (Some(folder), Some(stem), Some(extension)) = (
                path.parent(), path.file_stem().and_then(|stem| stem.to_str()),
                path.extension().and_then(|extension| extension.to_str()),
            ) else { continue };
            let extension = extension.to_ascii_lowercase();
            let pair = names.entry((folder, stem.to_lowercase())).or_default();
            if matches!(extension.as_str(), "mov" | "mp4")
                && photo.exif.video.is_some_and(|video| video.duration_ms <= 10_000)
            {
                pair.1.push(photo.id);
            } else if matches!(extension.as_str(), "jpg" | "jpeg" | "heic" | "heif" | "avif") && photo.exif.video.is_none() {
                pair.0.push(photo.id);
            }
        }
        let mut pairs = names.into_values().filter_map(|(stills, clips)| {
            let ([still], [clip]) = (stills.as_slice(), clips.as_slice()) else { return None };
            (incoming.contains(still) || incoming.contains(clip)).then_some((*still, *clip))
        }).collect::<Vec<_>>();
        pairs.sort_unstable();
        let mut changed = false;
        for (still, clip) in pairs {
            if self.containing(still).is_some_and(|stack| stack.members.iter().any(|id| videos.contains(id))) {
                continue;
            }
            changed |= self.pair_motion(still, clip, collapse);
        }
        changed
    }

    /// Pair unstacked file originals by directory and basename. Multiple RAW or JPEG renditions
    /// with the same stem are ambiguous, so only pair when there is one of each.
    pub fn pair_imports<'a>(
        &mut self,
        photos: impl Iterator<Item = (&'a Photo, &'a std::path::Path)>,
        incoming: &HashSet<PhotoId>,
        collapse: bool,
        jpeg_on_top: bool,
    ) -> bool {
        type Pair = (Vec<PhotoId>, Vec<PhotoId>);
        fn side(photo: &Photo, path: &std::path::Path) -> Option<((PathBuf, String), bool)> {
            if photo.is_virtual_copy() || !matches!(photo.origin, Origin::File { .. }) {
                return None;
            }
            let ext = path.extension()?.to_str()?;
            let jpeg = ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg");
            if !jpeg && !crate::imaging::raw::is_raw(path) {
                return None;
            }
            Some((
                (
                    path.parent()?.to_path_buf(),
                    path.file_stem()?.to_str()?.to_lowercase(),
                ),
                jpeg,
            ))
        }
        let existing: HashSet<_> = self
            .0
            .iter()
            .flat_map(|s| s.members.iter().copied())
            .collect();
        let mut by_stem: HashMap<(PathBuf, String), Pair> = HashMap::new();
        for (photo, path) in photos.filter(|(p, _)| !existing.contains(&p.id)) {
            let Some((key, jpeg)) = side(photo, path) else {
                continue;
            };
            let pair = by_stem.entry(key).or_default();
            if jpeg {
                pair.1.push(photo.id);
            } else {
                pair.0.push(photo.id);
            }
        }
        let mut pairs = Vec::new();
        for (raw, jpeg) in by_stem.into_values() {
            if let ([raw], [jpeg]) = (raw.as_slice(), jpeg.as_slice())
                && (incoming.contains(raw) || incoming.contains(jpeg))
            {
                pairs.push(if jpeg_on_top { vec![*jpeg, *raw] } else { vec![*raw, *jpeg] });
            }
        }
        pairs.sort_unstable();
        let changed = !pairs.is_empty();
        for pair in pairs {
            self.insert(pair, !collapse);
        }
        changed
    }

    /// Existing stacks keep their edits and cover. Adjacent unstacked captures join a burst
    /// when the gap is within the requested threshold.
    pub fn group_by_time(&mut self, catalog: &Catalog, ids: &[PhotoId], seconds: u64) -> usize {
        let existing: HashSet<_> = self
            .0
            .iter()
            .flat_map(|s| s.members.iter().copied())
            .collect();
        let mut captures: Vec<_> = ids
            .iter()
            .copied()
            .filter(|id| catalog.contains(*id) && !existing.contains(id))
            .filter_map(|id| Some((catalog.photo(id).capture_time?.order_seconds(), id)))
            .collect();
        captures.sort_unstable();
        captures.dedup();
        let before = self.0.len();
        for burst in captures.chunk_by(|a, b| a.0.abs_diff(b.0) <= seconds) {
            self.insert(burst.iter().map(|&(_, id)| id).collect(), false);
        }
        self.0.len() - before
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn review_groups(&self, order: &[PhotoId]) -> Vec<Vec<PhotoId>> {
        let eligible: HashSet<_> = order.iter().copied().collect();
        let by_member: HashMap<_, _> = self.0.iter()
            .flat_map(|stack| stack.members.iter().map(move |&id| (id, stack)))
            .collect();
        let mut seen = HashSet::new();
        order.iter().filter_map(|&id| {
            if !seen.insert(id) {
                return None;
            }
            let Some(stack) = by_member.get(&id) else { return Some(vec![id]) };
            let members: Vec<_> = stack.members.iter().copied()
                .filter(|id| eligible.contains(id)).collect();
            seen.extend(&members);
            Some(members)
        }).collect()
    }

    pub fn to_json(&self) -> Value {
        Value::Array(
            self.0
                .iter()
                .map(|s| json!({ "photos": s.members, "expanded": s.expanded }))
                .collect(),
        )
    }

    pub fn from_json(value: &Value, contains: impl Fn(PhotoId) -> bool) -> Self {
        let mut seen = HashSet::new();
        let mut stacks = Self::default();
        for row in value.as_array().into_iter().flatten() {
            let mut members: Vec<_> = row["photos"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|id| usize::try_from(id.as_u64()?).ok())
                .filter(|&id| contains(id) && !seen.contains(&id))
                .collect();
            let mut unique = HashSet::new();
            members.retain(|&id| unique.insert(id));
            if members.len() >= 2 {
                seen.extend(members.iter().copied());
                stacks.insert(members, row["expanded"].as_bool().unwrap_or(false));
            }
        }
        stacks
    }

    /// A filtered stack uses the first eligible member as its cover when the true cover is hidden.
    /// Expanding emits the eligible members beside that cover and anchors their Timeline header
    /// to the cover's capture day.
    pub fn project_within(
        &self, input: Vec<PhotoId>, section: impl Fn(PhotoId) -> Option<usize>,
    ) -> (Vec<PhotoId>, HashMap<PhotoId, StackTile>) {
        if self.0.is_empty() {
            return (input, HashMap::new());
        }
        let shown: HashSet<_> = input.iter().copied().collect();
        let mut tiles = HashMap::new();
        let mut covers = HashMap::new();
        for stack in &self.0 {
            let members: Vec<_> = stack
                .members
                .iter()
                .copied()
                .filter(|id| shown.contains(id))
                .collect();
            if let Some((&cover, others)) = members.split_first() {
                if others.is_empty() || others.iter().any(|&id| section(id) != section(cover)) {
                    continue;
                }
                for &id in &members {
                    tiles.insert(
                        id,
                        StackTile {
                            cover,
                            count: members.len(),
                            expanded: stack.expanded,
                        },
                    );
                }
                covers.insert(cover, members);
            }
        }
        let mut order = Vec::with_capacity(input.len());
        for id in input {
            match tiles.get(&id) {
                Some(tile) if id != tile.cover => {}
                Some(tile) if tile.expanded => order.extend(&covers[&id]),
                _ => order.push(id),
            }
        }
        (order, tiles)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StackTile {
    pub cover: PhotoId,
    pub count: usize,
    pub expanded: bool,
}

impl Laika {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn stack_cull_remainders(&mut self, groups: impl Iterator<Item = Vec<PhotoId>>, cx: &mut Context<Self>) {
        let before = self.catalog_before();
        let mut used: HashSet<_> = self.catalog.stacks.0.iter()
            .flat_map(|stack| stack.members.iter().copied()).collect();
        let mut count = 0;
        for mut group in groups {
            group.retain(|&id| !used.contains(&id) && self.catalog.contains(id) && !self.catalog.photo(id).picked());
            if group.len() >= 2 {
                used.extend(&group);
                self.catalog.stacks.insert(group, false);
                count += 1;
            }
        }
        if count > 0 {
            self.finish_stack_edit(before, "stack cull remainders", cx);
        }
        self.show_notice(format!("Created {count} {}", if count == 1 { "stack" } else { "stacks" }), cx);
    }

    pub(crate) fn stack_view(&self) -> bool {
        SUPPORTED
            && self.module == Module::Library
            && self.source != crate::catalog::Source::Similar
            && matches!(self.library_view, LibraryView::Grid | LibraryView::Timeline)
    }

    fn finish_stack_edit(
        &mut self,
        before: Option<crate::undo::CatalogBefore>,
        label: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.catalog.invalidate_queries();
        self.catalog_dirty = true;
        self.timeline = None;
        self.gallery = None;
        self.record_catalog(before, label);
        let order = self.visible_order();
        if !order.contains(&self.selected) {
            let cover = self
                .catalog
                .stacks
                .containing(self.selected)
                .and_then(|stack| stack.members.iter().find(|id| order.contains(id)).copied());
            if let Some(id) = cover.or_else(|| order.first().copied()) {
                self.select(id, cx);
            }
        }
        self.prune_selection(cx);
        self.reveal_pending = true;
        self.save_now(cx);
        cx.notify();
    }

    pub(crate) fn reveal_stack_selection(&mut self, cx: &mut Context<Self>) {
        if self.stack_view() && !self.visible_order().contains(&self.selected) {
            if let Some(id) = self.stack_tile(self.selected).map(|tile| tile.cover) {
                self.select(id, cx);
            }
        }
    }

    pub(crate) fn group_stack(&mut self, cx: &mut Context<Self>) {
        if !self.stack_view() || self.selection.len() < 2 {
            cx.propagate();
            return;
        }
        let selected: Vec<_> = self.selected_photos();
        let before = self.catalog_before();
        let mut members = vec![self.selected];
        let mut used = HashSet::from([self.selected]);
        for id in std::iter::once(self.selected).chain(selected) {
            let group = self
                .catalog
                .stacks
                .containing(id)
                .map(|stack| stack.members.as_slice())
                .unwrap_or(std::slice::from_ref(&id));
            members.extend(group.iter().copied().filter(|id| used.insert(*id)));
        }
        self.catalog.stacks.keep(|id| !used.contains(&id));
        self.catalog.stacks.insert(members, false);
        self.deselect(cx);
        self.finish_stack_edit(before, "group stack", cx);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn stack_similarity_matches(&mut self, ids: Vec<PhotoId>, cx: &mut Context<Self>) {
        if ids.len() < 2 || ids.iter().any(|&id| !self.catalog.contains(id) || self.catalog.stacks.containing(id).is_some()) {
            return;
        }
        let before = self.catalog_before();
        self.catalog.stacks.insert(ids, false);
        self.finish_stack_edit(before, "stack near duplicates", cx);
    }

    pub(crate) fn toggle_stack(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        let before = self.catalog_before();
        let Some(stack) = self.catalog.stacks.containing_mut(id) else {
            return cx.propagate();
        };
        stack.expanded = !stack.expanded;
        let label = if stack.expanded {
            "expand stack"
        } else {
            "collapse stack"
        };
        if !stack.expanded && stack.members.contains(&self.selected) {
            self.deselect(cx);
        }
        self.finish_stack_edit(before, label, cx);
    }

    pub(crate) fn set_stack_top(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        let before = self.catalog_before();
        let Some(stack) = self.catalog.stacks.containing_mut(id) else {
            return;
        };
        if stack.members[0] == id {
            return;
        }
        stack.members.retain(|&member| member != id);
        stack.members.insert(0, id);
        self.finish_stack_edit(before, "set stack cover", cx);
    }

    pub(crate) fn unstack(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        let before = self.catalog_before();
        let Some(at) = self
            .catalog
            .stacks
            .0
            .iter()
            .position(|s| s.members.contains(&id))
        else {
            return;
        };
        self.catalog.stacks.0.remove(at);
        self.finish_stack_edit(before, "ungroup stack", cx);
    }

    pub(crate) fn stack_automatically(&mut self, seconds: &str, section: Option<&[PhotoId]>, cx: &mut Context<Self>) {
        let Ok(seconds) = seconds.parse::<u64>() else {
            return self.show_notice("Enter the maximum gap in whole seconds.", cx);
        };
        let before = self.catalog_before();
        let visible;
        let photos = if let Some(section) = section {
            section
        } else {
            visible = self.visible_order();
            &visible
        };
        // The model is computed against the catalog and committed as a separate step.
        let mut stacks = self.catalog.stacks.clone();
        let count = stacks.group_by_time(&self.catalog, photos, seconds);
        if count > 0 {
            self.catalog.stacks = stacks;
            self.finish_stack_edit(before, "auto-stack by capture time", cx);
        }
        self.show_notice(
            format!(
                "Created {count} {}",
                if count == 1 { "stack" } else { "stacks" }
            ),
            cx,
        );
    }

    pub(crate) fn ask_auto_stack(&mut self, cx: &mut Context<Self>) {
        if !self.stack_view() {
            return cx.propagate();
        }
        self.open_history_dialog(crate::history::Ask::AutoStack, "2".into(), cx);
    }

    pub(crate) fn stack_menu_items(&self, id: PhotoId) -> Vec<MenuItem> {
        if !self.stack_view() {
            return Vec::new();
        }
        let mut items = vec![
            MenuItem::new("stack-group", "Group into Stack")
                .shortcut(self.shortcut_label(Command::GroupStack))
                .disabled(self.selection.len() < 2),
        ];
        if let Some(stack) = self.catalog.stacks.containing(id) {
            items.push(
                MenuItem::new(
                    "stack-toggle",
                    if stack.expanded {
                        "Collapse Stack"
                    } else {
                        "Expand Stack"
                    },
                )
                .shortcut(self.shortcut_label(Command::ToggleStack)),
            );
            items.push(
                MenuItem::new("stack-cover", "Set as Stack Cover").disabled(stack.members[0] == id),
            );
            items.push(MenuItem::new("stack-ungroup", "Ungroup Stack"));
        }
        items.push(MenuItem::new("stack-auto", "Auto-Stack by Capture Time…"));
        items
    }

    pub(crate) fn stack_badge(&self, id: PhotoId, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.stack_view() {
            return None;
        }
        let info = self.stack_tile(id)?;
        if info.cover != id {
            return None;
        }
        let action = if info.expanded { "Collapse" } else { "Expand" };
        Some(
            stack_count_badge(info.count, cx)
                .id(("stack-badge", id))
                .debug_selector(|| format!("stack-badge-{id}"))
                .cursor_pointer()
                .role(gpui_pre::accesskit::Role::Button)
                .aria_label(format!("{action} stack of {} photos", info.count))
                .on_click(cx.listener(move |app, _, _, cx| {
                    cx.stop_propagation();
                    app.toggle_stack(id, cx);
                }))
                .into_any_element(),
        )
    }
}

pub(crate) fn stack_count_badge(count: usize, cx: &App) -> Div {
    let p = palette(cx);
    let t = theme(cx);
    div().absolute().top(px(5.0)).right(px(5.0)).px(px(6.0))
        .rounded(px(t.radii.small)).bg(p.background).text_color(p.text)
        .text_size(px(t.typography.caption)).child(count.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stacks_a_600_frame_shoot_at_two_seconds_and_expands_each_burst_in_place() {
        let sample = Catalog::sample();
        let photos = (0..600)
            .map(|id| {
                let mut photo = sample.photo(0).clone();
                photo.id = id;
                let at = 1000 + (id / 12 * 30 + id % 12) as i64;
                photo.set_capture_time(crate::capture_time::CaptureTime::from_local_seconds(at, None));
                photo
            })
            .collect();
        let catalog = Catalog::new("Sports", photos, Vec::new(), 1);
        let ids: Vec<_> = (0..600).collect();
        let mut stacks = Stacks::default();
        assert_eq!(stacks.group_by_time(&catalog, &ids, 2), 50);
        assert_eq!(
            stacks.project_within(ids.clone(), |_| None).0,
            (0..600).step_by(12).collect::<Vec<_>>()
        );
        for stack in &mut stacks.0 {
            stack.expanded = true;
        }
        assert_eq!(stacks.project_within(ids.clone(), |_| None).0, ids);
        assert_eq!(stacks.group_by_time(&catalog, &ids, 30), 0);
    }

    #[test]
    fn pairs_source_names_and_groups_external_edits_with_the_original() {
        let catalog = Catalog::sample();
        let dir = std::path::Path::new("/card");
        let inputs = [
            "001.ARW",
            "001.jpeg",
            "other/001.jpeg",
            "002.cr3",
            "002.jpg",
            "002.jpeg",
        ];
        let photos: Vec<_> = inputs
            .iter()
            .enumerate()
            .map(|(id, _)| {
                let mut photo = catalog.photo(id).clone();
                photo.origin = Origin::File {
                    path: PathBuf::from(format!("/library/renamed-{id}")),
                };
                photo
            })
            .collect();
        let paths: Vec<_> = inputs.iter().map(|file| dir.join(file)).collect();
        let mut stacks = Stacks::default();
        assert!(stacks.pair_imports(
            photos.iter().zip(paths.iter().map(PathBuf::as_path)),
            &HashSet::from([0, 1, 2, 3, 4, 5]),
            true, false,
        ));
        let mut expanded = Stacks::default();
        assert!(expanded.pair_imports(
            photos.iter().zip(paths.iter().map(PathBuf::as_path)),
            &HashSet::from([0, 1, 2, 3, 4, 5]),
            false, false,
        ));
        assert!(expanded.containing(0).unwrap().expanded);
        let mut jpeg_first = Stacks::default();
        assert!(jpeg_first.pair_imports(
            photos.iter().zip(paths.iter().map(PathBuf::as_path)),
            &HashSet::from([0, 1, 2, 3, 4, 5]), true, true,
        ));
        assert_eq!(jpeg_first.containing(0).unwrap().members[0], 1);
        assert_eq!(stacks.project_within(vec![1, 2, 0, 3, 4, 5], |_| None).0, [2, 0, 3, 4, 5]);
        stacks.stack_edit(1, 6);
        assert_eq!(stacks.project_within(vec![6, 2, 0, 1], |_| None).0, [2, 0, 1, 6]);
        let (visible, tiles) = stacks.project_within(vec![6, 2, 1], |_| None);
        assert_eq!(visible, [2, 1, 6]);
        assert_eq!(tiles[&6].cover, 1);
        assert_eq!(tiles[&6].count, 2);
        stacks.keep(|id| id != 0);
        assert_eq!(stacks.containing(6).unwrap().members, [1, 6]);
    }
}
