//! Laika: a Lightroom-style photo library and develop app built on mkit.

#[cfg(test)]
extern crate gpui_pre as gpui;

mod activity;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod actions;
mod album;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod publish;
mod annotate;
mod app;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod backup;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod cli;
mod app_paths;
mod appearance;
#[cfg(test)]
mod app_tests;
mod apple_photos;
mod assets;
mod before_after;
mod capture_time;
mod capture_editor;
mod catalog;
mod catalogs;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod catalog_transfer;
mod color_grading;
mod collections;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod command_tools;
mod color_mixer;
mod point_colour_panel;
mod copies;
mod crop;
mod cutout_controls;
mod culling;
mod db;
mod dates;
mod detail_panel;
#[cfg(not(target_family = "wasm"))]
mod diagnostics;
mod develop;
mod develop_help;
mod develop_defaults;
mod display;
mod export;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod enhance;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod merge;
mod export_dialog;
#[cfg(not(target_family = "wasm"))]
mod save_copy;
#[cfg(not(target_family = "wasm"))]
mod printing;
#[cfg(not(target_family = "wasm"))]
mod slideshow;
mod video;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod video_loupe;
// (Only a page fetches, and the tests.)
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
mod fetched;
mod file_manager;
mod filter;
mod filter_bar;
mod folders;
mod folders_panel;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod folder_watch;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod tether;
mod gallery;
mod geo;
mod gpx;
mod map;
mod tiles_net;
mod handed;
#[cfg(all(test, target_os = "macos"))]
mod grade_reference;
mod histogram;
mod hdr_preview;
mod view_aids;
mod history;
mod host;
mod imaging;
mod importer;
mod import_sources;
#[cfg(target_family = "wasm")]
mod kept;
mod lens_panel;
#[cfg(target_os = "linux")]
mod linux_open;
mod ingest;
mod library;
mod library_behavior;
mod library_index;
mod filmstrip;
mod filename;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod lightroom;
mod look_panels;
mod negative_panel;
mod metadata;
mod metadata_policy;
mod photo_metadata;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod menus;
#[cfg(target_family = "wasm")]
mod page;
mod places;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod people;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod similar;
#[cfg(target_family = "wasm")]
mod photos_page;
mod photos_sync;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod performance;
#[cfg(target_family = "wasm")]
mod photos_worker;
mod prefs;
mod settings;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod settings_guide;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod preferences;
mod preset_panel;
mod quick_develop;
mod presets;
mod review;
mod save;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod startup;
mod stacks;
mod strings;
mod keywords;
mod selection;
mod shelf;
mod shortcuts;
mod smart;
mod smart_editor;
mod smart_preview;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod storage;
mod sync_settings;
mod target;
mod thumbs;
mod timeline;
mod tone_curve;
mod ui;
mod undo;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod network;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod plugins;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod updates;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod welcome;
mod web_link;
mod edit_in;
#[cfg(not(target_family = "wasm"))]
mod photo_exchange;
mod external;
mod mask_finder;
mod masking;
mod masks_panel;
mod reference;
mod region;
mod runtime_options;
mod retouch;
mod soft_proof;
mod white_picker;
mod workspace;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod second_window;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod cull_mode;
mod zoom;
mod xmp_sync;

