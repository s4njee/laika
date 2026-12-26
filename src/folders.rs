//! Folders (L34): the tree the Folders panel shows, and the work it does on disk.
//!
//! A photo imported from disk knows its file's path; its folder is the directory that file is
//! in. The tree is built from those directories the way Lightroom builds it: a folder is at
//! the top if nothing above it is in the catalog, and under another if that one is. A folder
//! with no photos of its own shows when it lies between two that have, or when the catalog was
//! asked to show it (a parent folder, or one made from the panel).
//!
//! Folders are found missing by looking on disk, and found again with Locate: every photo
//! whose file was under the old place is pointed at the same file under the new one. Rename,
//! move and create act on the disk first and on the catalog only if the disk agreed.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use crate::catalog::{Catalog, Origin, Photo, PhotoId};

/// The directory a photo's file is in, for photos imported from disk. Sample photos have no
/// file, and originals inside an Apple Photos library are listed by album, not by where the
/// library keeps them.
pub fn dir_of(photo: &Photo) -> Option<&Path> {
    match &photo.origin {
        Origin::File { path } => path.parent(),
        _ => None,
    }
}

pub(crate) fn file_of(photo: &Photo) -> Option<&Path> {
    match &photo.origin {
        Origin::File { path } => Some(path),
        _ => None,
    }
}

/// `path`, which is at or under `old`, as it is once `old` has become `new`. (Joining nothing
/// onto a path would leave it with a trailing slash, and so a different name for a folder.)
pub fn rebased(path: &Path, old: &Path, new: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(old).ok()?;
    Some(if rest.as_os_str().is_empty() { new.to_path_buf() } else { new.join(rest) })
}

/// A folder in the panel's tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderNode {
    pub path: PathBuf,
    pub name: String,
    /// Photos directly in it, and in it and everything under it.
    pub own: usize,
    pub total: usize,
    /// The directory isn't on disk where the catalog has it.
    pub missing: bool,
    pub children: Vec<FolderNode>,
}

fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// The folder tree for a catalog: its top-level folders, each with what is under it.
/// `shown` are folders to list even without photos; `missing` the directories not on disk.
pub fn tree(catalog: &Catalog, shown: &BTreeSet<PathBuf>, missing: &HashSet<PathBuf>) -> Vec<FolderNode> {
    let mut own: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for photo in catalog.photos() {
        if let Some(dir) = dir_of(photo) {
            *own.entry(dir.to_path_buf()).or_default() += 1;
        }
    }
    for dir in shown {
        own.entry(dir.clone()).or_default();
    }
    // A folder is at the top when nothing above it is listed.
    let listed: BTreeSet<&Path> = own.keys().map(PathBuf::as_path).collect();
    let top_of = |dir: &Path| -> PathBuf {
        let mut top = dir;
        let mut at = dir;
        while let Some(parent) = at.parent() {
            if listed.contains(parent) {
                top = parent;
            }
            at = parent;
        }
        top.to_path_buf()
    };
    // Every listed folder, and the directories between it and its top.
    let mut all: BTreeSet<PathBuf> = BTreeSet::new();
    let mut tops: BTreeSet<PathBuf> = BTreeSet::new();
    for dir in own.keys() {
        let top = top_of(dir);
        let mut at: &Path = dir;
        loop {
            all.insert(at.to_path_buf());
            if at == top {
                break;
            }
            match at.parent() {
                Some(parent) => at = parent,
                None => break,
            }
        }
        tops.insert(top);
    }
    fn build(path: &Path, all: &BTreeSet<PathBuf>, own: &BTreeMap<PathBuf, usize>, missing: &HashSet<PathBuf>) -> FolderNode {
        let mut children: Vec<FolderNode> =
            all.iter().filter(|p| p.parent() == Some(path)).map(|child| build(child, all, own, missing)).collect();
        children.sort_by_key(|a| a.name.to_lowercase());
        let own_count = own.get(path).copied().unwrap_or(0);
        FolderNode {
            path: path.to_path_buf(),
            name: name_of(path),
            own: own_count,
            total: own_count + children.iter().map(|c| c.total).sum::<usize>(),
            missing: missing.contains(path),
            children,
        }
    }
    let mut roots: Vec<FolderNode> = tops.iter().map(|top| build(top, &all, &own, missing)).collect();
    roots.sort_by_key(|a| a.name.to_lowercase());
    roots
}

