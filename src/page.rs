//! What the browser gives the page that GPUI's web platform doesn't pass on: the files a
//! visitor picks or drops (the platform has no file dialog, and swallows drops), somewhere
//! to keep things between visits (IndexedDB, which answers later, never at once), and a way
//! to hand a finished file back.

use futures::channel::mpsc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use crate::handed::Handed;

/// Tell the page the app has drawn: what it shows while the app loads and starts gives way
/// to the app on this, not before.
pub fn ready() {
    if let Some(window) = web_sys::window()
        && let Ok(drawn) = web_sys::Event::new("laika-ready")
    {
        let _ = window.dispatch_event(&drawn);
    }
}

/// The kinds of file the picker offers: what `imaging::decode::decode_named` reads. (The
/// RAW endings are the common ones; any RAW the decoder knows can be dropped.)
const KINDS: &str = "image/jpeg,image/png,image/tiff,.dng,.nef,.nrw,.cr2,.cr3,.arw,.raf,.orf,.rw2,.pef,.srw";

/// The browser's file picker, kept as a hidden input on the page.
pub struct Picker {
    input: web_sys::HtmlInputElement,
}

impl Picker {
    /// Show the picker. What is picked arrives on the channel [`files`] gave.
    pub fn open(&self) {
        self.input.click();
    }
}

/// Starts listening for picked and dropped files: the picker, and where they arrive, each
/// pick or drop as one lot.
pub fn files() -> Option<(Picker, mpsc::UnboundedReceiver<Vec<Handed>>)> {
    let window = web_sys::window()?;
    let document = window.document()?;
    let (sender, receiver) = mpsc::unbounded();

    let input: web_sys::HtmlInputElement = document.create_element("input").ok()?.unchecked_into();
    input.set_type("file");
    input.set_accept(KINDS);
    input.set_multiple(true);
    input.set_hidden(true);
    document.body()?.append_child(&input).ok()?;
    let picked = Closure::<dyn FnMut(web_sys::Event)>::new({
        let (input, sender) = (input.clone(), sender.clone());
        move |_| {
            read(input.files(), &sender);
            // So picking the same file again is a change too.
            input.set_value("");
        }
    });
    input.add_event_listener_with_callback("change", picked.as_ref().unchecked_ref()).ok()?;
    picked.forget();

    // GPUI's canvas cancels drops without stopping them, so they still reach the window.
    let dropped = Closure::<dyn FnMut(web_sys::DragEvent)>::new(move |event: web_sys::DragEvent| {
        event.prevent_default();
        read(event.data_transfer().and_then(|data| data.files()), &sender);
    });
    window.add_event_listener_with_callback("drop", dropped.as_ref().unchecked_ref()).ok()?;
    dropped.forget();
    let over = Closure::<dyn FnMut(web_sys::DragEvent)>::new(|event: web_sys::DragEvent| event.prevent_default());
    window.add_event_listener_with_callback("dragover", over.as_ref().unchecked_ref()).ok()?;
    over.forget();

    Some((Picker { input }, receiver))
}

/// Read every file in `list` and send them on together, in the order they were listed.
fn read(list: Option<web_sys::FileList>, sender: &mpsc::UnboundedSender<Vec<Handed>>) {
    let Some(list) = list else { return };
    let files: Vec<web_sys::File> = (0..list.length()).filter_map(|i| list.get(i)).collect();
    if files.is_empty() {
        return;
    }
    let sender = sender.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let mut handed = Vec::with_capacity(files.len());
        for file in files {
            if let Ok(buffer) = wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await {
                handed.push(Handed { name: file.name(), bytes: js_sys::Uint8Array::new(&buffer).to_vec() });
            }
        }
        let _ = sender.unbounded_send(handed);
    });
}

// The browser's storage: one IndexedDB store of named byte arrays. (Written here as the
// JavaScript it is: the same in Rust is several times as long.)
#[wasm_bindgen(inline_js = r#"
// Storage identity predates the rename. Keep it so saved work is still found on this origin.
const NAME = "silverprint";
const STORE = "kept";