#[cfg(not(target_family = "wasm"))]
use gpui_platform::application;
use gpui_pre::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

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
    #[cfg(any(target_os = "macos", target_os = "linux", target_family = "wasm"))]
    assets::load_fonts(cx).expect("the embedded IBM Plex fonts load");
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
    cx.bind_keys(typing_keys(mkit::text_area::default_key_bindings()));
    cx.bind_keys(album::page_editor::key_bindings());
    cx.bind_keys(mkit::tag_input::default_key_bindings());
    cx.bind_keys(mkit::combobox::default_key_bindings());
    cx.bind_keys(mkit::dialog::default_key_bindings());
    cx.bind_keys(mkit::inline_alert::default_key_bindings());
    cx.bind_keys(mkit::toast::default_key_bindings());
    cx.bind_keys(mkit::tree::default_key_bindings());
    cx.bind_keys(mkit::histogram::default_key_bindings());
    cx.bind_keys(mkit::switch::default_key_bindings());
    cx.bind_keys(mkit::colour_tools::default_key_bindings());
    cx.bind_keys(mkit::context_menu::default_key_bindings());
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    cx.bind_keys(mkit::command_palette::default_key_bindings());
    #[cfg(target_os = "linux")]
    cx.bind_keys(mkit::menu_bar::default_key_bindings());
    cx.bind_keys(mkit::checkbox::default_key_bindings());
    cx.bind_keys(mkit::split_pane::default_key_bindings());
    cx.bind_keys(mkit::layer_panel::default_key_bindings());
    cx.bind_keys(mkit::toggle_button::default_key_bindings());
    cx.bind_keys(mkit::toggle_group::default_key_bindings());
    cx.bind_keys(mkit::virtual_list::default_key_bindings());
    cx.bind_keys(mkit::scrubbable_number_field::default_key_bindings());
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    cx.bind_keys(preferences::key_bindings());
    shortcuts::init(cx);
}

/// A text field's keys. In a browser the paste keys are left to the browser: a page may not
/// read the clipboard when it likes, it is handed what is pasted, and GPUI's web platform
/// passes that on to the field. A paste key the field took for itself would stop the browser
/// pasting, and find nothing on a clipboard it can't read.
fn typing_keys(bindings: impl IntoIterator<Item = gpui_pre::KeyBinding>) -> Vec<gpui_pre::KeyBinding> {
    bindings.into_iter().filter(|binding| !cfg!(target_family = "wasm") || !binding.action().name().ends_with("::Paste")).collect()
}