/// A disk the catalog's folders are on.
#[derive(Clone, Debug, PartialEq)]
pub struct Volume {
    /// Where it is mounted ("/" for the startup disk, "/Volumes/Name" for others).
    pub mount: PathBuf,
    pub name: String,
    /// Bytes free; `None` when it couldn't be asked.
    pub free: Option<u64>,
    /// It is mounted. An unplugged drive is still listed, with its folders, as offline.
    pub online: bool,
}

/// The mount point a path is on, going by its own text: "/Volumes/Name" for anything under
/// one, otherwise the startup disk.
pub fn mount_of(path: &Path) -> PathBuf {
    let mut parts = path.components();
    let under_volumes = matches!(parts.next(), Some(std::path::Component::RootDir)) && parts.next().is_some_and(|c| c.as_os_str() == "Volumes");
    match (under_volumes, parts.next()) {
        (true, Some(name)) => Path::new("/Volumes").join(name.as_os_str()),
        _ => PathBuf::from("/"),
    }
}

/// The disks these folders are on, with their names and free space, asked of the system.
pub fn volumes(roots: &[FolderNode]) -> Vec<Volume> {
    let mounts: BTreeSet<PathBuf> = roots.iter().map(|r| mount_of(&r.path)).collect();
    // The startup disk is listed in /Volumes under its name, as a link to "/".
    #[cfg(target_os = "macos")]
    let startup = std::fs::read_dir("/Volumes")
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .find(|entry| std::fs::read_link(entry.path()).is_ok_and(|to| to == Path::new("/")))
        .map(|entry| entry.file_name().to_string_lossy().into_owned());
    #[cfg(not(target_os = "macos"))]
    let startup = None;
    mounts
        .into_iter()
        .map(|mount| {
            let online = mount.is_dir();
            let name = if mount == Path::new("/") { startup.clone().unwrap_or_else(|| crate::file_manager::SYSTEM_DISK.into()) } else { name_of(&mount) };
            Volume { free: online.then(|| free_space(&mount)).flatten(), mount, name, online }
        })
        .collect()
}

/// Bytes free on the disk `path` is on, from `df`.
fn free_space(path: &Path) -> Option<u64> {
    let output = std::process::Command::new("/bin/df").arg("-k").arg("-P").arg(path).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    // Filesystem, 1024-blocks, Used, Available, Capacity, Mounted on.
    let available: u64 = text.lines().nth(1)?.split_whitespace().nth(3)?.parse().ok()?;
    Some(available * 1024)
}

/// A size for a person: "512 GB free".
pub fn free_text(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1000.0 {
        format!("{:.1} TB free", gb / 1000.0)
    } else if gb >= 10.0 {
        format!("{gb:.0} GB free")
    } else if gb >= 1.0 {
        format!("{gb:.1} GB free")
    } else {
        format!("{:.0} MB free", bytes as f64 / 1e6)
    }
}

/// What a look at the disk found: the photos whose files aren't there, and the folders that
/// aren't.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Missing {
    pub photos: HashSet<PhotoId>,
    pub folders: HashSet<PathBuf>,
}

