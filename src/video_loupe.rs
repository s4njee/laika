//! Playback and non-destructive clip trimming in Library Loupe.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_pre::{AnyElement, AppContext, Context, Entity, ObjectFit, RenderImage, Subscription, Task, div, img, prelude::*, px};
use mkit::button::{Button, Size, Variant};
use mkit::slider::{self, Slider};
use mkit::select::{self, OptionItem, Select};

use crate::app::{Laika, render_image};
use crate::catalog::PhotoId;
use crate::develop::toggler;
use crate::imaging::{Developed, SourceImage};
use crate::ui::{self, palette, theme};
use crate::video::{self, Edit, Grade, Info, Playback, Preset};

pub(crate) struct VideoLoupe {
    id: PhotoId,
    path: PathBuf,
    info: Info,
    position: u64,
    trim: Range<u64>,
    edit: Edit,
    sliders: Vec<Entity<Slider>>,
    profile: Entity<Select>,
    preset: Entity<Select>,
    playhead: Entity<Slider>,
    range: Entity<Slider>,
    _subscriptions: Vec<Subscription>,
    frame: Option<Arc<RenderImage>>,
    seek: Option<Task<()>>,
    seek_pending: bool,
    playing: Option<Task<()>>,
    saving: bool,
    problem: Option<String>,
}

impl VideoLoupe {
    fn new(
        id: PhotoId, path: PathBuf, info: Info, edit: Edit, preset: Preset,
        profiles: Vec<OptionItem>, cx: &mut Context<Laika>,
    ) -> Self {
        let end = info.duration_ms as f64;
        let trim = edit.range(info);
        let position = trim.start;
        let step = end.min(40.0);
        let playhead = cx.new(|_| Slider::controlled("Video position", vec![position as f64], 0.0, end, step));
        let range = cx.new(|_| Slider::controlled("Trim range", vec![trim.start as f64, trim.end as f64], 0.0, end, step));
        let mut subscriptions = vec![
            cx.subscribe(&playhead, |app, _, event: &slider::ChangeRequested, cx| {
                if let Some(&value) = event.0.first() {
                    app.seek_video(value.round() as u64, cx);
                }
            }),
            cx.subscribe(&range, |app, _, event: &slider::ChangeRequested, cx| {
                if let [start, end] = event.0.as_slice() {
                    app.trim_video(start.round() as u64..end.round() as u64, cx);
                }
            }),
        ];
        let sliders = Grade::CONTROLS.into_iter().enumerate().map(|(index, param)| {
            let (min, max, step) = param.range();
            let slider = cx.new(|_| Slider::controlled(param.label(), vec![edit.grade.get(index) as f64], min, max, step));
            subscriptions.push(cx.subscribe(&slider, move |app, _, event: &slider::ChangeRequested, cx| {
                if let Some(&value) = event.0.first() {
                    app.edit_clip_grade(Some(index), |grade| grade.set(index, value as f32), cx);
                }
            }));
            slider
        }).collect();
        let profile = cx.new(|_| Select::new("Clip colour profile", profiles, Some(edit.grade.profile.into())));
        let preset = cx.new(|_| Select::new(
            "Clip export preset",
            Preset::ALL.into_iter().map(|preset| OptionItem::new(preset.id(), preset.label())).collect(),
            Some(preset.id().into()),
        ));
        subscriptions.push(cx.subscribe(&profile, |app, _, event: &select::ValueChanged, cx| {
            if let Some(profile) = event.0.as_deref() {
                let id = crate::imaging::profile::known(profile);
                app.edit_clip_grade(None, |grade| grade.profile = id, cx);
            }
        }));
        Self {
            id, path, info, position, trim, edit, sliders, profile, preset, playhead, range,
            _subscriptions: subscriptions, frame: None, seek: None, seek_pending: false,
            playing: None, saving: false, problem: None,
        }
    }

