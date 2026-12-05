//! What a browser page keeps between visits (webasm/plan.md): the catalog, as the document
//! [`crate::db`]'s in-memory store makes of itself, and everything on [`crate::shelf`], the
//! smart previews and the masks' maps. It all goes in the browser's storage for this page
//! ([`crate::page`]), which is read once, before the window opens, and written whenever
//! something has changed: there is no moment of quitting to save at.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_pre::Context;

use crate::app::Laika;

/// The catalog's name in the page's storage. Every other name is a shelved file's path
/// after [`FILE`].
const CATALOG: &str = "catalog";
const FILE: &str = "file:";

/// How often what has changed is looked for and kept.
const EVERY: Duration = Duration::from_secs(1);

/// Put back what the page kept on earlier visits, ahead of the catalog opening. A page that
/// kept nothing, or may keep nothing, starts as new.
pub async fn restore() {
    match crate::page::hold_storage().await {
        Some((true, room, used)) => log::info!("the browser will hold on to what is kept here ({used:.0} MB of {room:.0} MB)"),
        Some((false, room, used)) => log::warn!("the browser may clear what is kept here if the disk runs short ({used:.0} MB of {room:.0} MB)"),
        None => {}
    }
    let kept = match crate::page::kept().await {
        Ok(kept) => kept,
        Err(error) => return log::warn!("nothing kept from earlier visits could be read: {error}"),
    };
    let mut files = Vec::new();
    for (name, bytes) in kept {
        match name.strip_prefix(FILE) {
            Some(path) => files.push((PathBuf::from(path), bytes)),
            None if name == CATALOG => crate::db::remember(&crate::db::default_path(), bytes),
            None => {}
        }
    }
    log::info!("{} shelved files put back from earlier visits", files.len());
    crate::shelf::restore(files);
}

impl Laika {
    /// Keep the catalog and the shelf in the page's storage as they change, for as long as
    /// the app runs. If the browser refuses, that is said once and nothing more is tried.
    pub fn keep_between_visits(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.db.clone() else { return };
        let pause = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let mut wait = EVERY;
            loop {
                pause.timer(wait).await;
                if this.upgrade().is_none() {
                    return;
                }
                // The catalog first: taking it shelves the maps this run has made.
                let mut changes: Vec<(String, Option<Arc<Vec<u8>>>)> = Vec::new();
                let started = web_time::Instant::now();
                wait = EVERY;
                if let Some(catalog) = crate::save::lock(&store).take_snapshot() {
                    // The whole catalog is one document, written whole, on the thread the
                    // app draws on. With a library's worth of photos in it that takes long
                    // enough to feel, so it is done less often: at most a fifteenth of the
                    // time goes on it.
                    let took = started.elapsed();
                    if took > std::time::Duration::from_millis(30) {
                        log::info!("the catalog, {:.1} MB, took {took:?} to write out", catalog.len() as f64 / 1e6);
                    }
                    wait = EVERY.max(took * 15);
                    changes.push((CATALOG.into(), Some(Arc::new(catalog))));
                }
                changes.extend(crate::shelf::take_changes().into_iter().map(|(path, bytes)| (format!("{FILE}{}", path.to_string_lossy()), bytes)));
                if changes.is_empty() {
                    continue;
                }
                if let Err(error) = crate::page::keep(&changes).await {
                    log::warn!("the page's storage refused {} changes: {error}", changes.len());
                    let _ = this.update(cx, |this, cx| this.show_notice(format!("Your work can't be kept for your next visit: {error}"), cx));
                    return;
                }
            }
        })
        .detach();
    }
}