/// Look for every file and folder in `files` (a photo's id and its file), on the calling
/// thread: run it in the background for a large catalog.
pub fn find_missing(files: &[(PhotoId, PathBuf)], shown: &BTreeSet<PathBuf>) -> Missing {
    let mut found = Missing::default();
    let mut dirs: BTreeMap<PathBuf, bool> = BTreeMap::new();
    for (id, path) in files {
        // A folder that isn't there has none of its files: one look answers for all of them.
        let there = match path.parent() {
            Some(dir) => *dirs.entry(dir.to_path_buf()).or_insert_with(|| dir.is_dir()),
            None => true,
        };
        if !there || !path.exists() {
            found.photos.insert(*id);
        }
    }
    for dir in shown {
        dirs.entry(dir.clone()).or_insert_with(|| dir.is_dir());
    }
    found.folders = dirs.into_iter().filter(|(_, there)| !there).map(|(dir, _)| dir).collect();
    found
}

/// A folder's name as typed, or why it can't be one.
pub fn valid_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("A folder needs a name".into());
    }
    if name == "." || name == ".." || name.contains('/') || name.contains(':') || name.contains('\0') {
        return Err(format!("“{name}” can't be a folder's name"));
    }
    Ok(name)
}

/// Rename the directory `dir` on disk, beside where it is. Its new path is returned.
pub fn rename_on_disk(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let name = valid_name(name)?;
    if !dir.is_dir() {
        return Err(format!("{} isn't on disk: locate it first", name_of(dir)));
    }
    let to = dir.parent().ok_or("This folder has nothing above it to be renamed in")?.join(name);
    if to == dir {
        return Ok(to);
    }
    // A change of case only, on a disk that doesn't tell cases apart, is still this folder.
    let same = to.to_string_lossy().to_lowercase() == dir.to_string_lossy().to_lowercase();
    if to.exists() && !same {
        return Err(format!("There is already a “{name}” beside it"));
    }
    std::fs::rename(dir, &to).map_err(|e| format!("Couldn't rename {}: {e}", name_of(dir)))?;
    Ok(to)
}

/// Move the directory `dir` into the directory `into`, on the same disk. Its new path is
/// returned.
pub fn move_on_disk(dir: &Path, into: &Path) -> Result<PathBuf, String> {
    if !dir.is_dir() {
        return Err(format!("{} isn't on disk: locate it first", name_of(dir)));
    }
    if !into.is_dir() {
        return Err(format!("{} isn't a folder", into.display()));
    }
    if into.starts_with(dir) {
        return Err("A folder can't be moved into itself".into());
    }
    let to = into.join(dir.file_name().ok_or("This folder can't be moved")?);
    if to == dir {
        return Ok(to);
    }
    if to.exists() {
        return Err(format!("{} already has a “{}”", name_of(into), name_of(dir)));
    }
    std::fs::rename(dir, &to).map_err(|e| {
        // Another disk: a rename can't cross it, and copying a shoot is not a move to do quietly.
        if e.kind() == std::io::ErrorKind::CrossesDevices {
            format!("Couldn't move “{}” to “{}” because it is on another disk. Move the folder in your file manager, then use Locate missing folder in Laika.", name_of(dir), name_of(into))
        } else {
            format!("Couldn't move “{}” to “{}” ({e}). Check that both folders are accessible, then try again.", name_of(dir), name_of(into))
        }
    })?;
    Ok(to)
}

/// Make a directory called `name` inside `parent`. Its path is returned.
pub fn create_on_disk(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let name = valid_name(name)?;
    if !parent.is_dir() {
        return Err(format!("{} isn't on disk", name_of(parent)));
    }
    let path = parent.join(name);
    if path.exists() {
        return Err(format!("{} already has a “{name}”", name_of(parent)));
    }
    std::fs::create_dir(&path).map_err(|e| format!("Couldn't create {name}: {e}"))?;
    Ok(path)
}

/// Watched folders and their import rules for a catalog.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WatchSettings {
    pub paused: bool,
    pub folders: Vec<WatchFolder>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WatchFolder {
    pub path: PathBuf,
    pub recursive: bool,
    pub develop: Option<String>,
    pub metadata: Option<String>,
}

