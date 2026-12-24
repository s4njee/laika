//! Local paths for Laika and compatibility with existing installations.

use std::path::{Path, PathBuf};

pub fn data_dir() -> PathBuf {
    let home = user_dir();
    let legacy = home.join("Library/Application Support");
    if cfg!(target_os = "windows") {
        return windows_local(&home).join("Laika");
    }
    if cfg!(target_os = "linux") {
        let path = absolute_env_path("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")).join("laika");
        if path.try_exists().unwrap_or(true) || !legacy.is_dir() {
            return path;
        }
    }
    data_dir_in(&legacy)
}

pub fn cache_dir() -> PathBuf {
    let home = user_dir();
    if cfg!(target_os = "windows") {
        return windows_local(&home).join("Laika/cache");
    }
    if cfg!(target_os = "linux") {
        return absolute_env_path("XDG_CACHE_HOME").unwrap_or_else(|| home.join(".cache")).join("laika");
    }
    home.join("Library/Caches/Laika")
}

#[cfg(not(target_family = "wasm"))]
pub fn log_dir() -> PathBuf {
    let home = user_dir();
    if cfg!(target_os = "windows") {
        return windows_local(&home).join("Laika/Logs");
    }
    if cfg!(target_os = "linux") {
        return absolute_env_path("XDG_STATE_HOME").unwrap_or_else(|| home.join(".local/state")).join("laika");
    }
    home.join("Library/Logs/Laika")
}

pub(crate) fn user_dir() -> PathBuf {
    let var = if cfg!(target_os = "windows") { "USERPROFILE" } else { "HOME" };
    absolute_env_path(var).unwrap_or_else(|| PathBuf::from("."))
}

fn windows_local(home: &Path) -> PathBuf {
    absolute_env_path("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"))
}

fn absolute_env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from).filter(|path| path.is_absolute())
}

fn data_dir_in(support: &Path) -> PathBuf {
    let current = support.join("Laika");
    let legacy = support.join("Silverprint");
    // Leave existing state in place. Paths to catalogs and originals saved in preferences or
    // catalogs may be absolute, and a new install should never move or overwrite them.
    if !current.try_exists().unwrap_or(true) && legacy.try_exists().unwrap_or(false) {
        legacy
    } else {
        current
    }
}

pub fn catalog_override() -> Option<PathBuf> {
    crate::runtime_options::catalog_override().map(|(_, path)| path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_install_uses_laika_and_existing_install_keeps_its_state() {
        let support = std::env::temp_dir().join(format!("laika-app-paths-{}", std::process::id()));
        let current = support.join("Laika");
        let legacy = support.join("Silverprint");
        assert_eq!(data_dir_in(&support), current);

        std::fs::create_dir_all(&legacy).unwrap();
        let catalog = legacy.join("catalog.sqlite");
        std::fs::write(&catalog, b"existing catalog").unwrap();
        assert_eq!(data_dir_in(&support), legacy);
        assert!(!current.exists());

        std::fs::create_dir(&current).unwrap();
        assert_eq!(data_dir_in(&support), current);
        assert_eq!(std::fs::read(&catalog).unwrap(), b"existing catalog");
        std::fs::remove_dir_all(support).unwrap();
    }
}
