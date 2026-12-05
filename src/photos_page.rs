//! The Mac's Photos library, as a page reaches it: through a folder its visitor chose.
//!
//! A page has no disk. In Chrome and Edge it can ask for a folder and then read what is in
//! it, for as long as it is allowed to (webasm/plan.md, finding 4). Chosen once, the folder
//! is kept in the browser's storage, and on a later visit the page has it again, at once or
//! after its visitor says so. The library may be the folder itself or a folder inside it
//! (Pictures): the file dialog shows a library as one file, which can't always be chosen.
//!
//! Only reading is ever asked for. Nothing here can change the library.
//!
//! The checks have no file dialog to work, so there is a second way in for them: with
//! `?library=<folder>` in the page's address, a library served beside the page is read with
//! ordinary requests instead (`webasm/scripts/make-library.py` makes one).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use wasm_bindgen::prelude::*;

use crate::apple_photos::{self, LibraryContents, ReadError, Stamp};

#[wasm_bindgen(inline_js = r#"
// Storage identity predates the rename. Keep it so the same origin can reuse saved handles.
const NAME = "silverprint-library";
const STORE = "handles";

// What reads the library: { name, list(path), file(path) }, and the folder that was chosen
// to get to it (the library, or a folder it is in).
let library = null;
let chosen = null;
const opened = new Map();
// The look for what was chosen on an earlier visit, made once: whatever wants the library
// first starts it, and everything else waits on it.
let looking = null;

function store() {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open(NAME, 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

async function stored(change) {
  const db = await store();
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE, change ? "readwrite" : "readonly");
    const request = change ? change(tx.objectStore(STORE)) : tx.objectStore(STORE).get("library");
    tx.oncomplete = () => { db.close(); resolve(request.result ?? null); };
    tx.onerror = tx.onabort = () => { db.close(); reject(tx.error); };
  });
}

async function folder(root, path) {
  let at = root;
  for (const part of path.split("/").filter(Boolean)) at = await at.getDirectoryHandle(part);
  return at;
}

function ofHandle(root) {
  return {
    name: root.name,
    async list(path) {
      const names = [];
      for await (const [name, handle] of (await folder(root, path)).entries()) names.push(handle.kind === "directory" ? name + "/" : name);
      return names;
    },
    async file(path) {
      const parts = path.split("/");
      const name = parts.pop();
      return (await (await folder(root, parts.join("/"))).getFileHandle(name)).getFile();
    },
  };
}

// A library served beside the page, with a listing.json of what is in it.
async function ofServed(base) {
  const listing = await (await fetch(base + "listing.json", { cache: "no-store" })).json();
  return {
    name: listing.name,
    async list(path) {
      const under = path.replace(/\/?$/, "/");
      const names = new Set();
      for (const file of listing.files) {
        if (!file.startsWith(under)) continue;
        const rest = file.slice(under.length);
        const cut = rest.indexOf("/");
        names.add(cut < 0 ? rest : rest.slice(0, cut + 1));
      }
      return [...names];
    },
    async file(path) {
      const response = await fetch(base + path, { cache: "no-store" });
      if (!response.ok) throw new DOMException(path, "NotFoundError");
      const written = Date.parse(response.headers.get("last-modified") ?? "") || 0;
      return new File([await response.blob()], path.split("/").pop(), { lastModified: written });
    },
  };
}

// The library in what was chosen: itself, or the one library in it.
async function libraryIn(handle) {
  if (/\.photoslibrary$/i.test(handle.name)) return handle;
  for await (const [name, inside] of handle.entries()) {
    if (inside.kind === "directory" && /\.photoslibrary$/i.test(name)) return inside;
  }
  throw new DOMException(handle.name, "NotFoundError");
}

// The folder of a library served beside the page, where the page's address names one.
function served() {
  const named = new URLSearchParams(location.search).get("library");
  return named ? new URL(named.replace(/\/?$/, "/"), location.href).href : null;
}

export function library_can_choose() {
  return served() !== null || ("showDirectoryPicker" in window && window === window.top);
}

