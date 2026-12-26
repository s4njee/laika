//! The proof of concept's one screen: a photo, the Basic sliders, and how long each develop took.

use std::sync::Arc;

use futures::StreamExt;
use gpui_pre::{
    AppContext, Context, Div, Entity, FontWeight, IntoElement, ObjectFit, Render, RenderImage, SharedString,
    Subscription, Window, div, img, prelude::*, px,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::core::theme::Theme;
use mkit::precision_slider::{self, PrecisionSlider};
use mkit::segmented_control::{self, Item as Segment, SegmentedControl};

use crate::imaging::space::Target;
use crate::imaging::{self, DEFAULT_WHITE, Developed, Param, Prepared, Settings, SourceImage, gpu, scene};
use crate::{MONO, SANS, checks, page};

/// The long edge the photo is developed at while it is edited, as in the Mac app.
const DEVELOP_EDGE: u32 = 1800;
const PANEL: f32 = 276.0;
const LABEL: f32 = 72.0;
const VALUE: f32 = 46.0;
/// How many of the latest develops the average on screen is taken over.
const RECENT: usize = 20;

const EFFECTS: [Param; 1] = [Param::Vignette];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Engine {
    Gpu,
    Cpu,
}

impl Engine {
    fn name(self) -> &'static str {
        match self {
            Engine::Gpu => "GPU",
            Engine::Cpu => "CPU",
        }
    }
}

pub struct Develop {
    photo: Option<Arc<Prepared>>,
    name: SharedString,
    sample: usize,
    settings: Settings,
    sliders: Vec<(Param, Entity<PrecisionSlider>)>,
    engine_control: Entity<SegmentedControl>,
    /// Where the visitor asked for develops to run.
    engine: Engine,
    /// Whether the browser gave a GPU: `None` until it has answered.
    gpu: Option<bool>,
    image: Option<Arc<RenderImage>>,
    developing: bool,
    /// The settings changed while a develop was running: develop again when it is back.
    stale: bool,
    /// Where the latest develops ran and the milliseconds each took, newest last.
    recent: Vec<(Engine, f64)>,
    /// What the page last did besides developing, a line each.
    notes: Vec<SharedString>,
    picker: Option<page::Picker>,
    _subscriptions: Vec<Subscription>,
}

impl Develop {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let settings = Settings::default();
        let mut subscriptions = Vec::new();
        let sliders: Vec<_> = Param::TONE
            .iter()
            .chain(&Param::PRESENCE)
            .chain(&EFFECTS)
            .map(|&param| {
                let (min, max, step) = param.range();
                let slider = cx.new(|_| {
                    PrecisionSlider::controlled(param.label(), settings.get(param) as f64, min, max, step)
                        .reset_value(param.default_value() as f64)
                        .bipolar(param.bipolar())
                });
                subscriptions.push(cx.subscribe(&slider, move |this: &mut Self, slider, e: &precision_slider::ChangeRequested, cx| {
                    slider.update(cx, |s, cx| s.set_value(e.0, cx));
                    this.settings.set(param, e.0 as f32);
                    this.request_develop(cx);
                    cx.notify();
                }));
                (param, slider)
            })
            .collect();
        let engine_control = cx.new(|_| {
            SegmentedControl::controlled("Develop on", vec![Segment::new("gpu", "GPU"), Segment::new("cpu", "CPU")], Some("gpu".into()))
        });
        subscriptions.push(cx.subscribe(&engine_control, |this: &mut Self, _, e: &segmented_control::ValueChanged, cx| {
            let engine = if e.0.as_deref() == Some("cpu") || this.gpu == Some(false) { Engine::Cpu } else { Engine::Gpu };
            this.set_engine(engine, cx);
        }));

