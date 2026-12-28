use std::{
    collections::VecDeque,
    sync::{Arc, atomic::Ordering::Relaxed},
};

use gpui_pre::{Context, Entity, Subscription, Window};
use mkit::dialog::Dialog;

use crate::{
    activity::{Failure, Meter},
    app::Laika,
    catalog::{PhotoId, Source},
    export::{self, Progress},
    settings::{ACTION_HOOKS, ACTIONS},
};

use super::{Inputs, Plan, Trigger, Workflow, editor, engine::Delivered};

#[derive(Default)]
pub(crate) struct Workspace {
    pub editor: Option<(Entity<Dialog>, Subscription)>,
    pub running: bool,
    queue: VecDeque<Request>,
}

struct Request {
    action: Workflow,
    generation: u64,
    ids: Vec<PhotoId>,
    source: Source,
}

impl Laika {
    pub(crate) fn action_available(&self, cx: &Context<Self>) -> bool {
        !self.actions.running
            && self.has_photos()
            && self.context_menu.is_none()
            && self
                .enabled_commands(cx)
                .contains(&crate::shortcuts::Command::ManageActions)
            && !self.selected_photos().is_empty()
    }

    pub(crate) fn open_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .enabled_commands(cx)
            .contains(&crate::shortcuts::Command::ManageActions)
        {
            return;
        }
        self.actions.editor = Some(editor::open(self, window, cx));
        cx.notify();
    }

    pub(crate) fn run_selection_action(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.action_available(cx) {
            return;
        }
        if let Some(action) = self.prefs.get(&ACTIONS).get(id).cloned() {
            self.queue_action(action, self.selected_photos(), self.source.clone(), cx);
        }
    }

    pub(crate) fn trigger_action(
        &mut self,
        event: Trigger,
        ids: Vec<PhotoId>,
        source: Source,
        cx: &mut Context<Self>,
    ) {
        if self.safe_mode || ids.is_empty() {
            return;
        }
        let hooks = self.prefs.get(&ACTION_HOOKS);
        if let Some(action) = hooks
            .get(event)
            .and_then(|id| self.prefs.get(&ACTIONS).get(id))
            .cloned()
        {
            self.queue_action(action, ids, source, cx);
        }
    }

    fn queue_action(
        &mut self,
        action: Workflow,
        ids: Vec<PhotoId>,
        source: Source,
        cx: &mut Context<Self>,
    ) {
        self.actions.queue.push_back(Request {
            action,
            generation: self.generation,
            ids,
            source,
        });
        self.next_action(cx);
    }

    fn next_action(&mut self, cx: &mut Context<Self>) {
        if self.actions.running {
            return;
        }
        while let Some(request) = self.actions.queue.pop_front() {
            if request.generation != self.generation {
                continue;
            }
            self.run_auto_sync(cx);
            let title = format!("Action: {}", request.action.name);
            let progress = Arc::new(Progress::default());
            let activity = self.start_activity(&title, Meter::Files(progress.clone()), cx);
            let presets = export::Presets::load(&export::presets_path());
            let plan = Plan::prepare(
                &request.action,
                Inputs {
                    catalog: &self.catalog,
                    source: &request.source,
                    ids: &request.ids,
                    prefs: &self.prefs,
                    develop: &self.presets,
                    export: &presets,
                    output: None,
                },
            );
            let plan = match plan {
                Ok(plan) => plan,
                Err(error) => {
                    self.finish_activity(
                        activity,
                        &error,
                        vec![Failure::new(None, title, &error)],
                        None,
                        cx,
                    );
                    self.show_notice(error, cx);
                    continue;
                }
            };
            self.actions.running = true;
            let proxies = crate::smart_preview::Proxies::at(self.smart_preview_folder());
            let store = self.db.clone();
            let worker_progress = progress.clone();
            let job = cx.background_executor().spawn(async move {
                let _catalog_lock = store;
                let delivered = plan.deliver(Some(&proxies), &worker_progress);
                (plan, delivered)
            });
            cx.spawn(async move |this, cx| {
                let (plan, delivered) = job.await;
                let _ = this.update(cx, |app, cx| {
                    app.actions.running = false;
                    app.complete_action(
                        plan,
                        delivered,
                        progress.cancelled(),
                        request.generation,
                        activity,
                        &title,
                        cx,
                    );
                    progress.done.store(progress.total.load(Relaxed), Relaxed);
                    app.next_action(cx);
                });
            })
            .detach();
            return;
        }
    }

    fn complete_action(
        &mut self,
        plan: Plan,
        mut delivery: Delivered,
        cancelled: bool,
        generation: u64,
        activity: Option<crate::activity::Id>,
        title: &str,
        cx: &mut Context<Self>,
    ) {
        let count = plan.count();
        let files = delivery.written.len();
        let summary = if cancelled || delivery.cancelled || generation != self.generation {
            format!("{title} cancelled · {files} files written.")
        } else if !delivery.failures.is_empty() {
            format!("{title} stopped during export · {files} files written.")
        } else {
            let before = self.catalog_before();
            let photos = self.capture_photos(&plan.photo_ids(), true);
            match plan.apply(&mut self.catalog) {
                Ok(applied) => {
                    self.record_catalog_and_photos(before, "run action", photos, None);
                    self.catalog_dirty |= applied.collections;
                    self.dirty.extend(applied.photos);
                    self.refresh_after_undo(true, cx);
                    self.refresh_keyword_suggestions(cx);
                    format!("{title} completed on {count} photos · {files} files written.")
                }
                Err(error) => {
                    delivery.failures.push(Failure::new(None, title, error));
                    format!("{title} stopped · {files} files written.")
                }
            }
        };
        let folder = delivery
            .written
            .first()
            .and_then(|path| path.parent())
            .map(|path| path.to_owned());
        self.activity_notes(activity, delivery.warnings.into_iter().map(|warning| crate::activity::Note {
            subject: warning.subject, detail: warning.reason,
        }).collect());
        self.finish_activity(activity, &summary, delivery.failures, folder, cx);
        self.show_notice(summary, cx);
    }
}