export async function library_choose() {
  if (served()) {
    library = await ofServed(served());
    return library.name;
  }
  const handle = await window.showDirectoryPicker({ id: "photos-library", mode: "read", startIn: "pictures" });
  const found = await libraryIn(handle);
  chosen = handle;
  library = ofHandle(found);
  opened.clear();
  await stored((handles) => handles.put(handle, "library"));
  return library.name;
}

// What was chosen on an earlier visit: null, or its name and whether it may be read now.
export function library_kept() {
  return looking ??= look();
}

// The library, for something that is about to read it.
async function reach() {
  if (!library) await library_kept().catch(() => null);
  if (!library) throw new DOMException("no library", "NotFoundError");
  return library;
}

async function look() {
  if (served()) {
    library = await ofServed(served());
    return [library.name, "granted"];
  }
  if (!("showDirectoryPicker" in window)) return null;
  const handle = await stored();
  if (!handle) return null;
  chosen = handle;
  const permission = await handle.queryPermission({ mode: "read" });
  if (permission !== "granted") return [handle.name, permission];
  library = ofHandle(await libraryIn(handle));
  return [library.name, permission];
}

// Ask to read what was chosen before. A browser only lets this be asked from a click.
export async function library_allow() {
  if (!chosen) throw new DOMException("nothing was chosen", "NotFoundError");
  const permission = await chosen.requestPermission({ mode: "read" });
  if (permission !== "granted") throw new DOMException("not allowed", "NotAllowedError");
  library = ofHandle(await libraryIn(chosen));
  opened.clear();
  return library.name;
}

export async function library_forget() {
  library = chosen = null;
  opened.clear();
  await stored((handles) => handles.delete("library"));
  return null;
}

// The database's size and date, and its journal's (-1 where there is none).
export async function library_stamp() {
  const library = await reach().catch(() => null);
  if (!library) return null;
  const database = await library.file("database/Photos.sqlite");
  let journal = null;
  try { journal = await library.file("database/Photos.sqlite-wal"); } catch {}
  return [database.size, database.lastModified, journal ? journal.size : -1, journal ? journal.lastModified : 0];
}

// A file is opened (its size comes back), read in pieces, and closed.
export async function library_open(path) {
  const file = await (await reach()).file(path);
  opened.set(path, file);
  return file.size;
}

export async function library_read(path, from, length) {
  return new Uint8Array(await opened.get(path).slice(from, from + length).arrayBuffer());
}

export function library_close(path) {
  opened.delete(path);
}

// The files in the folders of `path`, each as "folder/name".
export async function library_files(path) {
  const library = await reach();
  const files = [];
  for (const name of await library.list(path)) {
    if (!name.endsWith("/")) continue;
    for (const inside of await library.list(path + "/" + name.slice(0, -1))) {
      if (!inside.endsWith("/")) files.push(name + inside);
    }
  }
  return files;
}

// Have the library's database read in a worker: another running of the app's own module
// (`photos_worker`), which reads the database a piece at a time from where it lies and
// sends back what it holds. The worker is ended afterwards, and its memory with it.
export async function library_read_in_worker(module, name) {
  const library = await reach();
  const database = await library.file("database/Photos.sqlite");
  let journal = null;
  try { journal = await library.file("database/Photos.sqlite-wal"); } catch {}
  const originals = await library_files("originals");
  // The app's own script, from beside this one. It starts the module, which finds itself
  // with no window and waits to be asked.
  const app = new URL("../../laika_web.js", import.meta.url).href;
  const source = `import init from ${JSON.stringify(app)};
self.onmessage = (event) => { self.onmessage = null; init({ module_or_path: event.data }); };`;
  const script = URL.createObjectURL(new Blob([source], { type: "text/javascript" }));
  const worker = new Worker(script, { type: "module" });
  try {
    return await new Promise((resolve, reject) => {
      worker.onerror = (event) => reject(new Error(event.message || "the worker stopped"));
      worker.onmessageerror = () => reject(new Error("the worker's answer couldn't be read"));
      worker.onmessage = (event) => {
        if (event.data === "ready") worker.postMessage({ name, database, journal, originals });
        else if (event.data && typeof event.data.contents === "string") resolve(event.data.contents);
        else reject(new Error((event.data && event.data.error) || "the worker gave no answer"));
      };
      worker.postMessage(module);
    });
  } finally {
    worker.terminate();
    URL.revokeObjectURL(script);
  }
}
"#)]
extern "C" {
    fn library_can_choose() -> bool;
    #[wasm_bindgen(catch)]
    async fn library_choose() -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn library_kept() -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn library_allow() -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn library_forget() -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn library_stamp() -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn library_open(path: &str) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn library_read(path: &str, from: f64, length: f64) -> Result<JsValue, JsValue>;
    fn library_close(path: &str);
    #[wasm_bindgen(catch)]
    async fn library_files(path: &str) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn library_read_in_worker(module: JsValue, name: &str) -> Result<JsValue, JsValue>;
}