function open() {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open(NAME, 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

export async function kept_all() {
  const db = await open();
  return new Promise((resolve, reject) => {
    const all = [];
    const tx = db.transaction(STORE, "readonly");
    const cursor = tx.objectStore(STORE).openCursor();
    cursor.onsuccess = () => {
      const at = cursor.result;
      if (at) {
        all.push([at.key, at.value]);
        at.continue();
      }
    };
    tx.oncomplete = () => { db.close(); resolve(all); };
    tx.onerror = tx.onabort = () => { db.close(); reject(tx.error); };
  });
}

// Ask the browser not to clear what the page keeps when the disk runs short (it otherwise
// may, without a word). Whether it agreed, and how much room there is and is used.
export async function keep_for_good() {
  if (!navigator.storage || !navigator.storage.persist) return null;
  const agreed = (await navigator.storage.persisted()) || (await navigator.storage.persist());
  const { quota = 0, usage = 0 } = await navigator.storage.estimate();
  return [agreed, quota, usage];
}

export async function keep_all(changes) {
  const db = await open();
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE, "readwrite");
    const store = tx.objectStore(STORE);
    for (const [name, bytes] of changes) {
      if (bytes) store.put(bytes, name); else store.delete(name);
    }
    tx.oncomplete = () => { db.close(); resolve(null); };
    tx.onerror = tx.onabort = () => { db.close(); reject(tx.error); };
  });
}
"#)]
extern "C" {
    #[wasm_bindgen(catch)]
    async fn kept_all() -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn keep_all(changes: js_sys::Array) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn keep_for_good() -> Result<JsValue, JsValue>;
}

/// Ask the browser to hold on to what the page keeps. A browser may clear a page's storage
/// when the disk is nearly full, and says nothing when it does; one that agrees to this
/// won't. Whether it agreed comes back, with the megabytes the page may use and does.
pub async fn hold_storage() -> Option<(bool, f64, f64)> {
    let answer = keep_for_good().await.ok().filter(|answer| !answer.is_null())?;
    let answer = js_sys::Array::from(&answer);
    Some((answer.get(0).as_bool()?, answer.get(1).as_f64()? / 1e6, answer.get(2).as_f64()? / 1e6))
}

// Handing a file back. Where the page is shown by Claude (it is published as an artifact),
// that goes through the viewer's own "save this file?" (the `downloads` capability): a page
// in that frame may not start a download itself. Served on its own, it is the browser's
// ordinary download.
#[wasm_bindgen(inline_js = r#"
export async function save_file(name, bytes) {
  const data = new Blob([bytes]);
  if (window.claude && window.claude.use) {
    const downloads = await window.claude.use("downloads");
    if (!downloads) throw { code: "unavailable", message: "Files can't be saved from this view." };
    await downloads.save({ filename: name, data });
    return null;
  }
  const link = document.createElement("a");
  link.href = URL.createObjectURL(data);
  link.download = name;
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(link.href), 60000);
  return null;
}
"#)]
extern "C" {
    #[wasm_bindgen(catch)]
    async fn save_file(name: &str, bytes: js_sys::Uint8Array) -> Result<JsValue, JsValue>;
}

/// Why a file wasn't handed over.
#[derive(Debug, PartialEq)]
pub enum NotSaved {
    /// Whoever is using the page said no to this file.
    Declined,
    /// The page can't hand files over here, or this one was refused: a sentence saying why.
    Refused(String),
}

/// Offer `bytes` to whoever is using the page as a file called `name`. It comes back `Ok`
/// once they have agreed to keep it.
pub async fn save(name: &str, bytes: &[u8]) -> Result<(), NotSaved> {
    save_file(name, js_sys::Uint8Array::from(bytes)).await.map(|_| ()).map_err(|error| {
        let code = js_sys::Reflect::get(&error, &"code".into()).ok().and_then(|code| code.as_string());
        if code.as_deref() == Some("declined") { NotSaved::Declined } else { NotSaved::Refused(said(error)) }
    })
}

fn said(error: JsValue) -> String {
    error.as_string().or_else(|| js_sys::Reflect::get(&error, &"message".into()).ok()?.as_string()).unwrap_or_else(|| format!("{error:?}"))
}

/// Everything the page kept on earlier visits, by name. An error when the browser won't
/// say (storage is off, or this is a private window that has none).
pub async fn kept() -> Result<Vec<(String, Vec<u8>)>, String> {
    let all = js_sys::Array::from(&kept_all().await.map_err(said)?);
    Ok(all
        .iter()
        .filter_map(|entry| {
            let entry = js_sys::Array::from(&entry);
            Some((entry.get(0).as_string()?, js_sys::Uint8Array::new(&entry.get(1)).to_vec()))
        })
        .collect())
}

/// Keep each of these under its name, or with `None` forget what was kept under it. All of
/// them are kept, or none is.
pub async fn keep(changes: &[(String, Option<std::sync::Arc<Vec<u8>>>)]) -> Result<(), String> {
    let list = js_sys::Array::new();
    for (name, bytes) in changes {
        let value = bytes.as_ref().map_or(JsValue::NULL, |bytes| js_sys::Uint8Array::from(&bytes[..]).into());
        list.push(&js_sys::Array::of2(&name.into(), &value));
    }
    keep_all(list).await.map(|_| ()).map_err(said)
}
