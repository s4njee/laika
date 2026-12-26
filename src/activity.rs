//! The desktop activity list. Workers publish progress and keep their own cancellation boundaries.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_pre::{
    AnyElement, AppContext, Context, Entity, IntoElement, Render, Subscription, Task, WeakEntity,
    Window, div, prelude::*, px,
};
use mkit::button::{Button, Size, Variant};
use mkit::dialog::{Dialog, OpenChanged};
use mkit::progress::Progress as ProgressBar;
use serde_json::{Value, json};

use crate::app::{Laika, LibraryView};
use crate::catalog::{PhotoId, Source};
use crate::export::Progress;
use crate::ingest::{self, Phase};
use crate::ui::{self, palette, theme};

pub(crate) const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));
const RECENT: usize = 16;
pub(crate) type Id = u64;

pub(crate) fn file_size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.2} GB", bytes as f64 / 1e9)
    } else if bytes >= 1_000_000 {
        format!("{:.2} MB", bytes as f64 / 1e6)
    } else {
        format!("{:.1} KB", bytes as f64 / 1e3)
    }
}

pub(crate) enum Meter {
    Files(Arc<Progress>),
    Import(Arc<Mutex<ingest::Progress>>, Arc<AtomicBool>),
    Unknown(Arc<AtomicBool>),
    ReadOnly,
}

impl Meter {
    fn snapshot(&self) -> (String, Option<f32>) {
        let (phase, done, total) = match self {
            Self::Files(progress) => (
                "",
                progress.done.load(Relaxed),
                progress.total.load(Relaxed),
            ),
            Self::Import(progress, _) => {
                let progress = *progress.lock().unwrap_or_else(|e| e.into_inner());
                let phase = match progress.phase {
                    Phase::Scanning => "Scanning",
                    Phase::Transferring => "Reading the device",
                    Phase::Importing => "Importing",
                    Phase::Previews => "Building thumbnails",
                    Phase::CheckingCard => "Checking card contents",
                };
                (phase, progress.done, progress.total)
            }
            Self::Unknown(_) | Self::ReadOnly => ("", 0, 0),
        };
        let fraction = (total > 0).then(|| 100.0 * done.min(total) as f32 / total as f32);
        let status = if self.cancelling() {
            "Cancelling…".into()
        } else if total == 0 {
            if phase.is_empty() {
                "Running…".into()
            } else {
                phase.into()
            }
        } else if phase.is_empty() {
            format!("{done} of {total}")
        } else {
            format!("{phase} · {done} of {total}")
        };
        (status, fraction)
    }

    fn cancel_flag(&self) -> Option<&AtomicBool> {
        match self {
            Self::Files(progress) => Some(&progress.cancel),
            Self::Import(_, cancel) | Self::Unknown(cancel) => Some(cancel),
            Self::ReadOnly => None,
        }
    }

    fn cancelling(&self) -> bool {
        self.cancel_flag().is_some_and(|flag| flag.load(Relaxed))
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Failure {
    pub photo: Option<PhotoId>,
    pub subject: String,
    pub reason: String,
    pub path: Option<PathBuf>,
}

#[derive(Clone)]
#[cfg_attr(
    any(target_os = "macos", target_os = "linux"),
    derive(serde::Serialize, serde::Deserialize)
)]
pub(crate) struct Note {
    pub subject: String,
    pub detail: String,
}

impl Failure {
    pub(crate) fn new(
        photo: Option<PhotoId>,
        subject: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            photo,
            subject: subject.into(),
            reason: reason.into(),
            path: None,
        }
    }

    pub(crate) fn file(path: PathBuf, reason: impl Into<String>) -> Self {
        Self {
            photo: None,
            subject: path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned(),
            reason: reason.into(),
            path: Some(path),
        }
    }
}

struct Job {
    id: Id,
    kind: String,
    catalog: PathBuf,
    generation: u64,
    meter: Option<Meter>,
    summary: String,
    failures: Vec<Failure>,
    notes: Vec<Note>,
    output: Option<PathBuf>,
    saved_key: Option<String>,
}

