//! Desktop checks and a last-resort dialog that does not depend on GPUI's renderer.

use std::{
    cell::{Cell, RefCell},
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use crate::imaging::gpu;
use gpui_pre::{
    App, AppContext, Context, FontWeight, IntoElement, Render, Window, WindowHandle, div,
    prelude::*, px,
};
use mkit::button::{Button, Variant};

pub(crate) fn check_desktop() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if gpui_pre::guess_compositor() == "Headless" {
        return Err("No graphical desktop session is available to open the Laika window.".into());
    }
    Ok(())
}

fn preflight(safe: bool) -> Vec<crate::StartupNotice> {
    let mut notices = Vec::new();
    let data_dir = match if safe {
        None
    } else {
        crate::app_paths::catalog_override()
    } {
        Some(path) => path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf(),
        None => crate::app_paths::data_dir(),
    };
    let data_dir = std::path::absolute(&data_dir).unwrap_or(data_dir);
    if let Err(error) = check_writable(&data_dir) {
        log::warn!("Laika cannot write to {}: {error}", data_dir.display());
        notices.push((format!(
            "Laika cannot write to {}. Check the folder's permissions.",
            data_dir.display()
        ), None));
    }

    let prefs = if safe || crate::app_paths::catalog_override().is_some() {
        crate::settings::Prefs::default()
    } else {
        crate::settings::Prefs::load(&crate::prefs::default_path())
    };
    crate::imaging::lens::configure_folder(prefs.get(&crate::settings::LENSFUN_FOLDER).clone());
    if safe {
        gpu::set_enabled(false);
    } else if crate::app_paths::catalog_override().is_none() {
        gpu::set_enabled(prefs.value(&crate::settings::GPU));
        gpu::set_preferred_adapter(prefs.get(&crate::settings::GPU_ADAPTER).clone());
    }
    match gpu::adapter_name() {
        Some(name) => log::info!("Develop adapter: {name}"),
        None => {
            log::info!("Develop adapter: CPU");
            let reason = if gpu::disabled() {
                "GPU acceleration is disabled."
            } else {
                "No usable GPU was found for Develop."
            };
            if !safe {
                notices.push((format!(
                    "{reason} Laika is using the CPU to develop photos."
                ), Some(crate::settings::GPU.definition)));
            }
        }
    }

    if let Err(error) = crate::imaging::lens::database_result() {
        log::warn!("Lens profiles unavailable: {error}");
        notices.push((crate::imaging::lens::PROFILES_UNAVAILABLE.into(), Some(crate::settings::LENSFUN_FOLDER.definition)));
    }
    notices
}

const RECOVERY_THRESHOLD: u64 = 3;

type OpenRequests = futures::channel::mpsc::UnboundedReceiver<Vec<PathBuf>>;

/// A marker survives a crash, including an abort before the main window opens.
struct Attempt {
    path: PathBuf,
    _lock: fs::File,
    previous: u64,
}

impl Attempt {
    fn begin(path: PathBuf) -> std::io::Result<Self> {
        let dir = path.parent().expect("startup state directory");
        fs::create_dir_all(dir)?;
        let lock = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        lock.try_lock().map_err(std::io::Error::from)?;
        let previous = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<u64>(&bytes).ok())
            .unwrap_or(0);
        crate::prefs::write_json(&path, &serde_json::json!(previous.saturating_add(1)))?;
        Ok(Self {
            path,
            _lock: lock,
            previous,
        })
    }

    fn finish(self, healthy: bool) {
        let remaining = if healthy { 0 } else { self.previous };
        if let Err(error) = crate::prefs::write_json(&self.path, &serde_json::json!(remaining)) {
            log::warn!("Couldn’t record startup status: {error}");
        }
    }
}

pub(crate) struct Startup {
    attempt: Rc<RefCell<Option<Attempt>>>,
    safe: bool,
    offer: bool,
    await_keyboard: bool,
    started: Rc<Cell<bool>>,
}

impl Startup {
    pub(crate) fn begin(safe: bool) -> Self {
        let path = crate::prefs::default_path().with_file_name("launch-status.json");
        let attempt = Attempt::begin(path)
            .inspect_err(|error| {
                log::warn!("Couldn’t track this launch: {error}");
            })
            .ok();
        let offer = !safe
            && attempt
                .as_ref()
                .is_some_and(|attempt| attempt.previous >= RECOVERY_THRESHOLD);
        #[cfg(target_os = "linux")]
        let await_keyboard = !safe && gpui_pre::guess_compositor() == "Wayland";
        #[cfg(target_os = "macos")]
        let await_keyboard = false;
        Self {
            attempt: Rc::new(RefCell::new(attempt)),
            safe,
            offer,
            await_keyboard,
            started: Rc::new(Cell::new(false)),
        }
    }

