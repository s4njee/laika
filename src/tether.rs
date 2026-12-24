//! A tether session consumes stills delivered by the camera utility.

mod loupe;
mod setup;

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use gpui_pre::{AppContext, Context, Entity, Subscription, Window, WindowHandle};
use mkit::dialog::Dialog;
use serde::{Deserialize, Serialize};

use crate::{
    app::Laika,
    catalog::PhotoId,
    display::photo_window::{self, PhotoWindow},
    export::Item,
    ingest::{Known, Mode, Naming, Plan},
    settings::TETHER_SESSION,
};

pub(crate) use loupe::Loupe;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Options {
    #[serde(flatten)]
    pub capture: Capture,
    pub follow: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Capture {
    pub folder: PathBuf,
    pub prefix: Option<String>,
    pub develop: Option<String>,
}

impl Capture {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if !self.folder.is_absolute() {
            return Err("Choose a session folder.".into());
        }
        if let Some(prefix) = &self.prefix
            && (prefix.trim() != prefix
                || prefix.is_empty()
                || prefix.len() > 80
                || prefix.starts_with('.')
                || prefix.contains(['/', ':', '\\'])
                || prefix.chars().any(char::is_control))
        {
            return Err(
                "Choose a filename prefix of up to 80 bytes without path separators.".into(),
            );
        }
        Ok(())
    }

    pub(crate) fn accepts(&self, path: &Path) -> bool {
        path.parent() == Some(self.folder.as_path()) && !crate::video::is_clip(path)
    }

    fn copy_folder(&self) -> Result<PathBuf, String> {
        let output = self.folder.join("Captures");
        if self.folder.canonicalize().ok().as_ref() != Some(&self.folder) {
            return Err("Reconnect the session folder before copying captures.".into());
        }
        match fs::create_dir(&output) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("Couldn’t create the Captures folder. {e}")),
        }
        if !fs::symlink_metadata(&output).is_ok_and(|data| data.is_dir()) {
            return Err("An item named Captures is blocking the copy folder.".into());
        }
        Ok(output)
    }

    pub(crate) fn import_plan(&self, known: &Known) -> Result<(Plan, usize), String> {
        let Some(prefix) = &self.prefix else {
            return Ok((Plan::default(), 1));
        };
        let output = self.copy_folder()?;
        let entries =
            fs::read_dir(&output).map_err(|e| format!("Couldn’t read the Captures folder. {e}"))?;
        let matches_prefix = format!("{prefix}-").to_lowercase();
        let sequence_of = |path: &Path| {
            let stem = path.file_stem()?.to_str()?.to_lowercase();
            // Also recognize an existing collision suffix added by the importer.
            let number = stem.strip_prefix(&matches_prefix)?.split('-').next()?;
            number.parse::<usize>().ok()
        };
        let mut last = 0;
        for entry in entries {
            let entry = entry.map_err(|e| format!("Couldn’t read the Captures folder. {e}"))?;
            last = last.max(sequence_of(&entry.path()).unwrap_or(0));
        }
        for path in known
            .paths
            .iter()
            .filter(|path| path.parent() == Some(&output))
        {
            last = last.max(sequence_of(path).unwrap_or(0));
        }
        let sequence = last
            .checked_add(1)
            .ok_or("The session has run out of capture numbers.")?;
        Ok((
            Plan {
                mode: Mode::Copy,
                destination: Some(output),
                naming: Naming::Custom(prefix.clone()),
                ..Plan::default()
            },
            sequence,
        ))
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) setup: Option<(Entity<Dialog>, Subscription)>,
    session: Option<Session>,
}

struct Session {
    options: Options,
    window: WindowHandle<Loupe>,
    _closed: Subscription,
}

impl Laika {
    pub(crate) fn can_tether(&self) -> bool {
        self.db.is_some() && self.sample_session.is_none()
    }

    pub(crate) fn tether_capture(&self) -> Option<&Capture> {
        self.tether
            .session
            .as_ref()
            .map(|session| &session.options.capture)
    }

    pub(crate) fn tether_window(&self) -> Option<WindowHandle<Loupe>> {
        self.tether.session.as_ref().map(|session| session.window)
    }

    pub(crate) fn start_tether(
        &mut self,
        options: Options,
        parent: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_pre::Result<()> {
        let capture = &options.capture;
        let label = capture
            .folder
            .file_name()
            .unwrap_or(capture.folder.as_os_str())
            .to_string_lossy()
            .into_owned();
        let app = cx.weak_entity();
        let handle = photo_window::open(PhotoWindow::Tether, parent, cx, |window, cx, edge| {
            cx.new(|cx| Loupe::new(app.clone(), label.clone(), options.follow, edge, window, cx))
        })?;
        let window_id = handle.window_id();
        let closed = cx.on_window_closed(move |cx, id| {
            if id == window_id {
                let _ = app.update(cx, |app, cx| {
                    if app.tether_window() == Some(handle) {
                        app.tether.session = None;
                        app.refresh_folder_watches(cx);
                        cx.notify();
                    }
                });
            }
        });
        self.tether.setup = None;
        parent.focus(&self.focus, cx);
        self.tether.session = Some(Session {
            options: options.clone(),
            window: handle,
            _closed: closed,
        });
        self.change_catalog_preferences(cx, |prefs| prefs.set(&TETHER_SESSION, Some(options)));
        // A reopened session may have settings identical to the saved defaults.
        self.refresh_folder_watches(cx);
        self.tether_availability(cx);
        cx.notify();
        Ok(())
    }

    pub(crate) fn close_tether(&mut self, cx: &mut Context<Self>) {
        self.tether.setup = None;
        if let Some(session) = self.tether.session.take() {
            let _ = session
                .window
                .update(cx, |_, window, _| window.remove_window());
        }
        // Catalog replacement stops and restarts the watcher separately.
    }

    pub(crate) fn tether_received(
        &mut self,
        folder: &Path,
        id: PhotoId,
        count: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &self.tether.session else {
            return;
        };
        if session.options.capture.folder != folder {
            return;
        }
        let frame = Item::of(self.catalog.photo(id));
        let _ = session
            .window
            .update(cx, |loupe, _, cx| loupe.receive(frame, count, cx));
    }

    pub(crate) fn tether_availability(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = &self.tether.session {
            let offline = self.watch_folder_offline(&session.options.capture.folder);
            let _ = session
                .window
                .update(cx, |loupe, _, cx| loupe.set_offline(offline, cx));
        }
    }

    fn tether_follow(&mut self, window: gpui_pre::WindowId, follow: bool, cx: &mut Context<Self>) {
        let Some(session) = &mut self.tether.session else {
            return;
        };
        if session.window.window_id() != window {
            return;
        }
        session.options.follow = follow;
        let options = session.options.clone();
        self.change_catalog_preferences(cx, |prefs| prefs.set(&TETHER_SESSION, Some(options)));
    }
}