    fn sync_edit(&mut self, edit: Edit, cx: &mut Context<Laika>) -> bool {
        if edit == self.edit {
            return false;
        }
        let grade_changed = self.edit.grade != edit.grade;
        let trim_changed = self.edit.trim != edit.trim;
        if grade_changed || trim_changed {
            self.playing = None;
        }
        self.edit = edit;
        self.trim = edit.range(self.info);
        self.range.update(cx, |slider, cx| {
            slider.set_value(vec![self.trim.start as f64, self.trim.end as f64], cx);
        });
        let move_to_trim = trim_changed && !self.trim.contains(&self.position);
        if move_to_trim {
            self.position(self.trim.start, cx);
        }
        if grade_changed {
            for (index, slider) in self.sliders.iter().enumerate() {
                slider.update(cx, |slider, cx| slider.set_value(vec![edit.grade.get(index) as f64], cx));
            }
            self.profile.update(cx, |profile, cx| profile.set_value(Some(edit.grade.profile.into()), cx));
        }
        grade_changed || move_to_trim
    }

    fn position(&mut self, ms: u64, cx: &mut Context<Laika>) {
        self.position = ms.min(self.info.duration_ms.saturating_sub(1));
        self.playhead.update(cx, |slider, cx| slider.set_value(vec![self.position as f64], cx));
    }

    fn show_frame(&mut self, image: Arc<RenderImage>, cx: &mut Context<Laika>) {
        if let Some(old) = self.frame.replace(image) {
            cx.drop_image(old, None);
        }
        self.problem = None;
        cx.notify();
    }
}

fn render_source(source: SourceImage) -> Arc<RenderImage> {
    render_image(video::display_pixels(&source, &crate::imaging::space::display()))
}

impl Laika {
    pub(crate) fn close_video_loupe(&mut self, cx: &mut Context<Self>) {
        if let Some(video) = self.video_loupe.take() && let Some(image) = video.frame {
            cx.drop_image(image, None);
        }
    }

    pub(crate) fn retry_video_frame(&mut self, cx: &mut Context<Self>) {
        if let Some(video) = &mut self.video_loupe
            && video.playing.is_none()
        {
            self.load_video_frame(cx);
        }
    }

    fn load_video_frame(&mut self, cx: &mut Context<Self>) {
        let Some(video) = &mut self.video_loupe else { return };
        if video.seek.is_some() {
            video.seek_pending = true;
            return;
        }
        let (id, position, path, info, grade) = (video.id, video.position, video.path.clone(), video.info, video.edit.grade);
        video.seek_pending = false;
        let job = cx.background_executor().spawn(async move {
            video::display_source(&path, position, info, grade, video::PLAY_EDGE)
        });
        video.seek = Some(cx.spawn(async move |app, cx| {
            let result = job.await;
            app.update(cx, |app, cx| {
                let Some(video) = app.video_loupe.as_mut().filter(|video| video.id == id) else { return };
                video.seek = None;
                if video.position == position && video.edit.grade == grade && video.playing.is_none() {
                    match result {
                        Ok((actual, source)) => {
                            if actual != position {
                                video.position(actual, cx);
                            }
                            video.show_frame(render_source(source), cx);
                        }
                        Err(error) => video.problem = Some(error),
                    }
                }
                if video.seek_pending && video.playing.is_none() {
                    app.load_video_frame(cx);
                }
                cx.notify();
            }).ok();
        }));
    }

    fn seek_video(&mut self, position: u64, cx: &mut Context<Self>) {
        let Some(video) = &mut self.video_loupe else { return };
        video.playing = None;
        video.position(position, cx);
        self.load_video_frame(cx);
        cx.notify();
    }

    pub(crate) fn trim_video(&mut self, trim: Range<u64>, cx: &mut Context<Self>) {
        let Some(video) = &self.video_loupe else { return };
        if trim.start >= trim.end || trim.end > video.info.duration_ms || trim == video.trim {
            return;
        }
        let id = video.id;
        let saved = (trim != (0..video.info.duration_ms)).then_some([trim.start, trim.end]);
        self.mark_photos(&[id], "trim clip", Some(crate::undo::Group::ClipEdit(id, None)), cx,
            |photo| photo.clip_edit.trim = saved);
    }

