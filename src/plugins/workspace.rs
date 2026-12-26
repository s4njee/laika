use std::sync::{Arc, atomic::Ordering::Relaxed};

use gpui_pre::Context;

use crate::{
    activity::{Failure, Meter},
    app::Laika,
    export::Progress,
    settings::{PLUGINS, Prefs},
    smart_preview::Proxies,
};

use super::Job;

impl Laika {
    pub(crate) fn run_selection_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.safe_mode {
            self.show_notice("Plug-ins are paused in Safe Mode.", cx);
            return;
        }
        let path = self
            .network
            .preferences_path()
            .unwrap_or_else(crate::prefs::default_path);
        let Some(grant) = self.prefs.get(&PLUGINS).get(id).cloned() else {
            return;
        };
        let title = format!("Plug-in: {}", grant.manifest.name);
        let job = match Job::prepare(grant, &self.catalog, &self.selected_photos(), &self.prefs) {
            Ok(job) => job,
            Err(error) => {
                self.show_notice(error, cx);
                return;
            }
        };
        let progress = Arc::new(Progress::default());
        let activity = self.start_activity(&title, Meter::Files(progress.clone()), cx);
        let generation = self.generation;
        let proxies = Proxies::at(self.smart_preview_folder());
        let network = self.network.clone();
        let store = self.db.clone();
        let worker_progress = progress.clone();
        let worker = cx.background_executor().spawn(async move {
            let _catalog_lock = store;
            let run = job.run(&path, &network, &proxies, &worker_progress);
            (job, run, path)
        });
        cx.spawn(async move |this, cx| {
            let (job, run, path) = worker.await;
            let count = job.len();
            let uploaded = run.uploaded;
            let _ = this.update(cx, |app, cx| {
                let result = if progress.cancelled() || app.generation != generation {
                    Err("The plug-in run was cancelled.".into())
                } else if !job.approved(&app.prefs)
                    || app.network.preferences_path().is_some()
                        && !job.approved(&Prefs::load(&path))
                {
                    Err("The plug-in’s approval changed while it was running.".into())
                } else {
                    let before = app.capture_photos(&job.ids(), false);
                    job.apply(run, &mut app.catalog).map(|ids| {
                        if !ids.is_empty() {
                            app.record_catalog_and_photos(None, "run plug-in", before, None);
                            app.dirty.extend(ids);
                            app.refresh_after_undo(true, cx);
                            app.refresh_keyword_suggestions(cx);
                        }
                    })
                };
                let (summary, failures) = match result {
                    Ok(()) => (
                        format!("{title} completed on {count} photos · {uploaded} uploads."),
                        Vec::new(),
                    ),
                    Err(error) => (
                        format!("{title} stopped · {uploaded} uploads completed. {error}"),
                        vec![Failure::new(None, &title, error)],
                    ),
                };
                progress.done.store(progress.total.load(Relaxed), Relaxed);
                app.finish_activity(activity, &summary, failures, None, cx);
                app.show_notice(summary, cx);
            });
        })
        .detach();
    }
}
