//! Handing photos to another editor (L25): which editors there are, what file they are given,
//! and noticing when one saves.
//!
//! - An **editor** is an application (Photoshop, Pixelmator Pro, Affinity Photo…) or any
//!   command that takes file names. The known ones are found in the Applications folders;
//!   any other can be chosen by file. `LAIKA_EDITOR` names one more, for scripts.
//! - A photo goes out as **a copy with its adjustments** (a TIFF, 16 or 8 bits, written
//!   beside the original as `name-Edit.tif`), as **a copy of its file**, or as **the file
//!   itself**. A RAW can only go out the first way: no editor's save would come back as RAW.
//! - Every file handed over is **watched**: when its date or size changes and then holds
//!   still for one look (an editor may still be writing), the photo is read again. The
//!   watch list is kept with the catalog, so a save made while Laika was closed is
//!   noticed when it next opens.
//!
//! This module touches no catalog and opens no window; `edit_in.rs` is the app's side.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::{Value, json};

use crate::imaging::output::ColorSpace;

/// The names of editors worth offering, as their applications begin. (An application's
/// name may carry a year or a version after it: "Adobe Photoshop 2026", "Affinity Photo 2".)
const KNOWN: &[&str] = &["Adobe Photoshop", "Pixelmator Pro", "Photomator", "Affinity Photo", "Affinity", "Acorn", "GIMP", "Preview"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editor {
    /// What the menu and the dialog call it.
    pub name: String,
    /// The application bundle, or a command.
    pub path: PathBuf,
}

impl Editor {
    /// The editor at `path`, if there is something there to run.
    pub fn at(path: &Path) -> Option<Editor> {
        let name = path.file_stem()?.to_string_lossy().into_owned();
        (path.exists() && !name.is_empty()).then(|| Editor { name, path: path.to_path_buf() })
    }

    /// An application bundle, which macOS opens; anything else is run as it is.
    pub fn is_app(&self) -> bool {
        self.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("app"))
    }

    /// The program and arguments that open `files` in this editor.
    pub fn command_line(&self, files: &[PathBuf]) -> (PathBuf, Vec<OsString>) {
        let files = files.iter().map(|f| f.clone().into_os_string());
        if cfg!(target_os = "macos") && self.is_app() {
            let args = [OsString::from("-a"), self.path.clone().into_os_string()].into_iter().chain(files).collect();
            (PathBuf::from("/usr/bin/open"), args)
        } else {
            (self.path.clone(), files.collect())
        }
    }

    /// Open `files` in the editor. The editor runs on its own; nothing waits for it.
    #[cfg_attr(test, allow(dead_code))]
    pub fn open(&self, files: &[PathBuf]) -> Result<(), String> {
        let (program, args) = self.command_line(files);
        let mut child = std::process::Command::new(&program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .spawn()
            .map_err(|error| {
                log::warn!("Couldn't launch {}: {error}", program.display());
                error.to_string()
            })?;
        // Collect it when it ends, so it doesn't linger as a zombie.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

/// The known editors among the applications in `folders` (and one level into each, where
/// Adobe and others keep theirs), in the order of [`KNOWN`], one per application name.
pub fn known_in(folders: &[PathBuf]) -> Vec<Editor> {
    let mut found: Vec<(usize, Editor)> = Vec::new();
    let look = |dir: &Path, deeper: bool, found: &mut Vec<(usize, Editor)>| {
        let mut inner = Vec::new();
        let Ok(entries) = std::fs::read_dir(dir) else { return inner };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            let is_app = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("app"));
            if is_app {
                let Some(editor) = Editor::at(&path) else { continue };
                if let Some(rank) = KNOWN.iter().position(|known| editor.name.starts_with(known))
                    && !found.iter().any(|(_, e)| e.name == editor.name)
                {
                    found.push((rank, editor));
                }
            } else if deeper && path.is_dir() {
                inner.push(path);
            }
        }
        inner
    };
    for folder in folders {
        for inner in look(folder, true, &mut found) {
            look(&inner, false, &mut found);
        }
    }
    found.sort_by(|a, b| (a.0, &a.1.name).cmp(&(b.0, &b.1.name)));
    found.into_iter().map(|(_, editor)| editor).collect()
}

/// The known editors on this Mac, and the one `LAIKA_EDITOR` names, first.
pub fn installed() -> Vec<Editor> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut folders = vec![PathBuf::from("/Applications")];
    folders.extend(home.map(|h| h.join("Applications")));
    folders.push(PathBuf::from("/System/Applications"));
    let mut editors: Vec<Editor> = override_editor().into_iter().collect();
    for editor in known_in(&folders) {
        if !editors.iter().any(|e| e.path == editor.path) {
            editors.push(editor);
        }
    }
    editors
}