#[derive(Default)]
pub(crate) struct Activity {
    next: Id,
    jobs: Vec<Job>,
    dialog: Option<(Entity<Dialog>, Subscription)>,
    poll: Option<Task<()>>,
    save_failures: bool,
    pub(crate) thumbnails: Option<(Id, Arc<Progress>)>,
    pub(crate) thumbnails_paused: bool,
}

impl Activity {
    fn insert(&mut self, job: Job) -> Id {
        let id = self.next;
        self.next += 1;
        self.jobs.insert(0, Job { id, ..job });
        id
    }

    fn prune(&mut self) {
        let mut recent = 0;
        self.jobs.retain(|job| {
            if job.meter.is_some() || !job.failures.is_empty() {
                return true;
            }
            recent += 1;
            recent <= RECENT
        });
    }

    pub(crate) fn running(&self, kind: &str) -> bool {
        self.jobs
            .iter()
            .any(|job| job.kind == kind && job.meter.is_some())
    }

    #[cfg(test)]
    pub(crate) fn running_id(&self, kind: &str) -> Option<Id> {
        self.jobs
            .iter()
            .find(|job| job.kind == kind && job.meter.is_some())
            .map(|job| job.id)
    }

    #[cfg(test)]
    pub(crate) fn summary(&self, id: Id) -> Option<&str> {
        self.jobs
            .iter()
            .find(|job| job.id == id && job.meter.is_none())
            .map(|job| job.summary.as_str())
    }

    #[cfg(test)]
    pub(crate) fn completed_summaries(&self, kind: &str) -> Vec<&str> {
        self.jobs.iter().filter(|job| job.kind == kind && job.meter.is_none())
            .map(|job| job.summary.as_str()).collect()
    }

    #[cfg(test)]
    pub(crate) fn latest_completed(&self, kind: &str) -> Option<Id> {
        self.jobs
            .iter()
            .find(|job| job.kind == kind && job.meter.is_none())
            .map(|job| job.id)
    }

    #[cfg(test)]
    pub(crate) fn failures(&self, id: Id) -> &[Failure] {
        self.jobs
            .iter()
            .find(|job| job.id == id)
            .map_or(&[], |job| job.failures.as_slice())
    }

    #[cfg(test)]
    pub(crate) fn notes(&self, id: Id) -> &[Note] {
        self.jobs
            .iter()
            .find(|job| job.id == id)
            .map_or(&[], |job| job.notes.as_slice())
    }

    pub(crate) fn visible(&self) -> bool {
        self.dialog.is_some()
    }