    pub(crate) fn edit_clip_grade(
        &mut self, control: Option<usize>, change: impl FnOnce(&mut Grade), cx: &mut Context<Self>,
    ) {
        let Some(video) = &self.video_loupe else { return };
        let id = video.id;
        let mut grade = self.catalog.photo(id).clip_edit.grade;
        let before = grade;
        change(&mut grade);
        if grade != before {
            self.mark_photos(&[id], "adjust clip", control.map(|index| crate::undo::Group::ClipEdit(id, Some(index))), cx,
                |photo| photo.clip_edit.grade = grade);
        }
    }

    pub(crate) fn set_video_poster(&mut self, poster: Option<u64>, cx: &mut Context<Self>) {
        let Some(video) = &self.video_loupe else { return };
        let id = video.id;
        let poster = poster.filter(|&position| position < video.info.duration_ms);
        if self.catalog.photo(id).clip_edit.poster == poster {
            return;
        }
        self.mark_photos(&[id], "clip poster frame", None, cx, |photo| photo.clip_edit.poster = poster);
        self.forget_thumb(id, cx);
    }

    fn toggle_video(&mut self, cx: &mut Context<Self>) {
        let Some(video) = &mut self.video_loupe else { return };
        if video.playing.take().is_some() {
            cx.notify();
            return;
        }
        let end = video.trim.end;
        let mut start = video.position;
        if start < video.trim.start || start.saturating_add(42) >= end {
            start = video.trim.start;
        }
        video.position(start, cx);
        video.seek = None;
        video.seek_pending = false;
        video.problem = None;
        let path = video.path.clone();
        let info = video.info;
        let mut player = match Playback::start(&path, info, start, end, video.edit.grade) {
            Ok(player) => player,
            Err(error) => {
                video.problem = Some(error);
                cx.notify();
                return;
            }
        };
        video.playing = Some(cx.spawn(async move |app, cx| {
            let mut displayed = false;
            loop {
                cx.background_executor().timer(video::POLL).await;
                let (frame, ended) = {
                    let mut stream = player.stream.lock().unwrap_or_else(|e| e.into_inner());
                    (stream.frame.take(), stream.ended)
                };
                if let Some(mut frame) = frame {
                    if !displayed && info.audio {
                        player.start_audio(&path, frame.ms, end);
                    }
                    displayed = true;
                    crate::imaging::space::display().convert_bgra(&mut frame.bgra, frame.width as usize);
                    let image = Developed { width: frame.width, height: frame.height, bgra: frame.bgra, histogram: Default::default() };
                    if app.update(cx, |app, cx| {
                        if let Some(video) = &mut app.video_loupe {
                            video.position(frame.ms, cx);
                            video.show_frame(render_image(image), cx);
                        }
                    }).is_err() {
                        return;
                    }
                }
                if ended {
                    app.update(cx, |app, cx| {
                        if let Some(video) = &mut app.video_loupe {
                            video.playing = None;
                            if !displayed {
                                video.problem = Some("Couldn't play this clip. Check that the video codec is supported.".into());
                            }
                            cx.notify();
                        }
                    }).ok();
                    return;
                }
            }
        }));
        cx.notify();
    }

    fn save_video(&mut self, still: bool, cx: &mut Context<Self>) {
        let Some(video) = &mut self.video_loupe else { return };
        if video.saving {
            return;
        }
        video.saving = true;
        video.playing = None;
        let (generation, id) = (self.generation, video.id);
        let (path, position, info) = (video.path.clone(), video.position, video.info);
        let edit = self.catalog.photo(id).clip_edit;
        let trim = edit.range(info);
        let preset = video.preset.read(cx).value().and_then(Preset::from_id)
            .unwrap_or_else(|| video::default_preset(&self.prefs));
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let (suffix, extension) = if still { ("frame", "png") } else { ("edited", preset.extension()) };
        let name = format!("{stem}-{suffix}.{extension}");
        let folder = path.parent().map(Path::to_path_buf).unwrap_or_else(crate::export::default_folder);
        let picked = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn(async move |app, cx| {
            let result = match picked.await {
                Ok(Ok(Some(mut destination))) => {
                    if !destination.extension().is_some_and(|e| e.eq_ignore_ascii_case(extension)) {
                        destination.set_extension(extension);
                    }
                    let target = destination.clone();
                    let saved = cx.background_executor().spawn(async move {
                        if still {
                            video::save_frame(&path, position, edit.grade, &target)
                        } else {
                            let cancel = std::sync::atomic::AtomicBool::new(false);
                            video::render_clip(&path, trim, edit.grade, preset, &target, false, &cancel)?
                                .then_some(()).ok_or_else(|| "A file with this name already exists. Choose a different name.".into())
                        }
                    }).await;
                    Some(saved.map(|()| destination))
                }
                _ => None,
            };
            app.update(cx, |app, cx| {
                if app.generation != generation {
                    return;
                }
                if let Some(video) = app.video_loupe.as_mut().filter(|video| video.id == id) {
                    video.saving = false;
                }
                match result {
                    Some(Ok(path)) if still && app.selected == id => app.open_photo(path, cx),
                    Some(Ok(path)) => app.show_notice(format!("Saved {}", path.display()), cx),
                    Some(Err(error)) => app.show_notice(error, cx),
                    None => {}
                }
                cx.notify();
            }).ok();
        }).detach();
        cx.notify();
    }