pub(crate) fn override_editor() -> Option<Editor> {
    let path = crate::runtime_options::EnvSwitch::Editor.path()?;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if !launchable(&path) {
        return None;
    }
    Editor::at(&path)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn launchable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    if cfg!(target_os = "macos") && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("app")) {
        return path.is_dir();
    }
    path.metadata().is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// A named, reusable rendering and handoff to an external application.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditorPreset {
    pub id: u64,
    pub name: String,
    pub application: PathBuf,
    pub format: HandoffFormat,
    pub sixteen_bit: bool,
    pub space: ColorSpace,
    pub long_edge: Option<u32>,
    pub suffix: String,
    pub stack: bool,
    pub shortcut: Option<crate::shortcuts::Binding>,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum HandoffFormat {
    Tiff,
    Png,
    Jpeg,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl HandoffFormat {
    pub const ALL: [Self; 3] = [Self::Tiff, Self::Png, Self::Jpeg];

    pub fn file_type(self) -> crate::export::FileType {
        use crate::export::FileType;
        match self {
            Self::Tiff => FileType::Tiff,
            Self::Png => FileType::Png,
            Self::Jpeg => FileType::Jpeg,
        }
    }

    pub fn supports_sixteen_bit(self) -> bool {
        self != Self::Jpeg
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) const MAX_HANDOFF_EDGE: u32 = 65_535;

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl EditorPreset {
    pub fn valid(&self) -> bool {
        self.id > 0
            && !self.name.trim().is_empty()
            && !self.name.chars().any(char::is_control)
            && self.application.is_absolute()
            && (!self.sixteen_bit || self.format.supports_sixteen_bit())
            && self.long_edge.is_none_or(|px| (1..=MAX_HANDOFF_EDGE).contains(&px))
            && !self.suffix.chars().any(|c| c.is_control() || matches!(c, '/' | ':' | '\\'))
            && self.shortcut.as_ref().is_none_or(crate::shortcuts::Binding::valid)
    }

    pub fn settings(&self) -> crate::export::ExportSettings {
        crate::export::ExportSettings {
            file_type: self.format.file_type(),
            color_space: self.space,
            sixteen_bit: self.sixteen_bit,
            resize: self.long_edge.map(crate::imaging::output::Resize::LongEdge),
            ..Default::default()
        }
    }
}

/// What of a photo goes to the editor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum What {
    /// A new file with the photo's adjustments applied.
    #[default]
    Adjusted,
    /// A copy of the photo's file, untouched.
    Copy,
    /// The photo's own file.
    Original,
}

impl What {
    pub const ALL: [What; 3] = [What::Adjusted, What::Copy, What::Original];

    pub fn id(self) -> &'static str {
        match self {
            What::Adjusted => "adjusted",
            What::Copy => "copy",
            What::Original => "original",
        }
    }

    pub fn from_id(id: &str) -> Option<What> {
        Self::ALL.into_iter().find(|w| w.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            What::Adjusted => "A copy with Laika adjustments",
            What::Copy => "A copy of the file",
            What::Original => "The original file",
        }
    }
}

/// How a photo is handed over. The bit depth and colour space are those of the copy with
/// adjustments; the other two ways hand over a file as it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    pub what: What,
    pub sixteen_bit: bool,
    pub space: ColorSpace,
}

impl Default for Options {
    fn default() -> Self {
        Options { what: What::Adjusted, sixteen_bit: true, space: ColorSpace::Srgb }
    }
}

impl Options {
    pub fn to_json(self) -> Value {
        json!({ "what": self.what.id(), "sixteen_bit": self.sixteen_bit, "space": self.space.id() })
    }

    pub fn from_json(stored: &Value) -> Options {
        let default = Options::default();
        Options {
            what: stored.get("what").and_then(Value::as_str).and_then(What::from_id).unwrap_or(default.what),
            sixteen_bit: stored.get("sixteen_bit").and_then(Value::as_bool).unwrap_or(default.sixteen_bit),
            space: stored.get("space").and_then(Value::as_str).map_or(default.space, ColorSpace::from_id),
        }
    }
}

