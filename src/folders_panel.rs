//! The Folders panel (L34): the disks and folders the catalog's photos are in, as an mkit
//! tree, and the work on them: Locate for a folder that has moved, rename, move and create on
//! disk, Synchronize, and opening folders in the file manager.
//!
//! What a folder is and how the tree is built is [`crate::folders`]. Looking at the disk
//! (which files are there, how much room a disk has) is done in the background when a catalog
//! opens and after each change here, and remembered until the next look.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui_pre::{AnyElement, Context, Entity, IntoElement, PathPromptOptions, Subscription, Window, div, prelude::*, px};
use mkit::context_menu::MenuItem;
use mkit::tree::{self, Tree, TreeNode};

use crate::app::Laika;
use crate::catalog::{Origin, PhotoId, Source};
use crate::folders::{self, FolderNode, SyncPlan, Volume};
use crate::history::MenuTarget;
use crate::host;
use crate::ui::{palette, theme};

/// A tree row's id for a disk (a folder's id is its path).
const VOLUME: &str = "volume:";

/// What the panel's dialog is asking.
#[derive(Clone, Debug, PartialEq)]
enum Pending {
    Rename(PathBuf),
    Create(PathBuf),
    Synchronize(PathBuf, SyncPlan),
}

pub struct FoldersPanel {
    pub tree: Entity<Tree>,
    /// The disks, as last asked of the system, and the folders last found missing.
    volumes: Vec<Volume>,
    pub missing_folders: HashSet<PathBuf>,
    /// A look at the disk is running.
    looking: bool,
    /// The nodes the tree was last given, and the disks already unfolded once.
    shown: Vec<TreeNode>,
    tree_key: Option<(u64, u64, bool, std::collections::BTreeSet<String>)>,
    unfolded: HashSet<String>,
    pending: Option<Pending>,
    _subscriptions: [Subscription; 2],
}

pub fn new_panel(window: &mut Window, cx: &mut Context<Laika>) -> FoldersPanel {
    let tree = cx.new(|_| Tree::new("Folders", Vec::new()));
    let subscriptions = [
        cx.subscribe(&tree, |this, _, e: &tree::ActiveChanged, cx| this.folder_row_chosen(e.0.as_deref(), cx)),
        cx.subscribe_in(&tree, window, |this, _, e: &tree::ContextRequested, window, cx| {
            this.open_menu(MenuTarget::Folder(e.id.clone()), e.position, window, cx)
        }),
    ];
    FoldersPanel {
        tree,
        volumes: Vec::new(),
        missing_folders: HashSet::new(),
        looking: false,
        shown: Vec::new(),
        tree_key: None,
        unfolded: HashSet::new(),
        pending: None,
        _subscriptions: subscriptions,
    }
}

fn photos(n: usize) -> String {
    if n == 1 { "1 photo".into() } else { format!("{n} photos") }
}

fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

impl Laika {
    // ---------------------------------------------------------------- looking at the disk

