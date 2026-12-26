//! Path and atomic JSON helpers shared by app preferences and feature-specific stores.

use std::path::PathBuf;

#[cfg(not(target_family = "wasm"))]
use serde_json::{Value, json};
#[cfg(not(target_family = "wasm"))]
use std::{io, path::Path};

pub(crate) fn default_path() -> PathBuf {
    crate::app_paths::data_dir().join("preferences.json")
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn lock_json(path: &Path) -> io::Result<std::fs::File> {
    std::fs::create_dir_all(parent(path))?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    Ok(lock)
}

#[cfg(not(target_family = "wasm"))]
fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn write_json(path: &Path, document: &Value) -> io::Result<()> {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new_in(parent(path))?;
    write!(file, "{document}")?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn modify_json<T>(
    path: &Path,
    edit: impl FnOnce(&mut Value) -> (bool, T),
) -> io::Result<T> {
    let _lock = lock_json(path)?;
    let mut document = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let (changed, result) = edit(&mut document);
    if changed {
        write_json(path, &document)?;
    }
    Ok(result)
}