    pub(crate) fn detach_catalog(&mut self, generation: u64) {
        for job in &self.jobs {
            if job.generation == generation
                && job.kind != "Export"
                && let Some(flag) = job.meter.as_ref().and_then(Meter::cancel_flag)
            {
                flag.store(true, Relaxed);
            }
        }
        self.thumbnails_paused = false;
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn failures_path() -> PathBuf {
    crate::app_paths::data_dir().join("activity-failures.json")
}

impl Laika {
    pub(crate) fn restore_activity(&mut self) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.prefs_enabled {
            self.activity.save_failures = true;
            let data = std::fs::read(failures_path())
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            if let Some(data) = data.as_ref().and_then(Value::as_object) {
                for (key, record) in data {
                    let (Some(kind), Some(summary), Some(catalog), Some(failures)) = (
                        record["kind"].as_str(),
                        record["summary"].as_str(),
                        record["catalog"].as_str(),
                        record["failures"].as_array(),
                    ) else {
                        continue;
                    };
                    self.activity.insert(Job {
                        id: 0,
                        kind: kind.into(),
                        catalog: catalog.into(),
                        generation: u64::MAX,
                        meter: None,
                        summary: summary.into(),
                        output: record["output"].as_str().map(PathBuf::from),
                        saved_key: Some(key.clone()),
                        notes: serde_json::from_value(record["notes"].clone()).unwrap_or_default(),
                        failures: failures
                            .iter()
                            .filter_map(|f| {
                                Some(Failure {
                                    photo: f["photo"]
                                        .as_u64()
                                        .and_then(|id| PhotoId::try_from(id).ok()),
                                    subject: f["subject"].as_str()?.into(),
                                    reason: f["reason"].as_str()?.into(),
                                    path: f["path"].as_str().map(PathBuf::from),
                                })
                            })
                            .collect(),
                    });
                }
            }
        }
    }

    pub(crate) fn start_activity(
        &mut self,
        kind: &str,
        meter: Meter,
        cx: &mut Context<Self>,
    ) -> Option<Id> {
        if !SUPPORTED {
            return None;
        }
        let id = self.activity.insert(Job {
            id: 0,
            kind: kind.into(),
            catalog: self.catalog_path.clone(),
            generation: self.generation,
            meter: Some(meter),
            summary: String::new(),
            failures: Vec::new(),
            notes: Vec::new(),
            output: None,
            saved_key: None,
        });
        if self.activity.poll.is_none() {
            self.activity.poll = Some(cx.spawn(async move |app, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(140))
                        .await;
                    if app.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
        cx.notify();
        Some(id)
    }

    pub(crate) fn activity_failure(&mut self, id: Option<Id>, failure: Failure) {
        if let Some(job) = self.activity.jobs.iter_mut().find(|job| Some(job.id) == id) {
            job.failures.push(failure);
        }
    }

    pub(crate) fn activity_notes(&mut self, id: Option<Id>, notes: Vec<Note>) {
        if let Some(job) = self.activity.jobs.iter_mut().find(|job| Some(job.id) == id) {
            job.notes.extend(notes);
        }
    }

    pub(crate) fn finish_activity(
        &mut self,
        id: Option<Id>,
        summary: impl Into<String>,
        failures: Vec<Failure>,
        output: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(job) = self.activity.jobs.iter_mut().find(|job| Some(job.id) == id) else {
            return;
        };
        job.meter = None;
        job.summary = summary.into();
        job.failures.extend(failures);
        job.output = output;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.activity.save_failures && !job.failures.is_empty() {
            let key = format!(
                "{:020}-{}-{}",
                chrono::Utc::now().timestamp_micros(),
                std::process::id(),
                job.id
            );
            let failures = job.failures.iter().map(|f| json!({"photo":f.photo,"subject":f.subject,"reason":f.reason,"path":f.path.as_deref().map(Path::to_string_lossy)})).collect::<Vec<_>>();
            let record = json!({"kind":job.kind,"summary":job.summary,"catalog":job.catalog.to_string_lossy(),"output":job.output.as_deref().map(Path::to_string_lossy),"failures":failures,"notes":job.notes});
            match crate::prefs::modify_json(&failures_path(), |data| {
                data[&key] = record;
                (true, ())
            }) {
                Ok(()) => job.saved_key = Some(key),
                Err(error) => log::warn!("Couldn't keep activity failures: {error}"),
            }
        }
        self.activity.prune();
        if !self.activity.jobs.iter().any(|job| job.meter.is_some()) {
            self.activity.poll = None;
        }
        cx.notify();
    }

    pub(crate) fn open_activity(&mut self, cx: &mut Context<Self>) {
        if self.activity.visible() || !SUPPORTED {
            return;
        }
        let app = cx.weak_entity();
        let panel = cx.new(|_| Panel { app });
        let focus = self.focus.clone();
        let dialog = cx.new(|_| {
            Dialog::with_content("Activity", move || panel.clone()).return_focus_to(&focus)
        });
        let closed = cx.subscribe(&dialog, |app, _, event: &OpenChanged, cx| {
            if !event.0 {
                app.activity.dialog = None;
                cx.notify();
            }
        });
        self.activity.dialog = Some((dialog, closed));
        cx.notify();
    }

    pub(crate) fn activity_dialog(&self) -> Option<Entity<Dialog>> {
        self.activity
            .dialog
            .as_ref()
            .map(|(dialog, _)| dialog.clone())
    }

    pub(crate) fn activity_button(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !SUPPORTED {
            return None;
        }
        let running = self
            .activity
            .jobs
            .iter()
            .filter(|job| job.meter.is_some())
            .count();
        let failed = self
            .activity
            .jobs
            .iter()
            .filter(|job| !job.failures.is_empty())
            .count();
        let label = match (running, failed) {
            (0, 0) => "Activity".into(),
            (n, 0) => format!("Activity · {n}"),
            (_, n) => format!("Activity · {n} failed"),
        };
        Some(
            div()
                .debug_selector(|| "activity-button".into())
                .child(
                    Button::new(label)
                        .id(ui::id("activity-button"))
                        .size(Size::Small)
                        .variant(if failed > 0 {
                            Variant::Outline
                        } else {
                            Variant::Ghost
                        })
                        .on_click(cx.listener(|app, _, _, cx| app.open_activity(cx))),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn cancel_activity(&mut self, id: Id, cx: &mut Context<Self>) {
        let Some(meter) = self
            .activity
            .jobs
            .iter()
            .find(|job| job.id == id)
            .and_then(|job| job.meter.as_ref())
        else {
            return;
        };
        if let Some(cancel) = meter.cancel_flag() {
            cancel.store(true, Relaxed);
        }
        if self
            .activity
            .thumbnails
            .as_ref()
            .is_some_and(|(job, _)| *job == id)
        {
            self.activity.thumbnails_paused = true;
            self.pump_thumbs(cx);
        }
        cx.notify();
    }

    fn dismiss_activity(&mut self, id: Id, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if let Some(key) = self
            .activity
            .jobs
            .iter()
            .find(|job| job.id == id)
            .and_then(|job| job.saved_key.as_ref())
            && let Err(error) = crate::prefs::modify_json(&failures_path(), |data| {
                (
                    data.as_object_mut()
                        .and_then(|data| data.remove(key))
                        .is_some(),
                    (),
                )
            })
        {
            self.show_notice(format!("Couldn't dismiss the saved activity: {error}"), cx);
            return;
        }
        self.activity
            .jobs
            .retain(|job| job.id != id || job.meter.is_some());
        cx.notify();
    }

    fn activity_photo(&self, job: &Job, failure: &Failure) -> Option<PhotoId> {
        failure.photo.filter(|&id| {
            self.catalog_path == job.catalog
                && self.catalog.contains(id)
                && self.catalog.photo(id).name == failure.subject
        })
    }
}

struct Panel {
    app: WeakEntity<Laika>,
}

impl Panel {
    fn action(
        &self,
        label: &'static str,
        key: String,
        cx: &Context<Self>,
        action: impl Fn(&mut Laika, &mut Window, &mut Context<Laika>) + 'static,
    ) -> AnyElement {
        let selector = key.clone();
        div()
            .debug_selector(move || selector.clone())
            .child(
                Button::new(label)
                    .id(ui::id(&key))
                    .variant(Variant::Ghost)
                    .size(Size::Small)
                    .on_click(cx.listener(move |panel, _, window, cx| {
                        panel.app.update(cx, |app, cx| action(app, window, cx)).ok();
                    })),
            )
            .into_any_element()
    }

    fn reveal(
        &self,
        path: PathBuf,
        select: bool,
        key: String,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        self.action("Show in folder", key, cx, move |app, _, cx| {
            if let Err(error) = crate::file_manager::show(std::slice::from_ref(&path), select) {
                app.show_notice(format!("Couldn't open the folder: {error}"), cx);
            }
        })
    }

    fn row(&self, app: &Laika, job: &Job, cx: &Context<Self>) -> AnyElement {
        let t = theme(cx);
        let p = palette(cx);
        let id = job.id;
        let (status, fraction) = job
            .meter
            .as_ref()
            .map_or_else(|| (job.summary.clone(), None), Meter::snapshot);
        let actions = div()
            .flex()
            .items_center()
            .gap(px(t.spacing.xsmall))
            .when(
                job.meter
                    .as_ref()
                    .is_some_and(|meter| meter.cancel_flag().is_some() && !meter.cancelling()),
                |e| {
                    e.child(self.action(
                        "Cancel",
                        format!("activity-cancel-{id}"),
                        cx,
                        move |app, _, cx| app.cancel_activity(id, cx),
                    ))
                },
            )
            .children(
                job.output
                    .clone()
                    .map(|path| {
                        let select = path.is_file();
                        self.reveal(path, select, format!("activity-output-{id}"), cx)
                    }),
            )
            .when(job.meter.is_none() && !job.failures.is_empty(), |e| {
                e.child(self.action(
                    "Dismiss",
                    format!("activity-dismiss-{id}"),
                    cx,
                    move |app, _, cx| app.dismiss_activity(id, cx),
                ))
            });
        div()
            .id(("activity-job", id as usize))
            .role(gpui_pre::accesskit::Role::Group)
            .aria_label(job.kind.clone())
            .aria_description(status.clone())
            .debug_selector(move || format!("activity-job-{id}"))
            .p(px(t.spacing.medium))
            .bg(p.surface)
            .border_1()
            .border_color(p.border)
            .rounded(px(t.radii.medium))
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .font_weight(gpui_pre::FontWeight::SEMIBOLD)
                                    .child(job.kind.clone()),
                            )
                            .child(div().text_color(p.text_muted).child(status)),
                    )
                    .child(actions),
            )
            .children(
                fraction
                    .map(|fraction| ProgressBar::new(format!("{} progress", job.kind), fraction)),
            )
            .children(job.failures.iter().enumerate().map(|(i, failure)| {
                div()
                    .debug_selector(move || format!("activity-failure-{id}-{i}"))
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.small))
                    .border_t_1()
                    .border_color(p.border)
                    .pt(px(t.spacing.small))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_color(t.colors.danger)
                                    .child(failure.subject.clone()),
                            )
                            .child(div().text_color(p.text_muted).child(failure.reason.clone())),
                    )
                    .when_some(app.activity_photo(job, failure), |e, photo| {
                        let catalog = job.catalog.clone();
                        let subject = failure.subject.clone();
                        e.child(self.action(
                            "Show photo",
                            format!("activity-photo-{id}-{i}"),
                            cx,
                            move |app, window, cx| {
                                if app.catalog_path != catalog
                                    || !app.catalog.contains(photo)
                                    || app.catalog.photo(photo).name != subject
                                {
                                    return;
                                }
                                app.activity.dialog = None;
                                app.set_source(Source::All, cx);
                                app.set_filter(app.filter.switched_off(), cx);
                                app.set_library_view(LibraryView::Grid, cx);
                                app.select(photo, cx);
                                window.focus(&app.focus, cx);
                            },
                        ))
                    })
                    .children(failure.path.clone().map(|path| {
                        self.reveal(path, true, format!("activity-source-{id}-{i}"), cx)
                    }))
            }))
            .children(job.notes.iter().enumerate().map(|(i, note)| {
                div()
                    .debug_selector(move || format!("activity-note-{id}-{i}"))
                    .border_t_1()
                    .border_color(p.border)
                    .pt(px(t.spacing.small))
                    .flex()
                    .flex_col()
                    .child(note.subject.clone())
                    .child(div().text_color(p.text_muted).child(note.detail.clone()))
            }))
            .into_any_element()
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(app) = self.app.upgrade() else {
            return div();
        };
        let app = app.read(cx);
        let t = theme(cx);
        let jobs = &app.activity.jobs;
        div()
            .debug_selector(|| "activity-panel".into())
            .w(px(540.0).min(window.viewport_size().width - px(84.0)))
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .when(app.activity.thumbnails_paused, |e| {
                e.child(self.action(
                    "Resume thumbnails",
                    "activity-resume-thumbnails".into(),
                    cx,
                    |app, _, cx| {
                        app.activity.thumbnails_paused = false;
                        cx.notify();
                    },
                ))
            })
            .when(jobs.is_empty(), |e| e.child("No background activity yet."))
            .child(
                div()
                    .id("activity-jobs")
                    .max_h(px(540.0).min(window.viewport_size().height - px(180.0)))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(t.spacing.small))
                    .children(
                        jobs.iter()
                            .filter(|job| job.meter.is_some())
                            .chain(jobs.iter().filter(|job| job.meter.is_none()))
                            .map(|job| self.row(app, job, cx)),
                    ),
            )
            .child(div().flex().justify_end().child(self.action(
                "Done",
                "activity-done".into(),
                cx,
                |_, window, cx| {
                    window.dispatch_action(Box::new(mkit::dialog::Dismiss), cx);
                },
            )))
    }
}