fn main() {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if let Some(status) = cli::entry(std::env::args_os().skip(1)) {
        if status != 0 {
            std::process::exit(status);
        }
        return;
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if std::env::args_os().nth(1).is_some_and(|flag| flag == "--make-performance-catalog") {
        let result = std::env::args_os().nth(2)
            .ok_or_else(|| "Usage: laika --make-performance-catalog NEW_DIRECTORY".to_string())
            .and_then(|directory| performance::make_catalog(std::path::Path::new(&directory)));
        match result {
            Ok(path) => println!("{}", path.display()),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return;
    }
    #[cfg(not(target_family = "wasm"))]
    if let Some(flag) = std::env::args_os().nth(1)
        && (flag == "--write-shortcuts" || flag == "--check-shortcuts")
    {
        if let Err(error) = shortcuts::update_shortcut_guide(
            std::path::Path::new("docs/user-guide.md"), flag == "--check-shortcuts",
        ) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if let Some(flag) = std::env::args_os().nth(1)
        && (flag == "--write-settings-guide" || flag == "--check-settings-guide")
    {
        if let Err(error) = settings_guide::update(
            std::path::Path::new("docs/help/settings.md"), flag == "--check-settings-guide",
        ) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    // Started in a page's worker, the app is there to read a Photos library and nothing
    // else: there is no window to open.
    #[cfg(target_family = "wasm")]
    if web_sys::window().is_none() {
        return photos_worker::serve();
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let safe = startup::safe_requested(std::env::args_os().skip(1)) || startup::shift_at_launch();
    // Desktop open requests can arrive before the window exists, so queue them here.
    let (opened_tx, opened_rx) = futures::channel::mpsc::unbounded::<Vec<std::path::PathBuf>>();
    #[cfg(target_os = "linux")]
    if !safe {
        let paths = linux_open::argument_paths();
        if linux_open::forward_or_listen(&paths, &opened_tx).unwrap_or(false) {
            return;
        }
        if !paths.is_empty() {
            let _ = opened_tx.unbounded_send(paths);
        }
    }
    #[cfg(not(target_family = "wasm"))]
    diagnostics::start(std::env::args_os().any(|arg| arg == "--verbose"));
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let (app, startup) = {
        let startup = startup::Startup::begin(safe);
        (startup::launch(|| { startup::check_desktop()?; Ok(platform()) }), startup)
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let app = platform();
    let app = app.with_assets(assets::Assets);
    app.on_open_urls(move |urls| {
        let paths: Vec<_> = urls.iter().filter_map(|url| file_url_path(url)).collect();
        if !paths.is_empty() {
            let _ = opened_tx.unbounded_send(paths);
        }
    });
    app.run(move |cx: &mut App| {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        startup::launch(|| {
            init(cx);
            #[cfg(target_os = "macos")]
            cx.set_menus(menus::native_menus(cx));
            startup.open(cx, opened_rx)
        });
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        init(cx);
        // A page first puts back what it kept on earlier visits, which the browser hands
        // over in its own time: the window, and the catalog in it, open after that.
        #[cfg(target_family = "wasm")]
        cx.spawn(async move |cx| {
            kept::restore().await;
            cx.update(|cx| open_window(cx, opened_rx, Vec::new(), false).expect("open the Laika window"));
        })
        .detach();
        #[cfg(all(not(target_family = "wasm"), not(any(target_os = "linux", target_os = "macos"))))]
        open_window(cx, opened_rx, Vec::new(), false).expect("open the Laika window");
    });
}

fn main_window_options(cx: &mut App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(1440.0), px(900.0)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(1100.0), px(700.0))),
        titlebar: Some(TitlebarOptions { title: Some("Laika".into()), ..Default::default() }),
        #[cfg(target_os = "linux")]
        app_id: Some("dev.laika.app".into()),
        ..Default::default()
    }
}

type StartupNotice = (String, Option<&'static settings::Definition>);

fn build_main_view(
    window: &mut gpui_pre::Window,
    notices: Vec<StartupNotice>,
    _safe: bool,
    cx: &mut gpui_pre::Context<app::Laika>,
) -> app::Laika {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if _safe {
        return app::Laika::new_safe(window, cx);
    }
    let mut app = app::Laika::new(window, cx);
    if !notices.is_empty() && !app.has_photos() {
        app.set_module(app::Module::Library, cx);
    }
    for (notice, _setting) in notices {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if let Some(setting) = _setting {
            app.show_settings_notice(notice, setting, cx);
            continue;
        }
        app.show_notice(notice, cx);
    }
    app
}

/// Open the main workspace and start taking what is opened with the app.
fn open_window(
    cx: &mut App,
    opened_rx: futures::channel::mpsc::UnboundedReceiver<Vec<std::path::PathBuf>>,
    notices: Vec<StartupNotice>,
    safe: bool,
) -> Result<gpui_pre::WindowHandle<app::Laika>, String> {
    let options = main_window_options(cx);
    let window = cx
        .open_window(options, |window, cx| cx.new(|cx| build_main_view(window, notices, safe, cx)))
        .map_err(|error| {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                log::error!("Creating the main window failed: {error:#}");
                "The desktop could not create the Laika window. See the log for details.".to_owned()
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            format!("{error:#}")
        })?;
    // The page keeps its own "starting" up until the app is on the canvas: a frame has been
    // drawn by the time the frame after it begins.
    #[cfg(target_family = "wasm")]
    let _ = window.update(cx, |_, window, _| window.on_next_frame(|window, _| window.on_next_frame(|_, _| page::ready())));
    attach_main_window(cx, window, opened_rx, safe);
    Ok(window)
}

fn attach_main_window(
    cx: &mut App,
    window: gpui_pre::WindowHandle<app::Laika>,
    mut opened_rx: futures::channel::mpsc::UnboundedReceiver<Vec<std::path::PathBuf>>,
    safe: bool,
) {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if !safe {
        let _ = window.update(cx, |_, main, _| {
            main.on_next_frame(move |_, cx| cx.defer(move |cx| {
                let _ = window.update(cx, |app, main, cx| app.open_second_at_launch(main, cx));
            }));
        });
    }
    if !safe {
        cx.spawn(async move |cx| {
            use futures::StreamExt;
            while let Some(paths) = opened_rx.next().await {
                let _ = window.update(cx, |view, _window, cx| {
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    _window.activate_window();
                    view.open_paths(paths, cx);
                });
            }
        })
        .detach();
    }
    // The Settings window belongs to the main workspace.
    let main_window = window.window_id();
    cx.on_window_closed(move |cx, closed| {
        if closed == main_window {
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