        let picker = page::files().map(|(picker, mut opened)| {
            cx.spawn(async move |this, cx| {
                while let Some(file) = opened.next().await {
                    if this.update(cx, |this, cx| this.open(file, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
            picker
        });

        // The browser's GPU first, so the first develop already runs on it; then a photo.
        cx.spawn(async move |this, cx| {
            let started = page::now();
            let found = gpu::open().await;
            let took = page::now() - started;
            this.update(cx, |this, cx| {
                this.gpu = Some(found);
                this.note(if found { format!("WebGPU ready, passes built in {took:.0} ms") } else { "No WebGPU in this browser: developing on the CPU".into() });
                if !found {
                    this.set_engine(Engine::Cpu, cx);
                }
                this.show_sample(0, cx);
            })
            .ok();
        })
        .detach();

        Self {
            photo: None,
            name: "".into(),
            sample: 0,
            settings,
            sliders,
            engine_control,
            engine: Engine::Gpu,
            gpu: None,
            image: None,
            developing: false,
            stale: false,
            recent: Vec::new(),
            notes: Vec::new(),
            picker,
            _subscriptions: subscriptions,
        }
    }

    fn note(&mut self, line: String) {
        log::info!("{line}");
        self.notes.push(line.into());
    }

    fn set_engine(&mut self, engine: Engine, cx: &mut Context<Self>) {
        self.engine = engine;
        let value = if engine == Engine::Gpu { "gpu" } else { "cpu" };
        self.engine_control.update(cx, |control, cx| control.set_value(Some(value.into()), cx));
        self.recent.clear();
        self.request_develop(cx);
        cx.notify();
    }

    fn show_sample(&mut self, index: usize, cx: &mut Context<Self>) {
        self.sample = index;
        let started = page::now();
        let source = scene::sample(index).render(DEVELOP_EDGE, DEVELOP_EDGE * 2 / 3);
        let drawn = page::now() - started;
        self.notes.clear();
        self.note(format!("Sample photo drawn in {drawn:.0} ms"));
        self.show(format!("Sample {}", index + 1), source, cx);
    }

    /// A picked or dropped file becomes the photo.
    fn open(&mut self, file: page::Opened, cx: &mut Context<Self>) {
        let started = page::now();
        self.notes.clear();
        match imaging::decode::decode_bytes(&file.bytes, Some(DEVELOP_EDGE)) {
            Ok(source) => {
                self.note(format!("{} read in {:.0} ms", file.name, page::now() - started));
                self.show(file.name, source, cx);
            }
            Err(error) => self.note(format!("Couldn't read {}: {error}", file.name)),
        }
        cx.notify();
    }

    fn show(&mut self, name: String, source: SourceImage, cx: &mut Context<Self>) {
        let started = page::now();
        let prepared = Prepared::new(Arc::new(source));
        self.note(format!("{} × {} prepared in {:.0} ms", prepared.width(), prepared.height(), page::now() - started));
        self.name = name.into();
        self.photo = Some(Arc::new(prepared));
        self.recent.clear();
        self.request_develop(cx);
        cx.notify();
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.settings = Settings::default();
        for (param, slider) in &self.sliders {
            let value = self.settings.get(*param) as f64;
            slider.update(cx, |s, cx| s.set_value(value, cx));
        }
        self.request_develop(cx);
        cx.notify();
    }

    /// Develop the photo as it is now set. One develop runs at a time: a change made while
    /// one is out is developed when it comes back.
    fn request_develop(&mut self, cx: &mut Context<Self>) {
        let Some(photo) = self.photo.clone() else { return };
        if self.developing {
            self.stale = true;
            return;
        }
        self.developing = true;
        let (settings, engine) = (self.settings, self.engine);
        cx.spawn(async move |this, cx| {
            let started = page::now();
            let (developed, engine) = develop(&photo, &settings, engine).await;
            let took = page::now() - started;
            this.update(cx, |this, cx| {
                if let Some(old) = this.image.replace(render_shown(developed)) {
                    cx.drop_image(old, None);
                }
                this.recent.push((engine, took));
                if this.recent.len() > RECENT {
                    this.recent.remove(0);
                }
                this.developing = false;
                if std::mem::take(&mut this.stale) {
                    this.request_develop(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Develop every case on both and say how far apart the pixels are: the Mac app's test
    /// that the GPU is within a level of the CPU, run where this page runs.
    fn compare(&mut self, cx: &mut Context<Self>) {
        let Some(photo) = self.photo.clone() else { return };
        self.notes.clear();
        self.note("Comparing the CPU and the GPU…".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (mut worst, mut worst_case, mut declined, mut compared, mut differing) = (0u8, "", 0, 0u64, 0u64);
            let cases = checks::cases();
            for (case, settings) in &cases {
                let cpu = imaging::develop(&photo, settings, DEFAULT_WHITE);
                let Some(gpu) = gpu::develop_to_async(&photo, settings, DEFAULT_WHITE, &Target::SRGB).await else {
                    log::info!("compare: {case}: the GPU declined");
                    declined += 1;
                    continue;
                };
                if (gpu.width, gpu.height) != (cpu.width, cpu.height) {
                    log::info!("compare: {case}: {} × {} on the GPU, {} × {} on the CPU", gpu.width, gpu.height, cpu.width, cpu.height);
                    declined += 1;
                    continue;
                }
                let (mut far, mut off) = (0u8, 0u64);
                // Pixels more than a level apart, and a few of them to look at.
                let (mut out, mut examples) = (0u64, Vec::new());
                for (i, (a, b)) in cpu.bgra.chunks_exact(4).zip(gpu.bgra.chunks_exact(4)).enumerate() {
                    let apart = (0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap_or(0);
                    far = far.max(apart);
                    off += (0..4).filter(|&c| a[c] != b[c]).count() as u64;
                    if apart > 1 {
                        out += 1;
                        if examples.len() < 6 || out % 16 == 0 && examples.len() < 12 {
                            examples.push(format!("({}, {}) {:?} {:?}", i as u32 % cpu.width, i as u32 / cpu.width, &a[..3], &b[..3]));
                        }
                    }
                }
                log::info!("compare: {case}: at most {far} apart, {off} of {} values differ", cpu.bgra.len());
                if out > 0 {
                    log::info!("compare: {case}: {out} pixels more than a level apart, CPU then GPU: {}", examples.join("; "));
                }
                compared += cpu.bgra.len() as u64;
                differing += off;
                if far > worst {
                    (worst, worst_case) = (far, case);
                }
            }
            this.update(cx, |this, cx| {
                this.notes.clear();
                this.note(format!("{} of {} cases compared", cases.len() - declined, cases.len()));
                this.note(if worst == 0 { "Every value the same".into() } else { format!("At most {worst}/255 apart ({worst_case})") });
                this.note(format!("{:.3}% of values differ", differing as f64 * 100.0 / compared.max(1) as f64));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Time develops on both, with plain settings and with many stages on.
    fn time_both(&mut self, cx: &mut Context<Self>) {
        let Some(photo) = self.photo.clone() else { return };
        self.notes.clear();
        self.note("Timing…".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut lines = Vec::new();
            for (what, settings) in [("default", Settings::default()), ("many stages", checks::busy())] {
                for (engine, runs) in [(Engine::Gpu, 30), (Engine::Cpu, 8)] {
                    let mut times = Vec::new();
                    // Each run a little different, so none is answered from what the last left.
                    // The first is not counted: it sends the photo to the GPU.
                    for run in 0..=runs {
                        let settings = settings.with(&[(Param::Exposure, settings.get(Param::Exposure) + run as f32 * 0.01)]);
                        let started = page::now();
                        let (_, ran_on) = develop(&photo, &settings, engine).await;
                        if ran_on == engine && run > 0 {
                            times.push(page::now() - started);
                        }
                    }
                    if times.is_empty() {
                        continue;
                    }
                    times.sort_by(f64::total_cmp);
                    lines.push(format!("{} {what}: median {:.1} ms, best {:.1}", engine.name(), times[times.len() / 2], times[0]));
                }
            }
            this.update(cx, |this, cx| {
                this.notes.clear();
                this.note(format!("{} × {}", photo.width(), photo.height()));
                for line in lines {
                    this.note(line);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---------------------------------------------------------------- rendering

    fn render_photo(&self, cx: &mut Context<Self>) -> Div {
        let theme = *cx.global::<Theme>();
        let waiting = match (self.gpu, &self.photo) {
            (None, _) => "Asking the browser for its GPU…",
            (_, None) => "Preparing the photo…",
            _ => "Developing…",
        };
        div().flex_1().min_w(px(0.0)).p(px(theme.spacing.xlarge)).flex().items_center().justify_center().child(match &self.image {
            Some(image) => img(image.clone()).size_full().object_fit(ObjectFit::Contain).into_any_element(),
            None => div().text_color(theme.colors.text_muted).child(waiting).into_any_element(),
        })
    }

    fn render_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = *cx.global::<Theme>();
        let c = theme.colors;
        let button = |label: &'static str, key: &str| Button::new(label).id(id(key)).variant(ButtonVariant::Secondary).size(ButtonSize::Small);
        div()
            .id("panel")
            .w(px(PANEL))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(theme.spacing.xsmall))
            .p(px(theme.spacing.large))
            .bg(c.surface)
            .border_l_1()
            .border_color(c.border)
            .child(group_label("Photo", cx))
            .child(
                div()
                    .flex()
                    .gap(px(theme.spacing.small))
                    .child(stretch(button("Next sample", "next-sample").on_click(cx.listener(|this, _, _, cx| this.show_sample(this.sample + 1, cx)))))
                    .child(stretch(button("Open photo…", "open-photo").on_click(cx.listener(|this, _, _, _| {
                        if let Some(picker) = &this.picker {
                            picker.open();
                        }
                    })))),
            )
            .child(caption("Or drop a JPEG or PNG on the page.", cx))
            .child(group_label("Develop on", cx).mt(px(theme.spacing.large)))
            .child(self.engine_control.clone())
            .child(self.render_timing(cx))
            .child(group_label("Tone", cx).mt(px(theme.spacing.large)))
            .children(Param::TONE.iter().map(|&param| self.slider_row(param, cx)).collect::<Vec<_>>())
            .child(group_label("Presence", cx).mt(px(theme.spacing.large)))
            .children(Param::PRESENCE.iter().map(|&param| self.slider_row(param, cx)).collect::<Vec<_>>())
            .child(group_label("Effects", cx).mt(px(theme.spacing.large)))
            .children(EFFECTS.iter().map(|&param| self.slider_row(param, cx)).collect::<Vec<_>>())
            .child(div().mt(px(theme.spacing.large)).flex().child(stretch(button("Reset", "reset").on_click(cx.listener(|this, _, _, cx| this.reset(cx))))))
            .child(group_label("Checks", cx).mt(px(theme.spacing.large)))
            .child(
                div()
                    .flex()
                    .gap(px(theme.spacing.small))
                    .child(stretch(button("Compare", "compare").on_click(cx.listener(|this, _, _, cx| this.compare(cx)))))
                    .child(stretch(button("Time both", "time-both").on_click(cx.listener(|this, _, _, cx| this.time_both(cx))))),
            )
            .children(self.notes.iter().map(|line| caption(line.clone(), cx)).collect::<Vec<_>>())
    }

    /// Where the last develop ran and how long it and the ones before it took.
    fn render_timing(&self, cx: &mut Context<Self>) -> Div {
        let theme = *cx.global::<Theme>();
        let text = match self.recent.last() {
            Some(&(engine, last)) => {
                let same: Vec<f64> = self.recent.iter().filter(|(e, _)| *e == engine).map(|(_, ms)| *ms).collect();
                let mean = same.iter().sum::<f64>() / same.len() as f64;
                format!("{} {last:.1} ms · mean of {} {mean:.1} ms", engine.name(), same.len())
            }
            None => "No develop yet".into(),
        };
        div().font_family(MONO).text_size(px(theme.typography.caption)).text_color(theme.colors.text_muted).child(text)
    }

    fn slider_row(&self, param: Param, cx: &mut Context<Self>) -> Div {
        let theme = *cx.global::<Theme>();
        let c = theme.colors;
        let slider = self.sliders.iter().find(|(p, _)| *p == param).map(|(_, s)| s.clone()).expect("a slider per parameter");
        div()
            .h(px(theme.controls.small))
            .flex()
            .items_center()
            .gap(px(theme.spacing.small))
            .child(div().w(px(LABEL)).flex_none().whitespace_nowrap().text_color(c.text_muted).child(param.label()))
            .child(div().flex_1().min_w(px(0.0)).child(slider))
            .child(
                div()
                    .w(px(VALUE))
                    .h(px(20.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .px(px(5.0))
                    .rounded(px(theme.radii.small))
                    .bg(c.background)
                    .font_family(MONO)
                    .text_size(px(theme.typography.caption))
                    .child(param.format_for(self.settings.get(param), None)),
            )
    }
}

impl Render for Develop {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let c = theme.colors;
        let size = self.photo.as_ref().map(|photo| format!("{} × {}", photo.width(), photo.height())).unwrap_or_default();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(c.background)
            .text_color(c.text)
            .font_family(SANS)
            .text_size(px(theme.typography.body))
            .child(
                div()
                    .h(px(44.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(theme.spacing.medium))
                    .px(px(theme.spacing.xlarge))
                    .bg(c.surface)
                    .border_b_1()
                    .border_color(c.border)
                    .child(div().font_weight(FontWeight::MEDIUM).child("Silverprint"))
                    .child(div().text_color(c.text_muted).child("Develop, in the browser"))
                    .child(div().flex_1())
                    .child(div().text_color(c.text_muted).child(self.name.clone()))
                    .child(div().font_family(MONO).text_size(px(theme.typography.caption)).text_color(c.text_muted).child(size)),
            )
            .child(div().flex_1().min_h(px(0.0)).flex().child(self.render_photo(cx)).child(self.render_panel(cx)))
    }
}

/// Develop where asked, or on the CPU when the GPU declines: the pixels and where they were made.
async fn develop(photo: &Prepared, settings: &Settings, engine: Engine) -> (Developed, Engine) {
    let on_gpu = if engine == Engine::Gpu { gpu::develop_to_async(photo, settings, DEFAULT_WHITE, &Target::SRGB).await } else { None };
    match on_gpu {
        Some(developed) => (developed, Engine::Gpu),
        None => (imaging::develop(photo, settings, DEFAULT_WHITE), Engine::Cpu),
    }
}

/// An image for the window from developed pixels (blue first, as GPUI takes them).
fn render_shown(developed: Developed) -> Arc<RenderImage> {
    let buffer = image::RgbaImage::from_raw(developed.width, developed.height, developed.bgra).expect("developed buffer matches its size");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

/// A stable element id for mkit's builder components, which otherwise number themselves per render.
fn id(key: &str) -> usize {
    key.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)) as usize
}

fn group_label(label: &'static str, cx: &mut Context<Develop>) -> Div {
    let theme = *cx.global::<Theme>();
    div().text_size(px(theme.typography.caption)).font_weight(FontWeight::MEDIUM).text_color(theme.colors.text_muted).child(label)
}

fn caption(text: impl Into<SharedString>, cx: &mut Context<Develop>) -> Div {
    let theme = *cx.global::<Theme>();
    div().text_size(px(theme.typography.caption)).text_color(theme.colors.text_muted).child(text.into())
}

/// Let an mkit button fill its share of a row.
fn stretch(child: impl IntoElement) -> Div {
    div().flex_1().flex().flex_col().child(child)
}
