//! Laika: a Lightroom-style photo library and develop app built on mkit.

#[cfg(test)]
extern crate gpui_pre as gpui;

mod app;
mod app_paths;
#[cfg(test)]
mod app_tests;
mod apple_photos;
mod assets;
mod catalog;
mod catalogs;
mod color_grading;
mod collections;
mod color_mixer;
mod copies;
mod crop;
mod culling;
mod db;
mod detail_panel;
mod develop;
mod display;
mod export;
mod export_dialog;
// (Only a page fetches, and the tests.)
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
mod fetched;
mod filter;
mod filter_bar;
mod folders;
mod folders_panel;
mod gallery;
mod handed;
#[cfg(all(test, target_os = "macos"))]
mod grade_reference;
mod histogram;
mod history;
mod host;
mod imaging;
mod importer;
#[cfg(target_family = "wasm")]
mod kept;
mod lens_panel;
mod ingest;
mod library;
mod look_panels;
mod metadata;
#[cfg(target_family = "wasm")]
mod page;
#[cfg(target_family = "wasm")]
mod photos_page;
mod photos_sync;
#[cfg(target_family = "wasm")]
mod photos_worker;
mod prefs;
mod preset_panel;
mod presets;
mod review;
mod save;
mod selection;
mod shelf;
mod smart;
mod smart_editor;
mod smart_preview;
mod sync_settings;
mod target;
mod thumbs;
mod timeline;
mod tone_curve;
mod ui;
mod edit_in;
mod external;
mod mask_finder;
mod masking;
mod masks_panel;
mod reference;
mod soft_proof;
mod white_picker;
mod zoom;
mod xmp_sync;

#[cfg(not(target_family = "wasm"))]
use gpui_platform::application;
use gpui_pre::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

/// The faces the page draws with. A browser gives GPUI no fonts: the interface's is the one
/// its web platform takes for the system's, and the other is [`ui::MONO`] there.
#[cfg(target_family = "wasm")]
fn add_fonts(cx: &mut App) {
    use std::borrow::Cow;
    let fonts: [&'static [u8]; 4] = [
        include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf"),
        include_bytes!("../assets/fonts/IBMPlexSans-Medium.ttf"),
        include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf"),
        include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf"),
    ];
    cx.text_system().add_fonts(fonts.into_iter().map(Cow::Borrowed).collect()).expect("the embedded fonts load");
}

/// GPUI on this platform. In a browser that is its web platform on the page's one thread
/// (webasm/plan.md), with panics and logs sent to the console.
fn platform() -> gpui_pre::Application {
    #[cfg(target_family = "wasm")]
    {
        gpui_platform::web_init();
        gpui_platform::single_threaded_web()
    }
    #[cfg(not(target_family = "wasm"))]
    application()
}

/// The theme and key bindings the app and its components need, set up before any window.
pub fn init(cx: &mut App) {
    #[cfg(target_family = "wasm")]
    add_fonts(cx);
    gpui_kit::init(cx);
    mkit::core::theme::set_theme(cx, ui::COMPACT_DARK);
    cx.bind_keys(mkit::button::default_key_bindings());
    cx.bind_keys(mkit::icon_button::default_key_bindings());
    cx.bind_keys(mkit::segmented_control::default_key_bindings());
    cx.bind_keys(mkit::precision_slider::default_key_bindings());
    cx.bind_keys(mkit::slider::default_key_bindings());
    cx.bind_keys(mkit::select::default_key_bindings());
    cx.bind_keys(mkit::disclosure::default_key_bindings());
    cx.bind_keys(mkit::viewport::default_key_bindings());
    cx.bind_keys(mkit::search_field::default_key_bindings());
    cx.bind_keys(typing_keys(mkit::text_field::default_key_bindings()));
    cx.bind_keys(mkit::tag_input::default_key_bindings());
    cx.bind_keys(mkit::dialog::default_key_bindings());
    cx.bind_keys(mkit::inline_alert::default_key_bindings());
    cx.bind_keys(mkit::toast::default_key_bindings());
    cx.bind_keys(mkit::tree::default_key_bindings());
    cx.bind_keys(mkit::histogram::default_key_bindings());
    cx.bind_keys(mkit::switch::default_key_bindings());
    cx.bind_keys(mkit::colour_tools::default_key_bindings());
    cx.bind_keys(mkit::context_menu::default_key_bindings());
    cx.bind_keys(mkit::checkbox::default_key_bindings());
    cx.bind_keys(mkit::split_pane::default_key_bindings());
    cx.bind_keys(mkit::layer_panel::default_key_bindings());
    cx.bind_keys(mkit::toggle_button::default_key_bindings());
    cx.bind_keys(mkit::virtual_list::default_key_bindings());
    cx.bind_keys(mkit::scrubbable_number_field::default_key_bindings());
    cx.bind_keys(app::key_bindings());
}