/// Why a library wasn't opened.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// The file dialog was closed without a choice.
    Cancelled,
    /// What was chosen is no Photos library and has none in it.
    NotALibrary,
    /// The browser, or its visitor, said no.
    Denied,
    Other(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Cancelled => write!(f, "No folder was chosen"),
            Refused::NotALibrary => write!(f, "There is no Photos library there. Choose Photos Library in Pictures, or the Pictures folder itself."),
            Refused::Denied => write!(f, "The browser didn't allow the folder to be read"),
            Refused::Other(why) => write!(f, "The folder couldn't be opened: {why}"),
        }
    }
}

fn named(error: &JsValue) -> String {
    js_sys::Reflect::get(error, &"name".into()).ok().and_then(|name| name.as_string()).unwrap_or_default()
}

fn said(error: &JsValue) -> String {
    let message = js_sys::Reflect::get(error, &"message".into()).ok().and_then(|message| message.as_string());
    error.as_string().or(message).unwrap_or_else(|| format!("{error:?}"))
}

fn refused(error: JsValue) -> Refused {
    match named(&error).as_str() {
        "AbortError" => Refused::Cancelled,
        "NotFoundError" => Refused::NotALibrary,
        "NotAllowedError" | "SecurityError" => Refused::Denied,
        _ => Refused::Other(said(&error)),
    }
}

/// Whether this page can ask for a folder at all: the browser has to know how, and the page
/// has to be shown on its own (a page inside another's frame may not ask).
pub fn can_choose() -> bool {
    library_can_choose()
}

/// Ask for the library with the browser's folder dialog. This has to come from a click. The
/// library's name comes back.
pub async fn choose() -> Result<String, Refused> {
    library_choose().await.map(|name| name.as_string().unwrap_or_default()).map_err(refused)
}

/// A library chosen on an earlier visit.
#[derive(Debug, PartialEq)]
pub enum Kept {
    None,
    /// It is known, by this name, and the browser wants its visitor asked again ([`allow`]).
    Asks(String),
    /// It can be read now.
    Open(String),
}

pub async fn kept() -> Kept {
    let Ok(found) = library_kept().await else { return Kept::None };
    if found.is_null() {
        return Kept::None;
    }
    let found = js_sys::Array::from(&found);
    let name = found.get(0).as_string().unwrap_or_default();
    if found.get(1).as_string().as_deref() == Some("granted") { Kept::Open(name) } else { Kept::Asks(name) }
}

/// Ask to read the library chosen on an earlier visit. This has to come from a click.
pub async fn allow() -> Result<String, Refused> {
    library_allow().await.map(|name| name.as_string().unwrap_or_default()).map_err(refused)
}

/// Let go of the library: it is not read again until it is chosen again.
#[allow(dead_code, reason = "for a way to stop following from the page, which there isn't yet")]
pub async fn forget() {
    let _ = library_forget().await;
}

/// How the library's database stands now, or `None` if it can't be seen.
pub async fn stamp() -> Option<Stamp> {
    let found = library_stamp().await.ok().filter(|found| !found.is_null())?;
    let found: Vec<f64> = js_sys::Array::from(&found).iter().filter_map(|number| number.as_f64()).collect();
    let [size, written, journal, journal_written] = found[..] else { return None };
    Some(Stamp::of((size as u64, written), (journal >= 0.0).then_some((journal as u64, journal_written))))
}