    pub(crate) fn open(self, cx: &mut App, opened: OpenRequests) -> Result<(), String> {
        if !self.offer && !self.await_keyboard {
            let notices = preflight(self.safe);
            let window = crate::open_window(cx, opened, notices, self.safe)?;
            self.started.set(true);
            self.observe_close(window.window_id(), cx);
            self.observe_main(window, cx);
            return Ok(());
        }
        let options = crate::main_window_options(cx);
        let window = cx
            .open_window(options, |window, cx| {
                cx.new(|cx| {
                    let gate = Gate {
                        startup: Some(self),
                        opened: Some(opened),
                        focus: cx.focus_handle(),
                    };
                    window.focus(&gate.focus, cx);
                    gate
                })
            })
            .map_err(|error| format!("The desktop could not open the startup window. {error}"))?;
        window
            .update(cx, |gate, window, cx| {
                window.activate_window();
                gate.watch_keyboard(window, cx);
                gate.startup
                    .as_ref()
                    .expect("waiting to start")
                    .observe_close(window.window_handle().window_id(), cx);
            })
            .map_err(|error| error.to_string())?;
        cx.activate(true);
        Ok(())
    }

    fn observe_close(&self, id: gpui_pre::WindowId, cx: &mut App) {
        let attempt = self.attempt.clone();
        let started = self.started.clone();
        cx.on_window_closed(move |cx, closed| {
            if closed == id {
                if let Some(attempt) = attempt.borrow_mut().take() {
                    attempt.finish(started.get());
                }
                if !started.get() {
                    cx.quit();
                }
            }
        })
        .detach();
        let attempt = self.attempt.clone();
        let started = self.started.clone();
        cx.on_app_quit(move |_| {
            if let Some(attempt) = attempt.borrow_mut().take() {
                attempt.finish(started.get());
            }
            async {}
        })
        .detach();
    }

    fn observe_main(self, window: WindowHandle<crate::app::Laika>, cx: &mut App) {
        // Keep the marker through the first frame and the initial display/preview work.
        let healthy = self.attempt.clone();
        window
            .update(cx, |_, window, _| {
                window.on_next_frame(move |_, cx| {
                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(Duration::from_secs(5)).await;
                        if let Some(attempt) = healthy.borrow_mut().take() {
                            attempt.finish(true);
                        }
                    })
                    .detach();
                });
            })
            .ok();
    }
}

struct Gate {
    startup: Option<Startup>,
    opened: Option<OpenRequests>,
    focus: gpui_pre::FocusHandle,
}