    pub(crate) fn render_video_loupe(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let id = self.selected;
        if self.video_loupe.as_ref().is_none_or(|video| video.id != id) {
            self.close_video_loupe(cx);
            let photo = self.photo();
            if let (Some(path), Some(info)) = (photo.origin.path(), photo.exif.video) {
                let profiles = crate::imaging::profile::PROFILES.iter()
                    .filter(|profile| profile.id != crate::imaging::profile::CAMERA)
                    .map(|profile| OptionItem::new(profile.id, profile.name))
                    .chain(self.presets.creative_profiles.iter().map(|profile| OptionItem::new(profile.key(), &profile.name)))
                    .collect();
                self.video_loupe = Some(VideoLoupe::new(
                    id, path.to_path_buf(), info, photo.clip_edit, video::default_preset(&self.prefs), profiles, cx,
                ));
                self.load_video_frame(cx);
            }
        }
        let saved = self.photo().clip_edit;
        if self.video_loupe.as_mut().is_some_and(|video| video.sync_edit(saved, cx)) {
            self.load_video_frame(cx);
        }
        let p = palette(cx);
        let t = theme(cx);
        let image = self.video_loupe.as_ref().and_then(|video| video.frame.clone()).or_else(|| self.thumb(id, cx));
        let Some(video) = &self.video_loupe else { return div().flex_1().into_any_element() };
        let playing = video.playing.is_some();
        let missing = self.video_availability.missing(video::Tool::Ffmpeg);
        let needed: &[video::Tool] = if video.info.audio {
            &[video::Tool::Ffmpeg, video::Tool::Ffplay]
        } else {
            &[video::Tool::Ffmpeg]
        };
        let notice = self.video_availability.notice(cx.weak_entity(), needed, false);
        let saving = video.saving;
        let capturing = saving || video.seek.is_some() || video.frame.is_none();
        let title = self.photo().name.clone();
        let position = video.position;
        let time = format!("{} / {}", video::time_label(video.position / 1000), video.info.duration_label());
        let selection = format!("{} – {}", position_label(video.trim.start), position_label(video.trim.end));
        let button = |label, id| Button::new(label).id(ui::id(id)).size(Size::Small);
        let surround = if self.review.preview.is_some() { gpui_pre::rgb(0x000000) } else { self.prefs.value(&crate::settings::LOUPE_SURROUND).color() };
        let stage = div().flex_1().min_h(px(0.0)).relative().bg(surround).overflow_hidden()
            .children(image.map(|image| img(image).size_full().object_fit(ObjectFit::Contain)))
            .children((!missing).then_some(video.problem.as_ref()).flatten().map(|problem| {
                div().absolute().bottom(px(t.spacing.medium)).left(px(t.spacing.medium)).right(px(t.spacing.medium))
                    .p(px(t.spacing.small)).rounded(px(t.radii.small)).bg(p.surface).child(problem.clone())
            }));
        let transport = div().flex().items_center().gap(px(t.spacing.medium))
            .child(div().debug_selector(|| "video-play".into()).child(
                button(if playing { "Pause" } else { "Play" }, "video-play").disabled(missing && !playing).on_activate(toggler(cx, Self::toggle_video)),
            ))
            .child(div().flex_1().min_w(px(0.0)).debug_selector(|| "video-playhead".into()).child(video.playhead.clone()))
            .child(ui::numeric(time, cx));
        let trimming = div().flex().items_center().gap(px(t.spacing.medium))
            .child(div().text_color(p.text_muted).child("Trim"))
            .child(div().flex_1().min_w(px(0.0)).debug_selector(|| "video-trim".into()).child(video.range.clone()))
            .child(ui::numeric(selection, cx));
        let adjustments = self.video_adjust_open.then(|| {
            let controls = div().id("video-adjustments").debug_selector(|| "video-adjustments".into())
                .w(px(240.)).flex_none().flex().flex_col().overflow_y_scroll()
                .p(px(t.spacing.medium)).gap(px(t.spacing.small)).bg(p.surface)
                .child(div().child("Clip adjustments"))
                .child(video.profile.clone())
                .children(video.sliders.iter().enumerate().map(|(index, slider)| {
                    let param = Grade::CONTROLS[index];
                    div().flex().flex_col()
                        .child(div().flex().justify_between().child(param.label())
                            .child(ui::numeric(format!("{:+.2}", saved.grade.get(index)), cx)))
                        .child(div().debug_selector(move || format!("video-grade-{}", param.key())).child(slider.clone()))
                }))
                .child(button("Reset Adjustments", "video-reset").variant(Variant::Secondary)
                    .on_activate(toggler(cx, |app, cx| app.edit_clip_grade(None, |grade| *grade = Grade::default(), cx))))
                .children(saved.poster.map(|ms| ui::numeric(format!("Poster at {}", position_label(ms)), cx)))
                .child(button("Use Frame as Poster", "video-set-poster").variant(Variant::Secondary)
                    .disabled(capturing)
                    .on_activate(toggler(cx, move |app, cx| app.set_video_poster(Some(position), cx))))
                .when(saved.poster.is_some(), |controls| controls.child(
                    button("Reset Poster", "video-reset-poster").variant(Variant::Secondary)
                        .on_activate(toggler(cx, |app, cx| app.set_video_poster(None, cx))),
                ));
            controls
        });
        let actions = div().flex().items_center().gap(px(t.spacing.small)).flex_wrap()
            .child(div().flex_1().min_w(px(0.0)).truncate().child(title))
            .child(button(if self.video_adjust_open { "Hide Adjustments" } else { "Adjust Clip" }, "video-adjust")
                .on_activate(toggler(cx, |app, cx| { app.video_adjust_open = !app.video_adjust_open; cx.notify(); })))
            .child(div().w(px(160.)).child(video.preset.clone()))
            .child(div().debug_selector(|| "video-capture".into()).child(
                button("Capture Frame…", "video-capture").disabled(capturing || missing).variant(Variant::Secondary)
                    .on_activate(toggler(cx, |app, cx| app.save_video(true, cx))),
            ))
            .child(div().debug_selector(|| "video-save".into()).child(
                button("Save Clip…", "video-save").disabled(saving || missing).variant(Variant::Secondary)
                    .on_activate(toggler(cx, |app, cx| app.save_video(false, cx))),
            ));
        div().id("video-loupe").debug_selector(|| "video-loupe".into())
            .flex_1().min_h(px(0.0)).min_w(px(0.0)).flex().flex_col()
            .child(div().flex_1().min_h(px(0.)).flex().child(stage).children(adjustments))
            .child(div().flex_none().flex().flex_col().gap(px(t.spacing.small)).p(px(t.spacing.medium)).bg(p.surface)
                .children(notice).child(transport).child(trimming).child(actions))
            .into_any_element()
    }
}

fn position_label(ms: u64) -> String {
    format!("{}.{:01}", video::time_label(ms / 1000), ms % 1000 / 100)
}

#[cfg(test)]
impl VideoLoupe {
    pub(crate) fn test_state(&self) -> (bool, u64, Range<u64>) {
        (self.playing.is_some(), self.position, self.trim.clone())
    }
}