    /// Look for every photo's file and folder, and ask the disks how much room they have, in
    /// the background. The catalog's missing photos and the panel's missing folders follow.
    pub fn check_folders(&mut self, cx: &mut Context<Self>) {
        // Without files there is no disk to look at.
        if !host::FILES || self.folders_panel.looking {
            return;
        }
        self.folders_panel.looking = true;
        let files = self.catalog.files();
        let shown = self.catalog.visible_folder_paths();
        let roots = self.catalog.folder_tree(&HashSet::new());
        let generation = self.generation;
        let job = cx.background_executor().spawn(async move { (folders::find_missing(&files, &shown), folders::volumes(&roots)) });
        cx.spawn(async move |this, cx| {
            let (missing, volumes) = job.await;
            this.update(cx, |this, cx| {
                this.folders_panel.looking = false;
                if generation != this.generation {
                    return; // From a catalog that has since been closed.
                }
                // Only photos still in the catalog: one may have gone while the disk was read.
                let photos: HashSet<PhotoId> = missing.photos.into_iter().filter(|id| this.catalog.contains(*id)).collect();
                let changed = this.catalog.missing != photos;
                for id in this.catalog.missing.difference(&photos) {
                    this.thumb_failed.remove(id);
                    this.review.retry_preview(*id);
                }
                this.catalog.missing = photos;
                this.folders_panel.missing_folders = missing.folders;
                this.folders_panel.volumes = volumes;
                this.folders_panel.tree_key = None;
                if changed {
                    this.missing_changed(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The set of missing photos changed: the Missing source and its count follow.
    pub(crate) fn missing_changed(&mut self, cx: &mut Context<Self>) {
        self.catalog.invalidate_queries();
        if self.source == Source::Missing && !self.catalog.any_missing() {
            self.set_source(Source::All, cx);
        }
        self.prune_selection(cx);
        self.gallery = None;
        self.timeline = None;
        self.refresh_source_status(cx);
    }

    // ---------------------------------------------------------------- the tree

    fn folder_nodes(&self, node: &FolderNode) -> TreeNode {
        let count = if self.catalog.subfolders { node.total } else { node.own };
        let detail = if node.missing { format!("missing · {count}") } else { count.to_string() };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let detail = if let Some(label) = self.watch_folder_label(&node.path) { format!("{label} · {detail}") } else { detail };
        let id = node.path.to_string_lossy().into_owned();
        let children: Vec<TreeNode> = node.children.iter().map(|child| self.folder_nodes(child)).collect();
        if children.is_empty() { TreeNode::leaf(id, node.name.clone()) } else { TreeNode::branch(id, node.name.clone(), children) }.detail(detail)
    }

    /// Each frame: the tree shows the catalog's folders under their disks, and marks the
    /// folder that is showing.
    pub fn sync_folders(&mut self, cx: &mut Context<Self>) {
        let tree = self.folders_panel.tree.clone();
        let key = (self.generation, self.catalog.revision(), self.catalog.subfolders, self.catalog.shown_folders.clone());
        if self.folders_panel.tree_key.as_ref() != Some(&key) {
            self.folders_panel.tree_key = Some(key);
            let roots = self.catalog.folder_tree(&self.folders_panel.missing_folders);
            // Under their disks, in the order the system lists them; a disk not asked about yet
            // (the first frames after a catalog opens) is listed by its mount point's name.
            let mut mounts: Vec<PathBuf> = roots.iter().map(|r| folders::mount_of(&r.path)).collect();
            mounts.sort();
            mounts.dedup();
            let nodes: Vec<TreeNode> = mounts
                .iter()
                .map(|mount| {
                    let known = self.folders_panel.volumes.iter().find(|v| v.mount == *mount);
                    let name = known.map_or_else(|| if mount == Path::new("/") { crate::file_manager::SYSTEM_DISK.to_string() } else { name_of(mount) }, |v| v.name.clone());
                    let detail = match known {
                        Some(Volume { online: false, .. }) => "offline".to_string(),
                        Some(Volume { free: Some(free), .. }) => folders::free_text(*free),
                        _ => String::new(),
                    };
                    let children = roots.iter().filter(|r| folders::mount_of(&r.path) == *mount).map(|r| self.folder_nodes(r)).collect();
                    let node = TreeNode::branch(format!("{VOLUME}{}", mount.display()), name, children);
                    if detail.is_empty() { node } else { node.detail(detail) }
                })
                .collect();
            if self.folders_panel.shown != nodes {
                self.folders_panel.shown = nodes.clone();
                // A disk starts unfolded, once: after that its chevron is the person's.
                let fresh: Vec<String> = nodes.iter().map(|n| n.id.clone()).filter(|id| self.folders_panel.unfolded.insert(id.clone())).collect();
                tree.update(cx, |tree, cx| {
                    tree.set_roots(nodes, cx);
                    if !fresh.is_empty() {
                        let mut open = tree.expanded().clone();
                        open.extend(fresh);
                        tree.set_expanded(open, cx);
                    }
                });
            }
        }
        let showing = match &self.source {
            Source::Folder(key) if key.starts_with('/') => Some(key.as_str()),
            _ => None,
        };
        if tree.read(cx).active() != showing {
            tree.update(cx, |tree, cx| tree.set_active(showing, cx));
        }
    }

    /// A row of the tree was clicked (or reached with the keyboard): a folder shows its
    /// photos; a disk is only a heading.
    fn folder_row_chosen(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        match id {
            Some(id) if !id.starts_with(VOLUME) => self.set_source(Source::Folder(id.to_string()), cx),
            _ => cx.notify(),
        }
    }

    /// The tree, when there is a folder on disk to show.
    pub fn render_folder_tree(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.folders_panel.shown.is_empty() {
            return None;
        }
        let t = theme(cx);
        Some(div().debug_selector(|| "folder-tree".into()).mt(px(t.spacing.xsmall)).child(self.folders_panel.tree.clone()).into_any_element())
    }

    /// The Catalog section's row for missing photos, when there are any.
    pub fn has_missing(&self) -> bool {
        self.catalog.any_missing()
    }

    // ---------------------------------------------------------------- menus

    /// What a right-click on a folder (or a disk) offers.
    pub(crate) fn folder_menu(&self, id: &str) -> Vec<MenuItem> {
        // Everything here is work on a folder on disk.
        if !host::FILES {
            return Vec::new();
        }
        let subfolders = MenuItem::new("subfolders", if self.catalog.subfolders { "Don't show photos in subfolders" } else { "Show photos in subfolders" });
        let check = MenuItem::new("check", "Look for missing photos");
        let reveal = crate::file_manager::AVAILABLE.then(|| MenuItem::new("finder", crate::file_manager::LABEL));
        if id.starts_with(VOLUME) {
            return reveal.into_iter().chain([check, subfolders]).collect();
        }
        let path = Path::new(id);
        if self.folders_panel.missing_folders.contains(path) {
            let items = vec![MenuItem::new("locate", "Locate missing folder…"), check, subfolders];
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            let items = self.with_watch_menu(path, items, false);
            return items;
        }
        // At the top of the tree: nothing above it is listed.
        let top = self.catalog.folder_tree(&HashSet::new()).iter().any(|root| root.path == path);
        let hideable = top && self.catalog.shown_folders.contains(id) && !self.catalog.photos().iter().any(|p| folders::dir_of(p) == Some(path));
        let mut items: Vec<MenuItem> = reveal.into_iter().collect();
        items.extend([
            MenuItem::new("create", "Create folder inside…"),
            MenuItem::new("rename", "Rename…"),
            MenuItem::new("move", "Move to…"),
            MenuItem::new("synchronize", "Synchronize folder…"),
        ]);
        if hideable {
            items.push(MenuItem::new("hide", "Hide this parent folder"));
        } else if top {
            items.push(MenuItem::new("parent", "Show parent folder").disabled(path.parent().is_none_or(|p| p.parent().is_none())));
        }
        items.push(check);
        items.push(subfolders);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        return self.with_watch_menu(path, items, true);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        items
    }

    pub(crate) fn folder_menu_chosen(&mut self, id: &str, item: &str, cx: &mut Context<Self>) {
        let path = PathBuf::from(id.strip_prefix(VOLUME).unwrap_or(id));
        match item {
            "finder" => self.show_file_location(path, false, cx),
            "check" => self.check_folders(cx),
            "subfolders" => self.toggle_subfolders(cx),
            "locate" => self.locate_folder(path, cx),
            "create" => {
                self.folders_panel.pending = Some(Pending::Create(path));
                self.ask_about_folder(false, "New folder".into(), cx);
            }
            "rename" => {
                let name = name_of(&path);
                self.folders_panel.pending = Some(Pending::Rename(path));
                self.ask_about_folder(false, name, cx);
            }
            "move" => self.move_folder(path, cx),
            "synchronize" => self.synchronize_folder(path, cx),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "watch" => self.add_folder_watch(path, cx),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "unwatch" => self.remove_folder_watch(&path, cx),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "review-watch" => self.open_watch_review(cx),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "watch-settings" => self.open_settings_at(crate::settings::WATCHED_FOLDERS.definition.id, cx),
            "parent" => {
                if let Some(parent) = path.parent() {
                    self.catalog.shown_folders.insert(parent.to_string_lossy().into_owned());
                    self.folders_changed(Vec::new(), cx);
                }
            }
            "hide" => {
                self.catalog.shown_folders.remove(id);
                self.folders_changed(Vec::new(), cx);
            }
            _ => {}
        }
    }

    pub(crate) fn folder_dialog_title(&self) -> String {
        match &self.folders_panel.pending {
            Some(Pending::Rename(path)) => format!("Rename “{}”", name_of(path)),
            Some(Pending::Create(parent)) => format!("New folder in “{}”", name_of(parent)),
            Some(Pending::Synchronize(dir, _)) => format!("Synchronize “{}”", name_of(dir)),
            None => "Folder".into(),
        }
    }

    // ---------------------------------------------------------------- changes

    /// Folders changed in the catalog: write the photos that moved and the catalog's own
    /// state, and look at the disk again.
    fn folders_changed(&mut self, moved: Vec<PhotoId>, cx: &mut Context<Self>) {
        self.dirty.extend(moved);
        self.catalog_dirty = true;
        self.save_now(cx);
        self.gallery = None;
        self.timeline = None;
        self.check_folders(cx);
        cx.notify();
    }

    /// A folder is at `new` now (it was at `old`): its photos, their smart previews and the
    /// source that was showing it follow.
    fn folder_moved(&mut self, old: &Path, new: &Path, cx: &mut Context<Self>) -> usize {
        // Smart previews are kept by their original's path: they move with it.
        let before: Vec<(PhotoId, Origin)> =
            self.catalog.photos().iter().filter(|p| matches!(&p.origin, Origin::File { path } if path.starts_with(old))).map(|p| (p.id, p.origin.clone())).collect();
        let moved = self.catalog.relocate_folder(old, new);
        self.watches_moved(old, new);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.folder_watches_moved(old, new, cx);
        if let Some(proxies) = crate::smart_preview::Proxies::current() {
            for (id, origin) in &before {
                let (Some(from), Some(to)) = (proxies.path_of(origin), proxies.path_of(&self.catalog.photo(*id).origin)) else { continue };
                if from != to && from.exists() {
                    let _ = std::fs::rename(from, to);
                }
            }
        }
        if let Source::Folder(key) = &self.source
            && let Some(moved) = folders::rebased(Path::new(key), old, new)
        {
            self.source = Source::Folder(moved.to_string_lossy().into_owned());
        }
        // The files are somewhere else: what was read from them is read again.
        self.preview.photo = None;
        self.request_develop(cx);
        let count = moved.len();
        self.folders_changed(moved, cx);
        count
    }

    /// The name dialog was confirmed: rename the folder on disk and in the catalog, or make
    /// the new one.
    pub(crate) fn finish_folder_name(&mut self, name: &str, cx: &mut Context<Self>) {
        match self.folders_panel.pending.take() {
            Some(Pending::Rename(path)) => match folders::rename_on_disk(&path, name) {
                Ok(new) if new == path => {}
                Ok(new) => {
                    let moved = self.folder_moved(&path, &new, cx);
                    self.show_notice(format!("Renamed to “{}” on disk and in the catalog ({})", name_of(&new), photos(moved)), cx);
                }
                Err(error) => self.show_notice(error, cx),
            },
            Some(Pending::Create(parent)) => match folders::create_on_disk(&parent, name) {
                Ok(new) => {
                    self.catalog.shown_folders.insert(new.to_string_lossy().into_owned());
                    self.folders_changed(Vec::new(), cx);
                    self.show_notice(format!("Created “{}” in {}", name_of(&new), name_of(&parent)), cx);
                }
                Err(error) => self.show_notice(error, cx),
            },
            _ => {}
        }
    }

    /// Point the missing folder `old` at `new`, where it is now.
    pub fn locate_folder_at(&mut self, old: &Path, new: &Path, cx: &mut Context<Self>) {
        if !new.is_dir() {
            return self.show_notice(format!("{} isn't a folder", new.display()), cx);
        }
        let files = self.catalog.files();
        let under: Vec<&(PhotoId, PathBuf)> = files.iter().filter(|(_, path)| path.starts_with(old)).collect();
        // How many of its photos are really there, before anything is changed.
        let found = under.iter().filter(|(_, path)| folders::rebased(path, old, new).is_some_and(|moved| moved.exists())).count();
        if found == 0 && !under.is_empty() {
            return self.show_notice(format!("None of this folder's photos are in {}. Nothing was changed.", name_of(new)), cx);
        }
        let total = self.folder_moved(old, new, cx);
        let text = if found == total {
            format!("Located “{}”: {} reconnected", name_of(new), photos(total))
        } else {
            format!("Located “{}”: {found} of {} found there, {} still missing", name_of(new), photos(total), total - found)
        };
        self.show_notice(text, cx);
    }

    /// Ask where the missing folder is now.
    pub(crate) fn locate_folder(&mut self, old: PathBuf, cx: &mut Context<Self>) {
        let generation = self.generation;
        let picked = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Locate".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(new) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| {
                if generation == this.generation {
                    this.locate_folder_at(&old, &new, cx);
                }
            }).ok();
        })
        .detach();
    }

    /// Move the folder `dir` into `into` on disk, and in the catalog if the disk agreed.
    pub fn move_folder_into(&mut self, dir: &Path, into: &Path, cx: &mut Context<Self>) {
        match folders::move_on_disk(dir, into) {
            Ok(new) if new == dir => {}
            Ok(new) => {
                // An empty folder the panel lists goes too.
                let moved = self.folder_moved(dir, &new, cx);
                self.show_notice(format!("Moved “{}” into {} ({})", name_of(dir), name_of(into), photos(moved)), cx);
            }
            Err(error) => self.show_notice(error, cx),
        }
    }

    fn move_folder(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Move here".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(into) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| this.move_folder_into(&dir, &into, cx)).ok();
        })
        .detach();
    }

    pub fn toggle_subfolders(&mut self, cx: &mut Context<Self>) {
        self.catalog.subfolders = !self.catalog.subfolders;
        self.catalog_dirty = true;
        self.save_now(cx);
        self.prune_selection(cx);
        self.gallery = None;
        self.timeline = None;
        cx.notify();
    }

    /// Compare a folder with the catalog, in the background, and ask what to do about it.
    pub fn synchronize_folder(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let files = self.catalog.files();
        let scanned = dir.clone();
        let generation = self.generation;
        let job = cx.background_executor().spawn(async move { folders::sync_scan(&scanned, &files) });
        cx.spawn(async move |this, cx| {
            let plan = job.await;
            this.update(cx, |this, cx| {
                if generation == this.generation {
                    this.synchronize_found(dir, plan, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// What Synchronize found: nothing to do, or a question.
    pub(crate) fn synchronize_found(&mut self, dir: PathBuf, plan: SyncPlan, cx: &mut Context<Self>) {
        if plan.new.is_empty() && plan.gone.is_empty() {
            return self.show_notice(format!("“{}” is up to date: nothing new on disk, nothing missing", name_of(&dir)), cx);
        }
        let mut parts = Vec::new();
        if !plan.new.is_empty() {
            parts.push(format!("{} on disk {} not in the catalog; the import sheet opens with {}.", photos(plan.new.len()), if plan.new.len() == 1 { "is" } else { "are" }, if plan.new.len() == 1 { "it" } else { "them" }));
        }
        if !plan.gone.is_empty() {
            parts.push(format!("{} in the catalog {} no file any more and will be removed from it.", photos(plan.gone.len()), if plan.gone.len() == 1 { "has" } else { "have" }));
        }
        self.folders_panel.pending = Some(Pending::Synchronize(dir, plan));
        self.ask_about_folder(true, parts.join(" "), cx);
    }

    /// Synchronize was confirmed: the photos whose files are gone leave the catalog, and the
    /// new files go to the import sheet.
    pub(crate) fn finish_folder_confirm(&mut self, cx: &mut Context<Self>) {
        let Some(Pending::Synchronize(_, plan)) = self.folders_panel.pending.take() else { return };
        if !plan.gone.is_empty() {
            self.finish_remove(plan.gone, 0, Vec::new(), cx);
        }
        if !plan.new.is_empty() {
            self.open_import_with(plan.new, cx);
        }
        self.check_folders(cx);
    }

    // ---------------------------------------------------------------- photos

    /// Whether the photo's file wasn't on disk when last looked for (or the followed Photos
    /// library no longer has the photo).
    pub fn is_missing(&self, id: PhotoId) -> bool {
        self.catalog.is_missing(id)
    }

    /// The photo's file, for photos imported from disk.
    pub(crate) fn file_of(&self, id: PhotoId) -> Option<PathBuf> {
        match &self.catalog.photo(id).origin {
            Origin::File { path } => Some(path.clone()),
            _ => None,
        }
    }

    pub(crate) fn show_photo_location(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        if let Some(path) = self.file_of(id) {
            self.show_file_location(path, true, cx);
        }
    }

    fn show_file_location(&mut self, path: PathBuf, select: bool, cx: &mut Context<Self>) {
        if let Err(error) = crate::file_manager::show(std::slice::from_ref(&path), select) {
            log::warn!("Could not show {} in the file manager: {error}", path.display());
            self.show_notice(format!("Couldn't show “{}” in the file manager. Open “{}” manually.", name_of(&path), path.display()), cx);
        }
    }

    /// Point a missing photo at `file`; its missing neighbours beside that file come too.
    pub fn locate_photo_at(&mut self, id: PhotoId, file: &Path, cx: &mut Context<Self>) {
        self.locate_photo_with_neighbours(id, file, true, cx);
    }

    pub(crate) fn locate_photo_with_neighbours(&mut self, id: PhotoId, file: &Path, neighbours: bool, cx: &mut Context<Self>) {
        if !file.is_file() {
            return self.show_notice(format!("Couldn't locate “{}”. Choose the original photo file and try again.", self.catalog.photo(id).name), cx);
        }
        let origin = self.catalog.photo(id).origin.clone();
        let moved = self.catalog.relocate_photo_with_neighbours(id, file, neighbours);
        if moved.is_empty() {
            return;
        }
        let count = moved.len();
        if let Some(proxies) = crate::smart_preview::Proxies::current()
            && let (Some(old), Some(new)) = (proxies.path_of(&origin), proxies.path_of(&self.catalog.photo(id).origin))
            && old != new && !new.exists()
        {
            let _ = std::fs::rename(old, new);
        }
        self.preview.photo = None;
        self.request_develop(cx);
        self.folders_changed(moved, cx);
        self.missing_changed(cx);
        self.show_notice(if count == 1 { "Located the photo".to_string() } else { format!("Located {count} photos in that folder") }, cx);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn invalidate_folder_tree(&mut self) {
        self.folders_panel.tree_key = None;
    }

    pub(crate) fn locate_photo(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Locate".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(file) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| this.locate_photo_at(id, &file, cx)).ok();
        })
        .detach();
    }
}

/// The marker a thumbnail wears when its file is missing.
pub fn missing_badge(cx: &gpui_pre::App) -> impl IntoElement {
    let p = palette(cx);
    let t = theme(cx);
    div()
        .size(px(18.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(t.radii.small))
        .bg(crate::ui::rgba(0x0a0a0a, 0.75))
        .text_size(px(t.typography.caption))
        .text_color(p.text)
        .child("?")
}
