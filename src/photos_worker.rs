//! The app, run a second time in a page's worker, to read a Photos library's database.
//!
//! The database is hundreds of megabytes, and reading it where the app itself runs means
//! holding it there, in memory that a page's module never gives back. A worker is another
//! running of the same module with memory of its own, and it can do what the page can't:
//! read a piece of a file and wait for it. So SQLite runs here and asks for the database a
//! piece at a time (`apple_photos::read_paged`), what was read goes back to the page as
//! text, and the worker is ended, which gives back everything it took.
//!
//! `main` comes here when it finds itself with no window. The page's side is
//! `photos_page::read_library`.

use std::collections::HashSet;
use std::path::Path;

use wasm_bindgen::prelude::*;

use crate::apple_photos;

fn part(of: &JsValue, name: &str) -> JsValue {
    js_sys::Reflect::get(of, &name.into()).unwrap_or(JsValue::UNDEFINED)
}

fn said(error: &JsValue) -> String {
    error.as_string().or_else(|| part(error, "message").as_string()).unwrap_or_else(|| format!("{error:?}"))
}

/// Tell the page something.
fn tell(scope: &JsValue, message: &JsValue) {
    if let Ok(post) = part(scope, "postMessage").dyn_into::<js_sys::Function>() {
        let _ = post.call1(scope, message);
    }
}

/// Wait for a library to read, read it, and send back what it holds (or why it couldn't
/// be read).
pub fn serve() {
    let scope: JsValue = js_sys::global().into();
    let asked = Closure::<dyn FnMut(JsValue)>::new({
        let scope = scope.clone();
        move |event: JsValue| {
            let answer = js_sys::Object::new();
            let (key, value) = match read(&part(&event, "data")) {
                Ok(contents) => ("contents", contents),
                Err(error) => ("error", error),
            };
            let _ = js_sys::Reflect::set(&answer, &key.into(), &value.into());
            tell(&scope, &answer);
        }
    });
    let _ = js_sys::Reflect::set(&scope, &"onmessage".into(), asked.as_ref());
    asked.forget();
    tell(&scope, &"ready".into());
}

/// What the page asked to have read: the library's name, its database and journal as the
/// browser's files, and the originals it has, each as "folder/name".
fn read(asked: &JsValue) -> Result<String, String> {
    let name = part(asked, "name").as_string().ok_or("no library was named")?;
    let database: web_sys::Blob = part(asked, "database").dyn_into().map_err(|_| "no database was handed over")?;
    let reader = web_sys::FileReaderSync::new().map_err(|error| said(&error))?;
    let piece = {
        let reader = reader.clone();
        move |file: &web_sys::Blob, from: usize, into: &mut [u8]| -> bool {
            let Ok(slice) = file.slice_with_f64_and_f64(from as f64, (from + into.len()) as f64) else { return false };
            let Ok(bytes) = reader.read_as_array_buffer(&slice) else { return false };
            let bytes = js_sys::Uint8Array::new(&bytes);
            if bytes.length() as usize != into.len() {
                return false;
            }
            bytes.copy_to(into);
            true
        }
    };
    // The journal is read whole: it is the last things written, not the library.
    let journal = match part(asked, "journal").dyn_into::<web_sys::Blob>() {
        Ok(file) => {
            let mut bytes = vec![0; file.size() as usize];
            if !piece(&file, 0, &mut bytes) {
                return Err("The library's journal changed while it was read".into());
            }
            bytes
        }
        Err(_) => Vec::new(),
    };
    let there: HashSet<String> = js_sys::Array::from(&part(asked, "originals")).iter().filter_map(|file| file.as_string()).collect();
    let library = crate::photos_page::root(&name);
    let originals = library.join("originals");
    let exists = |original: &Path| original.strip_prefix(&originals).is_ok_and(|inside| there.contains(inside.to_string_lossy().as_ref()));
    let size = database.size() as usize;
    let read = Box::new(move |from: usize, into: &mut [u8]| piece(&database, from, into));
    apple_photos::read_paged(&library, size, read, &journal, &exists).map(|contents| contents.to_json()).map_err(|error| error.to_string())
}