impl WatchFolder {
    pub fn contains(&self, path: &Path) -> bool {
        path.starts_with(&self.path) && (self.recursive || path.parent() == Some(&self.path))
    }
}

/// What Synchronize found in a folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncPlan {
    /// Photo files on disk under the folder that the catalog doesn't have.
    pub new: Vec<PathBuf>,
    /// Photos the catalog has under the folder whose files are gone.
    pub gone: Vec<PhotoId>,
}

/// Compare a folder on disk with what the catalog has under it (`known`: each photo's id and
/// file). On the calling thread.
pub fn sync_scan(dir: &Path, known: &[(PhotoId, PathBuf)]) -> SyncPlan {
    let under: Vec<&(PhotoId, PathBuf)> = known.iter().filter(|(_, path)| path.starts_with(dir)).collect();
    let have: HashSet<&Path> = under.iter().map(|(_, path)| path.as_path()).collect();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let new = crate::ingest::scan(&[dir.to_path_buf()], &cancel).into_iter().map(|c| c.path).filter(|path| !have.contains(path.as_path())).collect();
    let mut gone: Vec<PhotoId> = under.iter().filter(|(_, path)| !path.exists()).map(|(id, _)| *id).collect();
    gone.sort_unstable();
    gone.dedup();
    SyncPlan { new, gone }
}

impl Catalog {
    /// Each photo with a file on disk, and that file: what the disk checks work from.
    pub fn files(&self) -> Vec<(PhotoId, PathBuf)> {
        self.photos().iter().filter_map(|p| Some((p.id, file_of(p)?.to_path_buf()))).collect()
    }

    /// Folders of photos that have no directory on disk (the sample shoot, Apple Photos
    /// albums), by name with how many photos each has.
    pub fn named_folders(&self) -> Vec<(String, usize)> {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for photo in self.photos().iter().filter(|p| dir_of(p).is_none()) {
            *counts.entry(photo.folder.as_str()).or_default() += 1;
        }
        counts.into_iter().map(|(name, count)| (name.to_string(), count)).collect()
    }

    /// Point every photo whose file is under `old` at the same file under `new`: a folder
    /// was moved or renamed (here or in Finder). The photos changed are returned.
    pub fn relocate_folder(&mut self, old: &Path, new: &Path) -> Vec<PhotoId> {
        let ids: Vec<PhotoId> = self.photos().iter().filter(|p| file_of(p).is_some_and(|path| path.starts_with(old))).map(|p| p.id).collect();
        for &id in &ids {
            let photo = self.photo_mut(id);
            let Origin::File { path } = &mut photo.origin else { continue };
            let Some(moved) = rebased(path, old, new) else { continue };
            *path = moved;
            photo.folder = path.parent().map(name_of).unwrap_or_default();
            self.missing.remove(&id);
        }
        // Folders listed without photos move with it.
        let moved: Vec<String> = self.shown_folders.iter().filter(|dir| Path::new(dir).starts_with(old)).cloned().collect();
        for dir in moved {
            self.shown_folders.remove(&dir);
            if let Some(moved) = rebased(Path::new(&dir), old, new) {
                self.shown_folders.insert(moved.to_string_lossy().into_owned());
            }
        }
        ids
    }

    /// Point one photo at `file`, and with it any other missing photo from the same folder
    /// whose file is beside the new one under its own name. The photos changed are returned.
    pub fn relocate_photo(&mut self, id: PhotoId, file: &Path) -> Vec<PhotoId> {
        self.relocate_photo_with_neighbours(id, file, true)
    }