/// A whole file of the library, by its path inside it. It is read in pieces, so that the
/// browser never holds a second copy of a large one.
pub async fn read(path: &str) -> Result<Vec<u8>, String> {
    const PIECE: f64 = 32.0 * 1024.0 * 1024.0;
    let size = library_open(path).await.map_err(|error| said(&error))?.as_f64().unwrap_or(0.0);
    let mut bytes = vec![0; size as usize];
    let mut at = 0.0;
    let mut read = Ok(());
    while at < size {
        let length = PIECE.min(size - at);
        match library_read(path, at, length).await {
            Ok(piece) => {
                let piece = js_sys::Uint8Array::from(piece);
                if piece.length() as f64 != length {
                    read = Err(format!("{path} changed while it was read"));
                    break;
                }
                piece.copy_to(&mut bytes[at as usize..(at + length) as usize]);
            }
            Err(error) => {
                read = Err(said(&error));
                break;
            }
        }
        at += length;
    }
    library_close(path);
    read.map(|()| bytes)
}

/// The path a library called `name` is known by in the catalog. There is no such path on
/// any disk: it is what [`inside`] takes apart again.
pub fn root(name: &str) -> PathBuf {
    Path::new("/").join(name)
}

/// Where in the library the file at a catalog path is: `originals/A/IMG.nef`.
pub fn inside(path: &Path) -> Option<String> {
    let parts: Vec<_> = path.components().skip(2).map(|part| part.as_os_str().to_string_lossy().into_owned()).collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Read the library through: what `apple_photos::read_library` does on a Mac. It is read in
/// a worker (`photos_worker`), so that the database is never held here. Where no worker
/// will start, it is read here after all.
pub async fn read_library(name: &str) -> Result<LibraryContents, ReadError> {
    match library_read_in_worker(wasm_bindgen::module(), name).await {
        Ok(contents) => {
            if let Some(contents) = contents.as_string().as_deref().and_then(LibraryContents::from_json) {
                return Ok(contents);
            }
            log::warn!("the worker's reading of the library couldn't be made out: reading it here");
        }
        Err(error) => log::warn!("the library wasn't read in a worker ({}): reading it here", said(&error)),
    }
    read_here(name).await
}

/// The library read where the app runs, its database held whole while it is.
async fn read_here(name: &str) -> Result<LibraryContents, ReadError> {
    let io = |why: String| ReadError::Io(std::io::Error::other(why));
    // Photos may write while this reads. A file that changed under the reading is read again.
    let mut database = Err(String::new());
    for _ in 0..3 {
        database = read("database/Photos.sqlite").await;
        if database.is_ok() {
            break;
        }
    }
    let database = database.map_err(io)?;
    let journal = read("database/Photos.sqlite-wal").await.unwrap_or_default();
    let files = library_files("originals").await.map_err(|error| io(said(&error)))?;
    let there: HashSet<String> = js_sys::Array::from(&files).iter().filter_map(|file| file.as_string()).collect();
    let library = root(name);
    let originals = library.join("originals");
    let exists = |original: &Path| original.strip_prefix(&originals).is_ok_and(|inside| there.contains(inside.to_string_lossy().as_ref()));
    apple_photos::read_bytes(&library, database, &journal, &exists)
}

/// Photos' own small picture of the photo whose original is at `original` (about 540 by
/// 360), or its larger one (about 1080 by 720): JPEG bytes. Photos keeps them beside the
/// originals, under the original's own name.
pub async fn preview(original: &Path, small: bool) -> Option<Vec<u8>> {
    let stem = original.file_stem()?.to_string_lossy().into_owned();
    let shelf = stem.chars().next()?.to_ascii_uppercase();
    let path = if small { format!("resources/derivatives/masters/{shelf}/{stem}_4_5005_c.jpeg") } else { format!("resources/derivatives/{shelf}/{stem}_1_105_c.jpeg") };
    read(&path).await.ok()
}

/// The original itself.
pub async fn original(original: &Path) -> Result<Vec<u8>, String> {
    read(&inside(original).ok_or("This photo is not in the library")?).await
}
