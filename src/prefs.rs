//! App preferences that live outside any catalog: which catalog to open and the recent list.
//! Stored as JSON in `~/Library/Application Support/Laika/preferences.json`.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

const RECENT_LIMIT: usize = 8;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prefs {
    /// The catalog opened at launch.
    pub catalog: Option<PathBuf>,
    /// Recently opened catalogs, most recent first.
    pub recent: Vec<PathBuf>,
    /// The external editor used last (Edit In), and how photos were handed to it.
    pub editor: Option<PathBuf>,
    pub edit_options: Option<Value>,
}

impl Prefs {
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else { return Self::default() };
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let path_of = |v: &Value| v.as_str().map(PathBuf::from);
        Self {
            catalog: value.get("catalog").and_then(path_of),
            recent: value
                .get("recent")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(path_of).collect())
                .unwrap_or_default(),
            editor: value.get("editor").and_then(path_of),
            edit_options: value.get("edit_options").filter(|v| v.is_object()).cloned(),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        // A page keeps no files: nothing is kept from one visit to the next yet (webasm/plan.md).
        if !crate::host::FILES {
            return Ok(());
        }
        let text = json!({
            "catalog": self.catalog.as_ref().map(|p| p.to_string_lossy()),
            "recent": self.recent.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>(),
            "editor": self.editor.as_ref().map(|p| p.to_string_lossy()),
            "edit_options": self.edit_options,
        })
        .to_string();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        // Write then rename, so a crash never leaves half a file.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, path)).map_err(|e| e.to_string())
    }

    /// Make `catalog` the one opened at launch and move it to the front of the recent list.
    pub fn opened(&mut self, catalog: &Path) {
        self.recent.retain(|p| p != catalog);
        self.recent.insert(0, catalog.to_path_buf());
        self.recent.truncate(RECENT_LIMIT);
        self.catalog = Some(catalog.to_path_buf());
    }
}

pub fn default_path() -> PathBuf {
    crate::app_paths::data_dir().join("preferences.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_the_last_catalog_and_a_short_recent_list() {
        let dir = std::env::temp_dir().join(format!("laika-prefs-{}", std::process::id()));
        let path = dir.join("preferences.json");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Prefs::load(&path), Prefs::default());

        let mut prefs = Prefs::default();
        for i in 0..10 {
            prefs.opened(Path::new(&format!("/c/{i}.sqlite")));
        }
        prefs.opened(Path::new("/c/3.sqlite"));
        prefs.editor = Some("/Applications/Pixelmator Pro.app".into());
        prefs.edit_options = Some(json!({ "what": "adjusted", "sixteen_bit": true, "space": "p3" }));
        assert_eq!(prefs.recent.len(), RECENT_LIMIT);
        assert_eq!(prefs.recent[0], Path::new("/c/3.sqlite"));
        assert_eq!(prefs.recent[1], Path::new("/c/9.sqlite"));
        prefs.save(&path).unwrap();
        assert_eq!(Prefs::load(&path), prefs);
    }
}