/// A photo's own file can be opened (or copied) for editing unless it is a RAW, which no
/// editor saves back.
pub fn file_is_editable(path: &Path) -> bool {
    #[cfg(not(target_family = "wasm"))]
    let raw = crate::imaging::raw::is_raw(path);
    #[cfg(target_family = "wasm")]
    let raw = false;
    !raw
}

/// Where the edit of `original` goes: beside it as `name-Edit.ext`, then `name-Edit-2.ext`
/// and so on (Lightroom's names), skipping every name `taken` says is in use.
pub fn edit_path(original: &Path, extension: &str, taken: impl Fn(&Path) -> bool) -> PathBuf {
    handoff_path(original, extension, "-Edit", taken)
}

pub(crate) fn handoff_path(original: &Path, extension: &str, suffix: &str, taken: impl Fn(&Path) -> bool) -> PathBuf {
    let stem = original.file_stem().map_or_else(|| "Untitled".into(), |s| s.to_string_lossy().into_owned());
    // An edit of an edit is the next edit of the same photo, not "-Edit-Edit".
    let base = match stem.rsplit_once(suffix) {
        Some((base, rest)) if !suffix.is_empty() && !base.is_empty() && (rest.is_empty() || rest.strip_prefix('-').is_some_and(|n| n.parse::<u32>().is_ok())) => base.to_string(),
        _ => stem,
    };
    let dir = original.parent().unwrap_or(Path::new("."));
    (1u32..)
        .map(|n| if n == 1 { format!("{base}{suffix}.{extension}") } else { format!("{base}{suffix}-{n}.{extension}") })
        .map(|name| dir.join(name))
        .find(|path| !taken(path))
        .expect("a free name")
}

/// What tells one save of a file from the next: when it was last written, and its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    /// Nanoseconds since 1970.
    pub modified: u128,
    pub len: u64,
}

impl Stamp {
    pub fn of(path: &Path) -> Option<Stamp> {
        let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
        let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos();
        Some(Stamp { modified, len: meta.len() })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Watched {
    /// The file as the catalog knows it.
    known: Stamp,
    /// A newer state seen at the last look, waiting to be seen again unchanged.
    seen: Option<Stamp>,
}

/// The files handed to an editor, and the state each was last read in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Watches {
    files: BTreeMap<PathBuf, Watched>,
}

impl Watches {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        self.files.keys().cloned().collect()
    }

    #[cfg(test)]
    pub fn contains(&self, path: &Path) -> bool {
        self.files.contains_key(path)
    }

    /// Start watching `path` from the state it is in now. A file already watched keeps the
    /// state it was last read in.
    pub fn add(&mut self, path: &Path, now: Stamp) {
        self.files.entry(path.to_path_buf()).or_insert(Watched { known: now, seen: None });
    }

    pub fn remove(&mut self, path: &Path) {
        self.files.remove(path);
    }

    pub fn retain(&mut self, keep: impl Fn(&Path) -> bool) {
        self.files.retain(|path, _| keep(path));
    }

    /// A file moved with its folder: it is the same file.
    pub fn moved(&mut self, from: &Path, to: &Path) {
        if let Some(watched) = self.files.remove(from) {
            self.files.insert(to.to_path_buf(), watched);
        }
    }

    /// Take one look at every file: `read` gives each file's state now (`None` while it
    /// can't be read, as in the middle of a save that replaces it). Returns the files that
    /// have changed since they were last read **and** were the same at the look before:
    /// those are saved, and now count as read.
    pub fn look(&mut self, read: impl Fn(&Path) -> Option<Stamp>) -> Vec<PathBuf> {
        let mut saved = Vec::new();
        for (path, watched) in &mut self.files {
            match read(path) {
                None => watched.seen = None,
                Some(now) if now == watched.known => watched.seen = None,
                Some(now) if watched.seen == Some(now) => {
                    *watched = Watched { known: now, seen: None };
                    saved.push(path.clone());
                }
                Some(now) => watched.seen = Some(now),
            }
        }
        saved
    }

    pub fn to_json(&self) -> Value {
        Value::Array(
            self.files
                .iter()
                // (JSON numbers don't hold 128 bits.)
                .map(|(path, w)| json!({ "path": path.to_string_lossy(), "modified": w.known.modified.to_string(), "len": w.known.len }))
                .collect(),
        )
    }