    pub(crate) fn relocate_photo_with_neighbours(&mut self, id: PhotoId, file: &Path, neighbours: bool) -> Vec<PhotoId> {
        let Some(old_dir) = dir_of(self.photo(id)).map(Path::to_path_buf) else { return Vec::new() };
        let Some(new_dir) = file.parent().map(Path::to_path_buf) else { return Vec::new() };
        let master = self.photo(id).master_id();
        let mut changed = Vec::new();
        let ids: Vec<PhotoId> = self.photos().iter().map(|p| p.id).collect();
        for other in ids {
            let photo = self.photo(other);
            let Some(path) = file_of(photo).map(Path::to_path_buf) else { continue };
            // The photo itself (and the copies of its file) go where they were pointed;
            // its missing neighbours go along if they are there too.
            let target = if photo.master_id() == master {
                file.to_path_buf()
            } else if neighbours && path.parent() == Some(old_dir.as_path()) && !path.exists() {
                match path.file_name().map(|name| new_dir.join(name)) {
                    Some(beside) if beside.exists() => beside,
                    _ => continue,
                }
            } else {
                continue;
            };
            if target == path {
                continue;
            }
            let photo = self.photo_mut(other);
            photo.name = name_of(&target);
            photo.folder = target.parent().map(name_of).unwrap_or_default();
            photo.origin = Origin::File { path: target };
            self.missing.remove(&other);
            changed.push(other);
        }
        changed
    }

    /// The folder tree, with the folders the catalog was asked to show and the ones last
    /// found missing.
    pub fn folder_tree(&self, missing: &HashSet<PathBuf>) -> Vec<FolderNode> {
        tree(self, &self.visible_folder_paths(), missing)
    }

    pub(crate) fn visible_folder_paths(&self) -> BTreeSet<PathBuf> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let watched = self.settings.override_value(&crate::settings::WATCHED_FOLDERS)
            .into_iter().flat_map(|config| config.folders.into_iter().map(|folder| folder.path));
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let watched = std::iter::empty();
        self.shown_folders.iter().map(PathBuf::from).chain(watched).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Source;