impl Gate {
    fn watch_keyboard(&self, window: &Window, cx: &mut Context<Self>) {
        if !self
            .startup
            .as_ref()
            .is_some_and(|startup| startup.await_keyboard)
        {
            return;
        }
        // Wayland sends the seat's modifiers only once this surface has keyboard focus.
        cx.spawn_in(window, async move |gate, cx| {
            let timer = cx.background_executor().clone();
            for _ in 0..10 {
                timer.timer(Duration::from_millis(50)).await;
                match gate.update_in(cx, |gate, window, cx| {
                    if window.modifiers().shift {
                        gate.start(true, window, cx);
                        false
                    } else {
                        window.is_window_active()
                    }
                }) {
                    Ok(false) => continue,
                    _ => break,
                }
            }
            gate.update_in(cx, |gate, window, cx| {
                if gate.startup.as_ref().is_some_and(|startup| !startup.offer) {
                    gate.start(window.modifiers().shift, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn start(&mut self, safe: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(startup) = self.startup.take() else {
            return;
        };
        let opened = self.opened.take().expect("queued startup requests");
        startup.started.set(true);
        let id = window.window_handle().window_id();
        launch(|| {
            let notices = preflight(safe);
            window.replace_root(cx, |window, cx| {
                crate::build_main_view(window, notices, safe, cx)
            });
            Ok(())
        });
        cx.defer(move |cx| {
            let window = WindowHandle::new(id);
            crate::attach_main_window(cx, window, opened, safe);
            startup.observe_main(window, cx);
        });
    }
}

impl Render for Gate {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let offer = self.startup.as_ref().is_some_and(|startup| startup.offer);
        let p = crate::ui::palette(cx);
        div()
            .size_full()
            .track_focus(&self.focus)
            .bg(p.background)
            .text_color(p.text)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(16.0))
            .on_modifiers_changed(cx.listener(
                |gate, event: &gpui_pre::ModifiersChangedEvent, window, cx| {
                    if event.modifiers.shift {
                        gate.start(true, window, cx);
                    }
                },
            ))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(20.0))
                    .child(if offer {
                        "Laika could not start three times"
                    } else {
                        "Opening Laika…"
                    }),
            )
            .when(offer, |view| {
                view.child("Safe Mode uses CPU rendering, sRGB and a temporary set of preferences.")
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(
                                Button::new("Start in Safe Mode")
                                    .id(crate::ui::id("startup-safe"))
                                    .variant(Variant::Default)
                                    .on_click(cx.listener(|gate, _, window, cx| {
                                        gate.start(true, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("Start Normally")
                                    .id(crate::ui::id("startup-normal"))
                                    .on_click(cx.listener(|gate, _, window, cx| {
                                        gate.start(false, window, cx)
                                    })),
                            ),
                    )
            })
    }
}

pub(crate) fn safe_requested(args: impl IntoIterator<Item = std::ffi::OsString>) -> bool {
    args.into_iter()
        .take_while(|arg| arg != "--")
        .any(|arg| arg == "--safe-mode")
}

#[cfg(target_os = "macos")]
pub(crate) fn shift_at_launch() -> bool {
    use objc2::{class, msg_send};
    // NSEvent's class method reports the current keyboard flags, before a window exists.
    let flags: usize = unsafe { msg_send![class!(NSEvent), modifierFlags] };
    flags & (1 << 17) != 0 // NSEventModifierFlagShift
}

#[cfg(target_os = "linux")]
pub(crate) fn shift_at_launch() -> bool {
    use x11rb::protocol::xproto::{ConnectionExt, KeyButMask};
    if gpui_pre::guess_compositor() != "X11" {
        return false;
    }
    let Ok((connection, screen)) = x11rb::connect(None) else {
        return false;
    };
    use x11rb::connection::Connection;
    connection
        .query_pointer(connection.setup().roots[screen].root)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .is_some_and(|pointer| pointer.mask.contains(KeyButMask::SHIFT))
}

fn check_writable(dir: &Path) -> std::io::Result<()> {
    use std::io::Write as _;

    std::fs::create_dir_all(dir)?;
    let mut probe = tempfile::Builder::new()
        .prefix(".laika-write-")
        .tempfile_in(dir)?;
    probe.write_all(b"Laika")?;
    probe.close()
}

/// Catch initialization panics before they can unwind through a native event callback.
pub(crate) fn launch<T>(start: impl FnOnce() -> Result<T, String>) -> T {
    let error = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(start)) {
        Ok(Ok(result)) => return result,
        Ok(Err(error)) => error,
        Err(panic) => panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("An unexpected error occurred during startup.")
            .to_owned(),
    };
    log::error!("Laika could not open: {error}");
    log::logger().flush();
    let log_path = crate::diagnostics::startup_log_location();
    let message = format!("{error}\n\n{log_path}");
    eprintln!("Laika could not open\n\n{message}");
    show_error(&message);
    std::process::exit(1);
}

#[cfg(target_os = "macos")]
fn show_error(message: &str) {
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
    use objc2_foundation::NSString;

    let title = NSString::from_str("Laika could not open");
    let message = NSString::from_str(message);
    // Called on the main thread, including when GPUI failed to initialize AppKit.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, activateIgnoringOtherApps: true];
        let alert: Retained<AnyObject> = msg_send![class!(NSAlert), new];
        let _: () = msg_send![&*alert, setMessageText: &*title];
        let _: () = msg_send![&*alert, setInformativeText: &*message];
        let _: () = msg_send![&*alert, setAlertStyle: 2isize];
        let _: isize = msg_send![&*alert, runModal];
    }
}

#[cfg(target_os = "linux")]
fn show_error(message: &str) {
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return;
    }
    use std::process::{Command, Stdio};

    let title = "Laika could not open";
    let zenity_text = format!("--text={message}");
    let escaped = message
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    for (program, args) in [
        (
            "zenity",
            vec!["--error", "--no-markup", "--title", title, &zenity_text],
        ),
        ("kdialog", vec!["--title", title, "--error", &escaped]),
        (
            "xmessage",
            vec!["-center", "-title", title, "-buttons", "OK:0", message],
        ),
    ] {
        if let Ok(output) = Command::new(program)
            .args(args)
            // GTK's dialog must also work without Vulkan or OpenGL.
            .env("GSK_RENDERER", "cairo")
            .stdin(Stdio::null())
            .output()
            && (output.status.success()
                || (output.status.code() == Some(1) && output.stderr.is_empty()))
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_mode_is_offered_after_three_incomplete_starts() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("launch-status.json");
        for count in 0..RECOVERY_THRESHOLD {
            let attempt = Attempt::begin(path.clone()).unwrap();
            assert_eq!(attempt.previous, count);
            assert!(
                Attempt::begin(path.clone()).is_err(),
                "parallel launches leave the counter alone"
            );
            // Dropping the attempt without finishing models a process that did not reach startup.
        }
        let offered = Attempt::begin(path.clone()).unwrap();
        assert!(offered.previous >= RECOVERY_THRESHOLD);
        offered.finish(false);
        let resumed = Attempt::begin(path.clone()).unwrap();
        assert_eq!(
            resumed.previous, RECOVERY_THRESHOLD,
            "dismissing the offer counts neither way"
        );
        resumed.finish(true);
        assert_eq!(Attempt::begin(path).unwrap().previous, 0);
    }

    #[test]
    fn safe_mode_switch_precedes_positional_paths() {
        let args = |args: &[&str]| {
            args.iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
        assert!(safe_requested(args(&[
            "--verbose",
            "--safe-mode",
            "--",
            "/photos"
        ])));
        assert!(!safe_requested(args(&["--", "--safe-mode"])));
        assert!(!safe_requested(args(&["--verbose"])));
    }

    #[test]
    fn write_probe_cleans_up_and_rejects_a_file_as_a_directory() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("data");
        check_writable(&directory).unwrap();
        assert!(std::fs::read_dir(&directory).unwrap().next().is_none());

        let file = root.path().join("file");
        std::fs::write(&file, b"existing data").unwrap();
        assert!(check_writable(&file).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"existing data");
    }
}

/// Apply app launch choices to the saved workspace without changing how catalog switches restore.
pub(crate) fn workspace_at_launch(
    prefs: &crate::settings::Prefs,
    saved: Option<serde_json::Value>,
) -> Option<serde_json::Value> {
    use crate::settings::{LAUNCH_GRID, REOPEN_DEVELOP};

    if prefs.value(&LAUNCH_GRID) {
        let mut ui = saved.filter(serde_json::Value::is_object).unwrap_or_else(|| serde_json::json!({}));
        ui["module"] = "library".into();
        ui["view"] = "grid".into();
        return Some(ui);
    }
    saved.map(|mut ui| {
        if !prefs.value(&REOPEN_DEVELOP)
            && ui["module"].as_str().is_none_or(|module| module == "develop")
            && let Some(state) = ui.as_object_mut()
        {
            state.remove("selected");
        }
        ui
    })
}

#[cfg(test)]
mod workspace_tests {
    use super::workspace_at_launch;
    use crate::settings::{LAUNCH_GRID, Prefs, REOPEN_DEVELOP};
    use serde_json::json;

    #[test]
    fn general_startup_honours_the_view_and_develop_photo_preferences() {
        let mut prefs = Prefs::default();
        let saved = json!({"module": "develop", "view": "timeline", "selected": 8, "source": {"kind":"all"}});
        assert_eq!(workspace_at_launch(&prefs, Some(saved.clone())), Some(saved.clone()));
        prefs.set(&REOPEN_DEVELOP, false);
        let result = workspace_at_launch(&prefs, Some(saved.clone())).unwrap();
        assert_eq!(result["module"], "develop");
        assert!(result.get("selected").is_none());

        prefs.set(&LAUNCH_GRID, true);
        let grid = workspace_at_launch(&prefs, Some(saved.clone())).unwrap();
        assert_eq!(grid["module"], "library");
        assert_eq!(grid["view"], "grid");
        assert_eq!(grid["selected"], 8);
        assert_eq!(grid["source"], saved["source"]);
        assert_eq!(workspace_at_launch(&prefs, None).unwrap()["view"], "grid");
    }
}
