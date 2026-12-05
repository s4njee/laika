//! What the app would keep in files of its own, where there are no files to keep it in: a
//! browser page's smart previews (webasm/plan.md). Each is held in memory under the path it
//! would have had on a disk.
//!
//! Memory lasts as long as the page does. Whoever can keep things longer than that (the
//! page, in the browser's storage) puts back what it kept with [`restore`] when the app
//! starts, and asks [`take_changes`] now and then for what to keep or forget.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Shelf {
    kept: HashMap<PathBuf, Arc<Vec<u8>>>,
    /// What has been put or removed since the changes were last taken.
    changed: BTreeSet<PathBuf>,
}

static SHELF: Mutex<Option<Shelf>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Shelf) -> T) -> T {
    f(SHELF.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Shelf::default))
}

/// Keep `bytes` as the file at `path`, in place of any that was there.
pub fn put(path: &Path, bytes: Vec<u8>) {
    with(|shelf| {
        shelf.kept.insert(path.to_path_buf(), Arc::new(bytes));
        shelf.changed.insert(path.to_path_buf());
    });
}

pub fn get(path: &Path) -> Option<Arc<Vec<u8>>> {
    with(|shelf| shelf.kept.get(path).cloned())
}

pub fn has(path: &Path) -> bool {
    with(|shelf| shelf.kept.contains_key(path))
}

/// Forget the file at `path`. False when there was none.
pub fn remove(path: &Path) -> bool {
    with(|shelf| {
        let was = shelf.kept.remove(path).is_some();
        if was {
            shelf.changed.insert(path.to_path_buf());
        }
        was
    })
}

/// The bytes of everything kept in `folder`.
pub fn size_in(folder: &Path) -> u64 {
    with(|shelf| shelf.kept.iter().filter(|(path, _)| path.parent() == Some(folder)).map(|(_, bytes)| bytes.len() as u64).sum())
}

/// Put back what was kept from an earlier run. These are not changes: whoever kept them
/// has them already.
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
pub fn restore(files: impl IntoIterator<Item = (PathBuf, Vec<u8>)>) {
    with(|shelf| shelf.kept.extend(files.into_iter().map(|(path, bytes)| (path, Arc::new(bytes)))));
}

/// What has changed since this was last asked: each path, with its bytes as they are now,
/// or `None` for one that has gone.
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
pub fn take_changes() -> Vec<(PathBuf, Option<Arc<Vec<u8>>>)> {
    with(|shelf| std::mem::take(&mut shelf.changed).into_iter().map(|path| (shelf.kept.get(&path).cloned(), path)).map(|(bytes, path)| (path, bytes)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is put is there until it is removed, a folder's size is its own files', and the
    /// changes taken are each path once, as it stands: the last of two puts, and a removal.
    #[test]
    fn files_are_kept_and_their_changes_told_once() {
        let folder = PathBuf::from("/shelf-test/Previews");
        let (a, b, elsewhere) = (folder.join("a.spreview"), folder.join("b.spreview"), PathBuf::from("/shelf-test/Other/c.spreview"));
        put(&a, vec![1, 2, 3]);
        put(&a, vec![4, 5]);
        put(&b, vec![6; 10]);
        put(&elsewhere, vec![7; 100]);
        assert_eq!(get(&a).as_deref(), Some(&vec![4, 5]));
        assert!(has(&b) && !has(&folder.join("none.spreview")));
        assert_eq!(size_in(&folder), 12);
        assert!(remove(&b) && !remove(&b) && !has(&b));
        // (Other tests may have put things of their own on the shelf: only these are looked for.)
        let ours = |changes: Vec<(PathBuf, Option<Arc<Vec<u8>>>)>| changes.into_iter().filter(|(path, _)| path.starts_with("/shelf-test")).collect::<Vec<_>>();
        let changes = ours(take_changes());
        assert_eq!(changes.len(), 3);
        assert!(changes.iter().any(|(path, bytes)| *path == a && bytes.as_deref() == Some(&vec![4, 5])));
        assert!(changes.iter().any(|(path, bytes)| *path == b && bytes.is_none()));
        assert!(ours(take_changes()).is_empty());
        // Put back from an earlier run: there, and not a change.
        restore([(b.clone(), vec![9])]);
        assert!(has(&b) && ours(take_changes()).is_empty());
        for path in [&a, &b, &elsewhere] {
            remove(path);
        }
        take_changes();
    }
}