/// A text field's keys. In a browser the paste keys are left to the browser: a page may not
/// read the clipboard when it likes, it is handed what is pasted, and GPUI's web platform
/// passes that on to the field. A paste key the field took for itself would stop the browser
/// pasting, and find nothing on a clipboard it can't read.
fn typing_keys(bindings: impl IntoIterator<Item = gpui_pre::KeyBinding>) -> Vec<gpui_pre::KeyBinding> {
    bindings.into_iter().filter(|binding| !cfg!(target_family = "wasm") || !binding.action().name().ends_with("::Paste")).collect()
}

fn main() {
    // Started in a page's worker, the app is there to read a Photos library and nothing
    // else: there is no window to open.
    #[cfg(target_family = "wasm")]
    if web_sys::window().is_none() {
        return photos_worker::serve();
    }
    // Files and folders opened with Laika (Finder "Open With", `open -a`) start an import.
    // They can arrive before the window exists, so they queue on a channel.
    let (opened_tx, opened_rx) = futures::channel::mpsc::unbounded::<Vec<std::path::PathBuf>>();
    #[cfg(target_os = "linux")]
    {
        // Desktop entries pass local paths as argv. Keep their native encoding.
        let mut paths_only = false;
        let paths = std::env::args_os()
            .skip(1)
            .filter_map(|arg| {
                if !paths_only && arg == "--" {
                    paths_only = true;
                    return None;
                }
                (paths_only || !arg.as_encoded_bytes().starts_with(b"-")).then(|| arg.into())
            })
            .collect::<Vec<_>>();
        if !paths.is_empty() {
            let _ = opened_tx.unbounded_send(paths);
        }
    }
    let app = platform().with_assets(assets::Assets);
    app.on_open_urls(move |urls| {
        let paths: Vec<_> = urls.iter().filter_map(|url| file_url_path(url)).collect();
        if !paths.is_empty() {
            let _ = opened_tx.unbounded_send(paths);
        }
    });
    app.run(move |cx: &mut App| {
        init(cx);
        // A page first puts back what it kept on earlier visits, which the browser hands
        // over in its own time: the window, and the catalog in it, open after that.
        #[cfg(target_family = "wasm")]
        cx.spawn(async move |cx| {
            kept::restore().await;
            cx.update(|cx| open_window(cx, opened_rx));
        })
        .detach();
        #[cfg(not(target_family = "wasm"))]
        open_window(cx, opened_rx);
    });
}

/// Open the app's one window, and start taking what is opened with the app.
fn open_window(cx: &mut App, mut opened_rx: futures::channel::mpsc::UnboundedReceiver<Vec<std::path::PathBuf>>) {
    let bounds = Bounds::centered(None, size(px(1440.0), px(900.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(1100.0), px(700.0))),
        titlebar: Some(TitlebarOptions { title: Some("Laika".into()), ..Default::default() }),
        #[cfg(target_os = "linux")]
        app_id: Some("dev.laika.app".into()),
        ..Default::default()
    };
    let window = cx
        .open_window(options, |window, cx| cx.new(|cx| app::Laika::new(window, cx)))
        .expect("open the Laika window");
    // The page keeps its own "starting" up until the app is on the canvas: a frame has been
    // drawn by the time the frame after it begins.
    #[cfg(target_family = "wasm")]
    let _ = window.update(cx, |_, window, _| window.on_next_frame(|window, _| window.on_next_frame(|_, _| page::ready())));
    cx.spawn(async move |cx| {
        use futures::StreamExt;
        while let Some(paths) = opened_rx.next().await {
            let _ = window.update(cx, |view, _, cx| view.open_import_with(paths, cx));
        }
    })
    .detach();
    // One window: closing it quits, so quit-time saving and backups always run.
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    cx.activate(true);
}

/// The path in a `file://` URL, with percent escapes decoded.
fn file_url_path(url: &str) -> Option<std::path::PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?, 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(std::path::PathBuf::from(String::from_utf8(out).ok()?))
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_file_urls() {
        assert_eq!(
            super::file_url_path("file:///Volumes/NIKON%20D3000/DCIM/"),
            Some(std::path::PathBuf::from("/Volumes/NIKON D3000/DCIM/"))
        );
        assert_eq!(super::file_url_path("https://example.com"), None);
    }
}