    pub fn from_json(stored: Option<&Value>) -> Watches {
        let entries = stored.and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let files = entries
            .iter()
            .filter_map(|entry| {
                let path = PathBuf::from(entry.get("path")?.as_str()?);
                let modified = entry.get("modified")?.as_str()?.parse().ok()?;
                let len = entry.get("len")?.as_u64()?;
                Some((path, Watched { known: Stamp { modified, len }, seen: None }))
            })
            .collect();
        Watches { files }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("laika-external-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn edits_are_named_as_lightroom_names_them() {
        let dir = temp("names");
        let original = dir.join("IMG_0042.CR3");
        let free = |path: &Path| path.exists();
        assert_eq!(edit_path(&original, "tif", free), dir.join("IMG_0042-Edit.tif"));
        std::fs::write(dir.join("IMG_0042-Edit.tif"), b"x").unwrap();
        assert_eq!(edit_path(&original, "tif", free), dir.join("IMG_0042-Edit-2.tif"));
        // An edit of an edit is the photo's next edit.
        assert_eq!(edit_path(&dir.join("IMG_0042-Edit.tif"), "tif", free), dir.join("IMG_0042-Edit-2.tif"));
        std::fs::write(dir.join("IMG_0042-Edit-2.tif"), b"x").unwrap();
        assert_eq!(edit_path(&dir.join("IMG_0042-Edit-2.tif"), "tif", free), dir.join("IMG_0042-Edit-3.tif"));
        // A copy keeps its file's own type; a name that merely contains "-Edit" is left whole.
        assert_eq!(edit_path(&dir.join("beach.jpg"), "jpg", free), dir.join("beach-Edit.jpg"));
        assert_eq!(edit_path(&dir.join("Re-Edited.jpg"), "tif", free), dir.join("Re-Edited-Edit.tif"));
        // Names claimed by other photos going out at the same time count as taken.
        let claimed = [dir.join("beach-Edit.tif")];
        assert_eq!(edit_path(&dir.join("beach.jpg"), "tif", |p| claimed.contains(&p.to_path_buf())), dir.join("beach-Edit-2.tif"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_save_is_noticed_once_it_has_settled() {
        let file = PathBuf::from("/photos/a-Edit.tif");
        let other = PathBuf::from("/photos/b-Edit.tif");
        let stamp = |modified, len| Stamp { modified, len };
        let mut watches = Watches::default();
        watches.add(&file, stamp(100, 10));
        watches.add(&other, stamp(100, 10));
        let state = std::cell::Cell::new(Some(stamp(100, 10)));
        let look = |watches: &mut Watches| watches.look(|path| if path == file { state.get() } else { Some(stamp(100, 10)) });

        assert!(look(&mut watches).is_empty(), "nothing has changed");
        // The editor is writing: the file is new, but may not be whole yet.
        state.set(Some(stamp(200, 4)));
        assert!(look(&mut watches).is_empty(), "seen once: it may still be growing");
        state.set(Some(stamp(201, 12)));
        assert!(look(&mut watches).is_empty(), "it was still growing");
        assert_eq!(look(&mut watches), [file.clone()], "the same twice: saved");
        assert!(look(&mut watches).is_empty(), "and read, until the next save");
        // A save that replaces the file: gone for a moment, then there.
        state.set(None);
        assert!(look(&mut watches).is_empty());
        state.set(Some(stamp(300, 12)));
        assert!(look(&mut watches).is_empty());
        assert_eq!(look(&mut watches), [file.clone()]);
        // Only the date moving is a save too (the same size, other pixels).
        state.set(Some(stamp(301, 12)));
        look(&mut watches);
        assert_eq!(look(&mut watches), [file.clone()]);
        // A change that is undone before it settles was no save.
        state.set(Some(stamp(400, 1)));
        look(&mut watches);
        state.set(Some(stamp(301, 12)));
        assert!(look(&mut watches).is_empty());
        assert!(look(&mut watches).is_empty());

        // What a catalog keeps: a save made while it was closed is found when it opens.
        let mut reopened = Watches::from_json(Some(&watches.to_json()));
        assert_eq!(reopened, watches);
        state.set(Some(stamp(500, 20)));
        look(&mut reopened);
        assert_eq!(look(&mut reopened), [file.clone()]);
        // Adding a watched file again doesn't forget what was read of it.
        reopened.add(&file, stamp(999, 9));
        state.set(Some(stamp(500, 20)));
        assert!(look(&mut reopened).is_empty());
        reopened.moved(&file, Path::new("/elsewhere/a-Edit.tif"));
        assert!(reopened.contains(Path::new("/elsewhere/a-Edit.tif")) && !reopened.contains(&file));
        reopened.retain(|path| path != other);
        assert_eq!(reopened.paths(), [PathBuf::from("/elsewhere/a-Edit.tif")]);
        assert!(Watches::from_json(None).is_empty() && Watches::from_json(Some(&json!([{ "path": 3 }]))).is_empty());
    }

    #[test]
    fn a_files_stamp_follows_its_saves() {
        let dir = temp("stamp");
        let file = dir.join("a.tif");
        assert_eq!(Stamp::of(&file), None);
        std::fs::write(&file, b"one").unwrap();
        let first = Stamp::of(&file).unwrap();
        assert_eq!(first.len, 3);
        std::fs::write(&file, b"three").unwrap();
        let second = Stamp::of(&file).unwrap();
        assert!(second != first && second.len == 5);
        assert_eq!(Stamp::of(&dir), None, "a folder is not a file to watch");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn known_editors_are_found_where_applications_live() {
        let dir = temp("apps");
        for app in ["Pixelmator Pro.app", "Notes.app", "Adobe Photoshop 2026/Adobe Photoshop 2026.app", "Affinity Photo 2.app", "Deep/Deeper/GIMP.app"] {
            std::fs::create_dir_all(dir.join(app)).unwrap();
        }
        let other = temp("apps-user");
        std::fs::create_dir_all(other.join("Pixelmator Pro.app")).unwrap();
        std::fs::create_dir_all(other.join("Acorn.app")).unwrap();
        let found = known_in(&[dir.clone(), other.clone(), dir.join("missing")]);
        let names: Vec<&str> = found.iter().map(|e| e.name.as_str()).collect();
        // Known ones only, in the list's order, one per name (the first folder's), and not
        // from more than one folder down.
        assert_eq!(names, ["Adobe Photoshop 2026", "Pixelmator Pro", "Affinity Photo 2", "Acorn"]);
        assert_eq!(found[1].path, dir.join("Pixelmator Pro.app"));
        assert!(found.iter().all(Editor::is_app));
        std::fs::remove_dir_all(dir).ok();
        std::fs::remove_dir_all(other).ok();
    }

    #[test]
    fn an_application_is_opened_and_a_command_is_run() {
        let dir = temp("editor");
        let app = dir.join("Pixelmator Pro.app");
        std::fs::create_dir_all(&app).unwrap();
        let script = dir.join("retouch.sh");
        std::fs::write(&script, "#!/bin/sh\n").unwrap();
        let files = [PathBuf::from("/p/a-Edit.tif"), PathBuf::from("/p/b-Edit.tif")];

        let editor = Editor::at(&app).unwrap();
        assert_eq!(editor.name, "Pixelmator Pro");
        let (program, args) = editor.command_line(&files);
        if cfg!(target_os = "macos") {
            assert_eq!(program, Path::new("/usr/bin/open"));
            assert_eq!(args, ["-a".into(), app.clone().into_os_string(), "/p/a-Edit.tif".into(), "/p/b-Edit.tif".into()] as [OsString; 4]);
        } else {
            assert_eq!(program, app);
            assert_eq!(args, files.iter().map(|file| file.as_os_str()).collect::<Vec<_>>());
        }

        let command = Editor::at(&script).unwrap();
        assert!(!command.is_app() && command.name == "retouch");
        let (program, args) = command.command_line(&files);
        assert_eq!((program, args.len()), (script, 2));
        assert_eq!(Editor::at(&dir.join("gone.app")), None);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn options_are_kept_as_they_were_chosen() {
        let options = Options { what: What::Copy, sixteen_bit: false, space: ColorSpace::AdobeRgb };
        assert_eq!(Options::from_json(&options.to_json()), options);
        // Sixteen bits of sRGB, with adjustments, unless told otherwise.
        assert_eq!(Options::from_json(&json!({})), Options { what: What::Adjusted, sixteen_bit: true, space: ColorSpace::Srgb });
        assert!(What::ALL.into_iter().all(|w| What::from_id(w.id()) == Some(w)));
        // A RAW's own file never goes to an editor; a TIFF or JPEG may.
        assert!(file_is_editable(Path::new("/p/a.tif")) && file_is_editable(Path::new("/p/a.JPG")));
        #[cfg(target_os = "macos")]
        assert!(!file_is_editable(Path::new("/p/a.CR3")) && !file_is_editable(Path::new("/p/a.dng")));
    }
}
