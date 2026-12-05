//! What the browser gives the page that GPUI's web platform doesn't pass on: a clock, and
//! the files a visitor picks or drops (the platform has no file dialog, and swallows drops).

use futures::channel::mpsc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

/// Milliseconds since the page opened, with a fraction.
pub fn now() -> f64 {
    web_sys::window().and_then(|window| window.performance()).map_or(0.0, |clock| clock.now())
}

/// A file handed to the page: its name and what is in it.
pub struct Opened {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// The browser's file picker, kept as a hidden input on the page.
pub struct Picker {
    input: web_sys::HtmlInputElement,
}

impl Picker {
    /// Show the picker. The file arrives on the channel [`files`] gave.
    pub fn open(&self) {
        self.input.click();
    }
}

/// Starts listening for picked and dropped image files: the picker, and where they arrive.
pub fn files() -> Option<(Picker, mpsc::UnboundedReceiver<Opened>)> {
    let window = web_sys::window()?;
    let document = window.document()?;
    let (sender, receiver) = mpsc::unbounded();

    let input: web_sys::HtmlInputElement = document.create_element("input").ok()?.unchecked_into();
    input.set_type("file");
    input.set_accept("image/jpeg,image/png");
    input.set_hidden(true);
    document.body()?.append_child(&input).ok()?;
    let picked = Closure::<dyn FnMut(web_sys::Event)>::new({
        let (input, sender) = (input.clone(), sender.clone());
        move |_| {
            read_first(input.files(), &sender);
            // So picking the same file again is a change too.
            input.set_value("");
        }
    });
    input.add_event_listener_with_callback("change", picked.as_ref().unchecked_ref()).ok()?;
    picked.forget();

    // GPUI's canvas cancels drops without stopping them, so they still reach the window.
    let dropped = Closure::<dyn FnMut(web_sys::DragEvent)>::new(move |event: web_sys::DragEvent| {
        event.prevent_default();
        read_first(event.data_transfer().and_then(|data| data.files()), &sender);
    });
    window.add_event_listener_with_callback("drop", dropped.as_ref().unchecked_ref()).ok()?;
    dropped.forget();
    let over = Closure::<dyn FnMut(web_sys::DragEvent)>::new(|event: web_sys::DragEvent| event.prevent_default());
    window.add_event_listener_with_callback("dragover", over.as_ref().unchecked_ref()).ok()?;
    over.forget();

    Some((Picker { input }, receiver))
}

/// Read the first of `list` and send it on. (One photo at a time here.)
fn read_first(list: Option<web_sys::FileList>, sender: &mpsc::UnboundedSender<Opened>) {
    let Some(file) = list.and_then(|list| list.get(0)) else { return };
    let (name, bytes, sender) = (file.name(), file.array_buffer(), sender.clone());
    wasm_bindgen_futures::spawn_local(async move {
        if let Ok(buffer) = wasm_bindgen_futures::JsFuture::from(bytes).await {
            let _ = sender.unbounded_send(Opened { name, bytes: js_sys::Uint8Array::new(&buffer).to_vec() });
        }
    });
}