    /// A catalog of photos at these paths (no files behind them unless the test makes some).
    fn catalog_at(paths: &[&Path]) -> Catalog {
        let mut catalog = Catalog::sample();
        let template = catalog.photo(0).clone();
        let first = catalog.next_id();
        let photos: Vec<Photo> = paths
            .iter()
            .enumerate()
            .map(|(i, path)| Photo {
                id: first + i,
                name: name_of(path),
                folder: path.parent().map(name_of).unwrap_or_default(),
                origin: Origin::File { path: path.to_path_buf() },
                ..template.clone()
            })
            .collect();
        catalog.add_photos(photos);
        catalog
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("laika-folders-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // The temp folder is reached through a link on macOS; the catalog keeps real paths.
        dir.canonicalize().unwrap()
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // A tiny real JPEG, so scans count it as a photo.
        image::RgbImage::from_pixel(8, 8, image::Rgb([120, 130, 140])).save(path).unwrap();
    }

    fn names(nodes: &[FolderNode]) -> Vec<&str> {
        nodes.iter().map(|n| n.name.as_str()).collect()
    }

    #[test]
    fn the_tree_is_built_from_where_the_photos_are() {
        let p = |s: &str| PathBuf::from(s);
        let paths = [
            p("/Users/me/Pictures/2026/Iceland/a.jpg"),
            p("/Users/me/Pictures/2026/Iceland/b.jpg"),
            p("/Users/me/Pictures/2026/Iceland/Day 2/c.jpg"),
            p("/Users/me/Pictures/2026/Iceland/Day 2/Evening/Late/d.jpg"),
            p("/Users/me/Pictures/2026/Norway/e.jpg"),
            p("/Volumes/Card/DCIM/100/f.jpg"),
        ];
        let refs: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
        let mut catalog = catalog_at(&refs);
        let none = HashSet::new();
        let roots = catalog.folder_tree(&none);
        // Nothing above Iceland, Norway or the card's folder is in the catalog: they are at the top.
        assert_eq!(names(&roots), ["100", "Iceland", "Norway"]);
        let iceland = &roots[1];
        assert_eq!((iceland.own, iceland.total), (2, 4));
        assert_eq!(names(&iceland.children), ["Day 2"]);
        // "Evening" has no photos but lies between two folders that do.
        let day2 = &iceland.children[0];
        assert_eq!((day2.own, day2.total, names(&day2.children)), (1, 2, vec!["Evening"]));
        assert_eq!((day2.children[0].own, names(&day2.children[0].children)), (0, vec!["Late"]));
        // Asked to show their parent, the two shoots sit under it.
        catalog.shown_folders.insert("/Users/me/Pictures/2026".into());
        let roots = catalog.folder_tree(&none);
        assert_eq!(names(&roots), ["100", "2026"]);
        assert_eq!((roots[1].own, roots[1].total, names(&roots[1].children)), (0, 5, vec!["Iceland", "Norway"]));
        // A folder made from the panel shows while it is still empty.
        catalog.shown_folders.insert("/Users/me/Pictures/2026/Norway/Selects".into());
        let roots = catalog.folder_tree(&none);
        assert_eq!(names(&roots[1].children[1].children), ["Selects"]);
        // The sample shoot has no directory: it is listed by name, apart from the tree.
        assert_eq!(catalog.named_folders(), [("2026-09 Iceland".to_string(), 20)]);
        // Disks, by the paths' own text.
        assert_eq!(mount_of(Path::new("/Volumes/Card/DCIM/100")), Path::new("/Volumes/Card"));
        assert_eq!(mount_of(Path::new("/Users/me/Pictures")), Path::new("/"));
        let disks = volumes(&roots);
        assert_eq!(disks.len(), 2);
        let card = disks.iter().find(|v| v.mount == Path::new("/Volumes/Card")).unwrap();
        assert!(card.name == "Card" && !card.online && card.free.is_none(), "an unplugged card is listed as offline");
        let startup = disks.iter().find(|v| v.mount == Path::new("/")).unwrap();
        assert!(startup.online && startup.free.is_some_and(|free| free > 0) && !startup.name.is_empty());
        assert_eq!(free_text(512_300_000_000), "512 GB free");
        assert_eq!(free_text(3_400_000_000), "3.4 GB free");
        assert_eq!(free_text(2_100_000_000_000), "2.1 TB free");
    }

    #[test]
    fn a_folder_source_follows_the_subfolders_setting() {
        let p = |s: &str| PathBuf::from(s);
        let paths = [p("/a/Shoot/1.jpg"), p("/a/Shoot/Day 2/2.jpg"), p("/a/Shoot 2/3.jpg")];
        let refs: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
        let mut catalog = catalog_at(&refs);
        let shoot = Source::Folder("/a/Shoot".into());
        assert_eq!(catalog.count(&shoot), 2, "the folder and what is under it, not its neighbour");
        catalog.subfolders = false;
        assert_eq!(catalog.count(&shoot), 1);
        assert_eq!(catalog.count(&Source::Folder("/a/Shoot/Day 2".into())), 1);
        assert_eq!(catalog.source_name(&shoot), "Shoot");
        // A folder by name is the photos without a directory: the sample shoot.
        assert_eq!(catalog.count(&Source::Folder("2026-09 Iceland".into())), 20);
        assert_eq!(catalog.count(&Source::Folder("Shoot".into())), 0);
    }

    /// The backlog's first check: a folder moved in Finder is found missing, and Locate
    /// reconnects every photo in it, nested ones and virtual copies too.
    #[test]
    fn a_folder_moved_in_finder_is_located_again() {
        let root = temp("locate");
        let old = root.join("Pictures/Iceland");
        let files = [old.join("a.jpg"), old.join("b.jpg"), old.join("Day 2/c.jpg"), root.join("Elsewhere/d.jpg")];
        files.iter().for_each(|f| touch(f));
        let refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
        let mut catalog = catalog_at(&refs);
        let first = catalog.photos().iter().find(|p| file_of(p) == Some(files[0].as_path())).unwrap().id;
        let copy = catalog.virtual_copy(first);
        catalog.shown_folders.insert(old.join("Empty").to_string_lossy().into_owned());
        catalog.shown_folders.insert(old.to_string_lossy().into_owned());
        let shown = |catalog: &Catalog| catalog.shown_folders.iter().map(PathBuf::from).collect::<BTreeSet<_>>();
        assert_eq!(find_missing(&catalog.files(), &BTreeSet::new()), Missing::default(), "everything is where it was imported from");

        // Finder: the folder goes somewhere else, under another name.
        let new = root.join("Archive/Iceland 2026");
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::rename(&old, &new).unwrap();
        let missing = find_missing(&catalog.files(), &shown(&catalog));
        assert_eq!(missing.photos.len(), 4, "three photos and the copy: {:?}", missing.photos);
        assert!(missing.photos.contains(&copy));
        assert!(missing.folders.contains(&old) && missing.folders.contains(&old.join("Day 2")) && missing.folders.contains(&old.join("Empty")));
        catalog.missing = missing.photos.clone();
        let roots = catalog.folder_tree(&missing.folders);
        let node = roots.iter().find(|n| n.path == old).unwrap();
        assert!(node.missing && node.children.iter().all(|c| c.missing));

        // Locate: every photo under the old place is at the same file under the new one.
        let changed = catalog.relocate_folder(&old, &new);
        assert_eq!(changed.len(), 4);
        assert!(catalog.missing.is_empty());
        assert_eq!(find_missing(&catalog.files(), &BTreeSet::new()), Missing::default(), "every file is found again");
        let moved = catalog.photos().iter().find(|p| file_of(p) == Some(new.join("Day 2/c.jpg").as_path())).expect("the nested photo");
        assert_eq!(moved.folder, "Day 2");
        assert_eq!(catalog.photo(first).folder, "Iceland 2026");
        assert_eq!(file_of(catalog.photo(copy)), Some(new.join("a.jpg").as_path()), "the copy shares its master's file");
        assert!(catalog.shown_folders.contains(&*new.join("Empty").to_string_lossy()));
        assert!(catalog.shown_folders.contains(&*new.to_string_lossy()), "the folder itself, under its own name with no slash after it");
        assert_eq!(catalog.shown_folders.len(), 2);
        // The photo that was elsewhere wasn't touched.
        assert!(catalog.photos().iter().any(|p| file_of(p) == Some(files[3].as_path())));
        std::fs::remove_dir_all(root).ok();
    }

    /// The backlog's second check: renaming a folder renames it on disk and in the catalog.
    #[test]
    fn a_folder_is_renamed_moved_and_made_on_disk() {
        let root = temp("rename");
        let dir = root.join("Shoot");
        let files = [dir.join("a.jpg"), dir.join("Sub/b.jpg")];
        files.iter().for_each(|f| touch(f));
        std::fs::create_dir_all(root.join("Taken")).unwrap();
        let refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
        let mut catalog = catalog_at(&refs);

        // Names that can't be: empty, a path, one already there.
        assert!(rename_on_disk(&dir, "  ").is_err() && rename_on_disk(&dir, "a/b").is_err() && rename_on_disk(&dir, "..").is_err());
        assert!(rename_on_disk(&dir, "Taken").is_err(), "another folder has that name");
        assert!(dir.is_dir(), "a refused rename changes nothing");

        let renamed = rename_on_disk(&dir, " Iceland ").unwrap();
        assert_eq!(renamed, root.join("Iceland"));
        assert!(renamed.join("a.jpg").exists() && renamed.join("Sub/b.jpg").exists() && !dir.exists(), "renamed on disk");
        assert_eq!(catalog.relocate_folder(&dir, &renamed).len(), 2);
        assert_eq!(find_missing(&catalog.files(), &BTreeSet::new()), Missing::default(), "and in the catalog");
        assert!(catalog.photos().iter().any(|p| p.folder == "Iceland") && catalog.photos().iter().any(|p| p.folder == "Sub"));
        assert_eq!(catalog.count(&Source::Folder(renamed.to_string_lossy().into_owned())), 2);

        // A new folder inside it, then the whole folder moved into another.
        let made = create_on_disk(&renamed, "Selects").unwrap();
        assert!(made.is_dir() && create_on_disk(&renamed, "Selects").is_err() && create_on_disk(&root.join("nowhere"), "x").is_err());
        assert!(move_on_disk(&renamed, &made).is_err(), "not into itself");
        let moved = move_on_disk(&renamed, &root.join("Taken")).unwrap();
        assert_eq!(moved, root.join("Taken/Iceland"));
        assert!(moved.join("Sub/b.jpg").exists() && moved.join("Selects").is_dir());
        catalog.relocate_folder(&renamed, &moved);
        assert_eq!(find_missing(&catalog.files(), &BTreeSet::new()), Missing::default());
        // A folder that isn't on disk can't be renamed or moved: it has to be located first.
        assert!(rename_on_disk(&dir, "Again").is_err() && move_on_disk(&dir, &root).is_err());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn one_photo_located_brings_its_missing_neighbours() {
        let root = temp("photo");
        let old = root.join("Old");
        let files = [old.join("a.jpg"), old.join("b.jpg"), old.join("c.jpg")];
        files.iter().for_each(|f| touch(f));
        let refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
        let mut catalog = catalog_at(&refs);
        let id_of = |catalog: &Catalog, name: &str| catalog.photos().iter().find(|p| p.name == name && file_of(p).is_some()).unwrap().id;
        // Two files were moved to a new folder (one renamed on the way); the third was deleted.
        let new = root.join("New");
        std::fs::create_dir_all(&new).unwrap();
        std::fs::rename(&files[0], new.join("a-renamed.jpg")).unwrap();
        std::fs::rename(&files[1], new.join("b.jpg")).unwrap();
        std::fs::remove_file(&files[2]).unwrap();
        catalog.missing = find_missing(&catalog.files(), &BTreeSet::new()).photos;
        assert_eq!(catalog.missing.len(), 3);
        let a = id_of(&catalog, "a.jpg");
        let changed = catalog.relocate_photo(a, &new.join("a-renamed.jpg"));
        assert_eq!(changed.len(), 2, "the photo, and its neighbour found beside the new file");
        assert_eq!(catalog.photo(a).name, "a-renamed.jpg");
        assert_eq!(catalog.photo(a).folder, "New");
        assert_eq!(find_missing(&catalog.files(), &BTreeSet::new()).photos, [id_of(&catalog, "c.jpg")].into_iter().collect(), "the deleted one is still missing");
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn synchronize_finds_new_files_and_gone_ones() {
        let root = temp("sync");
        let dir = root.join("Shoot");
        let files = [dir.join("a.jpg"), dir.join("b.jpg")];
        files.iter().for_each(|f| touch(f));
        let refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
        let catalog = catalog_at(&refs);
        assert_eq!(sync_scan(&dir, &catalog.files()), SyncPlan::default(), "nothing new, nothing gone");
        // Two files arrive (one in a new subfolder), a text file is no photo, and one goes.
        touch(&dir.join("c.jpg"));
        touch(&dir.join("Later/d.jpg"));
        std::fs::write(dir.join("notes.txt"), "not a photo").unwrap();
        std::fs::remove_file(&files[1]).unwrap();
        let plan = sync_scan(&dir, &catalog.files());
        assert_eq!(plan.new, [dir.join("Later/d.jpg"), dir.join("c.jpg")]);
        let gone = catalog.photos().iter().find(|p| file_of(p) == Some(files[1].as_path())).unwrap().id;
        assert_eq!(plan.gone, [gone]);
        // Only what is under the folder asked about.
        assert_eq!(sync_scan(&dir.join("Later"), &catalog.files()).new, [dir.join("Later/d.jpg")]);
        std::fs::remove_dir_all(root).ok();
    }
}
