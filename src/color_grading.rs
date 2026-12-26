//! The Color grading panel (L19).
//!
//! - **All** shows the Shadows, Midtones and Highlights wheels side by side. **Shadows**,
//!   **Mid**, **High** and **Global** each show one large wheel with its Hue, Saturation and
//!   Luminance sliders.
//! - On a wheel, the angle is the hue and the distance from the centre is the saturation: drag
//!   the handle, or click anywhere on the wheel. A double-click puts it back to the centre.
//! - **Blending** sets how far the zones run into each other; **Balance** gives more of the
//!   photo to the shadows (negative) or the highlights (positive).
//! - The switch in the panel's header turns the grade off without losing it.
//!
//! One drag is one history step. The wheels are mkit's `ColourWheel`; they only report what the
//! pointer asks for, and the photo's settings stay the single source of what the grade is.

use crate::develop_help::{ControlHelp, ACTIVATE, CHOOSE};
use gpui_pre::{AppContext, Context, Div, Entity, IntoElement, Subscription, div, prelude::*, px};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::colour_tools::{ColourWheel, WheelChanged, WheelDragPhase, WheelDragged, WheelReset};
use mkit::disclosure::DisclosurePanel;
use mkit::segmented_control::{self, Item as Segment, SegmentedControl};
use mkit::switch::{self, Switch};

use crate::app::Laika;
use crate::workspace::Section;
use crate::develop::{adjustment_header, panel_trigger, toggler};
use crate::imaging::Param;
use crate::imaging::grading::{Part, Zone};
use crate::ui::{self, MONO, group_label, palette, theme};

/// The panel's id among the Develop panels.
pub const PANEL: &str = "color-grading";
/// Wheel diameters: three across in the All view, one on its own otherwise.
const SMALL: f32 = 78.0;
const LARGE: f32 = 148.0;

/// What the panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradingView {
    /// Shadows, Midtones and Highlights together.
    All,
    One(Zone),
}

impl GradingView {
    const ALL: [GradingView; 5] = [
        GradingView::All,
        GradingView::One(Zone::Shadows),
        GradingView::One(Zone::Midtones),
        GradingView::One(Zone::Highlights),
        GradingView::One(Zone::Global),
    ];

    fn id(self) -> &'static str {
        match self {
            GradingView::All => "all",
            GradingView::One(Zone::Shadows) => "shadows",
            GradingView::One(Zone::Midtones) => "midtones",
            GradingView::One(Zone::Highlights) => "highlights",
            GradingView::One(Zone::Global) => "global",
        }
    }

    fn from_id(id: &str) -> Option<GradingView> {
        Self::ALL.into_iter().find(|v| v.id() == id)
    }

    fn segment(self) -> Segment {
        match self {
            GradingView::All => crate::develop_help::segment(Segment::new(self.id(), "All"), "All wheels", "Show the shadows, midtones, and highlights together."),
            GradingView::One(Zone::Shadows) => crate::develop_help::segment(Segment::new(self.id(), "Shadows"), "Shadows", "Tint the darkest parts of the photo."),
            GradingView::One(Zone::Midtones) => crate::develop_help::segment(Segment::new(self.id(), "Mid"), "Midtones", "Tint the midtones of the photo."),
            GradingView::One(Zone::Highlights) => crate::develop_help::segment(Segment::new(self.id(), "High"), "Highlights", "Tint the bright parts of the photo."),
            GradingView::One(Zone::Global) => crate::develop_help::segment(Segment::new(self.id(), "Global"), "Global", "Tint the whole photo."),
        }
    }
}

/// A zone's hue and saturation as its wheel takes them: degrees, and 0 to 1.
fn wheel_value(settings: &crate::imaging::Settings, zone: Zone) -> (f64, f64) {
    let hue = settings.get(Param::Grade(zone, Part::Hue)) as f64;
    (hue, settings.get(Param::Grade(zone, Part::Saturation)) as f64 / 100.0)
}

/// What a wheel asks for, as slider values: a whole hue from 0 to 359 and a whole saturation.
pub fn slider_values(hue: f64, saturation: f64) -> (f32, f32) {
    let hue = hue.round().rem_euclid(360.0) as f32;
    ((hue).min(359.0), (saturation.clamp(0.0, 1.0) * 100.0).round() as f32)
}

pub struct GradingPanel {
    pub tabs: Entity<SegmentedControl>,
    pub switch: Entity<Switch>,
    /// The All view's wheels: Shadows, Midtones, Highlights.
    pub small: [Entity<ColourWheel>; 3],
    /// One large wheel per zone.
    pub large: [Entity<ColourWheel>; 4],
    pub view: GradingView,
    /// The history step a wheel drag in progress writes.
    pub drag: Option<String>,
    /// Whether the wheels were last shown switched on.
    shown_on: Option<bool>,
}

pub fn new_panel(cx: &mut Context<Laika>) -> (GradingPanel, Vec<Subscription>) {
    let tabs = cx.new(|_| {
        SegmentedControl::controlled(
            "Color grading",
            GradingView::ALL.into_iter().map(GradingView::segment).collect(),
            Some(GradingView::All.id().into()),
        )
    });
    let switch = cx.new(|_| Switch::controlled("Color grading on", true).label_hidden(true));
    let mut subscriptions = vec![
        cx.subscribe(&tabs, |this, _, e: &segmented_control::ValueChanged, cx| {
            if let Some(view) = e.0.as_deref().and_then(GradingView::from_id) {
                this.set_grading_view(view, cx);
            }
        }),
        cx.subscribe(&switch, |this, _, e: &switch::ChangeRequested, cx| this.set_grade_on(e.0, cx)),
    ];
    let mut wheel = |zone: Zone, size: f32, cx: &mut Context<Laika>| {
        let wheel = cx.new(|_| ColourWheel::controlled(format!("{} color", zone.label()), 0.0, 0.0).size(size));
        subscriptions.push(cx.subscribe(&wheel, move |this, _, e: &WheelChanged, cx| this.grade_wheel_changed(zone, e, cx)));
        subscriptions.push(cx.subscribe(&wheel, move |this, _, e: &WheelDragged, cx| this.grade_wheel_dragged(e.0, cx)));
        subscriptions.push(cx.subscribe(&wheel, move |this, _, _: &WheelReset, cx| this.reset_grade_colour(zone, cx)));
        wheel
    };
    let small = [Zone::Shadows, Zone::Midtones, Zone::Highlights].map(|zone| wheel(zone, SMALL, cx));
    let large = Zone::ALL.map(|zone| wheel(zone, LARGE, cx));
    let panel = GradingPanel { tabs, switch, small, large, view: GradingView::All, drag: None, shown_on: None };
    (panel, subscriptions)
}

impl Laika {
    /// Bring the wheels and the header switch in line with the photo. Called every frame;
    /// nothing is pushed unless it has changed.
    pub fn sync_grading(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        let settings = self.photo().settings;
        let on = settings.grade_on;
        let switched = self.grading.shown_on != Some(on);
        let wheels = Zone::ALL.into_iter().zip(self.grading.large.iter()).chain(Zone::ALL.into_iter().zip(self.grading.small.iter()));
        for (zone, wheel) in wheels {
            let (hue, saturation) = wheel_value(&settings, zone);
            let shown = wheel.read(cx);
            let moved = (shown.hue() - hue).abs() > 1e-6 || (shown.saturation() - saturation).abs() > 1e-6;
            if moved || switched {
                wheel.update(cx, |wheel, cx| {
                    wheel.set_value(hue, saturation, cx);
                    wheel.set_disabled(!on, cx);
                });
            }
        }
        self.grading.shown_on = Some(on);
        if self.grading.switch.read(cx).is_checked() != on {
            self.grading.switch.update(cx, |switch, cx| {
                switch.set_checked(on);
                cx.notify();
            });
        }
    }

    pub fn set_grading_view(&mut self, view: GradingView, cx: &mut Context<Self>) {
        self.grading.view = view;
        self.grading.tabs.update(cx, |tabs, cx| tabs.set_value(Some(view.id().into()), cx));
        cx.notify();
    }

    /// The header switch: the grade stays as set, and applies or doesn't.
    pub fn set_grade_on(&mut self, on: bool, cx: &mut Context<Self>) {
        self.edit(cx, |photo| {
            if photo.settings.grade_on != on {
                photo.settings.grade_on = on;
                photo.record("grade-switch", "Color grading", if on { "On" } else { "Off" });
            }
        });
    }

    /// A wheel drag began or ended.
    fn grade_wheel_dragged(&mut self, phase: WheelDragPhase, cx: &mut Context<Self>) {
        match phase {
            WheelDragPhase::Started => {
                self.grading.drag = Some(format!("grade-drag-{}", self.photo().history.len()));
            }
            WheelDragPhase::Ended => {
                self.grading.drag = None;
                self.save_now(cx);
                cx.notify();
            }
        }
    }

    /// A wheel asks for this hue and saturation for its zone.
    pub(crate) fn grade_wheel_changed(&mut self, zone: Zone, e: &WheelChanged, cx: &mut Context<Self>) {
        let (hue, saturation) = slider_values(e.hue, e.saturation);
        let (hue_param, saturation_param) = (Param::Grade(zone, Part::Hue), Param::Grade(zone, Part::Saturation));
        let settings = self.photo().settings;
        if (settings.get(hue_param), settings.get(saturation_param)) == (hue, saturation) {
            return;
        }
        let dragging = self.grading.drag.is_some();
        // From the keyboard there is no drag: steps on the same wheel run into one.
        let key = self.grading.drag.clone().unwrap_or_else(|| format!("grade-keys-{zone:?}"));
        let photo = self.photo_mut();
        photo.settings.set(hue_param, hue);
        photo.settings.set(saturation_param, saturation);
        photo.record(key, format!("{} color", zone.label()), format!("H {hue:.0}° S {saturation:.0}"));
        self.sync_controls(cx);
        self.sync_grading(cx);
        self.request_develop(cx);
        if !dragging {
            self.save_now(cx);
        }
        cx.notify();
    }

    /// A double-click on a wheel: no colour for that zone. Its luminance stays.
    pub fn reset_grade_colour(&mut self, zone: Zone, cx: &mut Context<Self>) {
        self.grading.drag = None;
        self.edit(cx, |photo| {
            let (hue, saturation) = (Param::Grade(zone, Part::Hue), Param::Grade(zone, Part::Saturation));
            if photo.settings.get(hue) == 0.0 && photo.settings.get(saturation) == 0.0 {
                return;
            }
            photo.settings.set(hue, 0.0);
            photo.settings.set(saturation, 0.0);
            let key = format!("grade-reset-{}", photo.history.len());
            photo.record(key, format!("{} color", zone.label()), "Reset");
        });
    }

    /// Reset what the panel is showing: one zone, or (in All) the whole grade.
    pub fn reset_grading_view(&mut self, cx: &mut Context<Self>) {
        let (params, label): (Vec<Param>, &str) = match self.grading.view {
            GradingView::All => (Param::GRADE.to_vec(), "Color grading"),
            GradingView::One(zone) => (Part::ALL.map(|part| Param::Grade(zone, part)).to_vec(), zone.label()),
        };
        self.edit(cx, |photo| {
            if params.iter().all(|&p| photo.settings.get(p) == p.default_value()) {
                return;
            }
            for &param in &params {
                photo.settings.set(param, param.default_value());
            }
            let key = format!("grade-reset-{}", photo.history.len());
            photo.record(key, label, "Reset");
        });
    }

    // ---------------------------------------------------------------- the panel

    /// One of the All view's wheels, with its name and what it is set to.
    fn grading_small_wheel(&self, index: usize, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        let zone = Zone::ALL[index];
        let settings = self.photo().settings;
        let (hue, saturation) = (settings.get(Param::Grade(zone, Part::Hue)), settings.get(Param::Grade(zone, Part::Saturation)));
        let readout = if saturation == 0.0 { "—".to_string() } else { format!("{hue:.0}° {saturation:.0}") };
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(t.spacing.xsmall))
            .child(group_label(zone.label(), cx))
            .child(
                div()
                    .debug_selector(move || format!("grade-wheel-{}", zone.label()))
                    .child(self.grading.small[index].clone().help(&format!("tip-wheel-small-{index}"), "Color wheel", "Drag around the wheel for hue and outward for saturation.", "Drag the wheel")),
            )
            .child(div().font_family(MONO).text_size(px(t.typography.caption)).text_color(p.text_muted).child(readout))
    }

    pub fn render_color_grading(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let open = self.open_panels.contains(&PANEL);
        let trigger = panel_trigger(PANEL, crate::strings::text(cx, crate::strings::text(cx, "Color grading")), open, cx)
            .trailing(div().debug_selector(|| "color-grading-switch".into()).child(self.grading.switch.clone().help("tip-color-grading", crate::strings::text(cx, crate::strings::text(cx, "Color grading")), crate::strings::text(cx, crate::strings::text(cx, "Enable the saved color tints for each tonal range.")), ACTIVATE)))
            .on_toggle(toggler(cx, |app, cx| app.toggle_adjustment(Section::ColorGrading, cx)));
        let trigger = adjustment_header(Section::ColorGrading, trigger, cx);
        if !open {
            return div().border_b_1().border_color(p.border).child(trigger);
        }
        let wheels = match self.grading.view {
            GradingView::All => {
                let wheels: Vec<Div> = (0..3).map(|i| self.grading_small_wheel(i, cx)).collect();
                div().flex().justify_between().children(wheels)
            }
            GradingView::One(zone) => {
                let rows: Vec<Div> =
                    Part::ALL.iter().map(|&part| self.slider_row(Param::Grade(zone, part), cx)).collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(t.spacing.xsmall))
                    .child(
                        div().flex().justify_center().py(px(t.spacing.small)).child(
                            div()
                                .debug_selector(|| "grade-wheel-large".into())
                                .child(self.grading.large[zone as usize].clone().help("tip-wheel-large", crate::strings::text(cx, crate::strings::text(cx, "Color wheel")), "Drag around the wheel for hue and outward for saturation.", "Drag the wheel")),
                        ),
                    )
                    .children(rows)
            }
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .pb(px(t.spacing.small))
            .child(self.grading.tabs.clone().help("tip-grading-view", "Grading view", "Choose one tonal range or see three wheels together.", CHOOSE))
            .child(wheels)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(t.spacing.xsmall))
                    .pt(px(t.spacing.small))
                    .border_t_1()
                    .border_color(p.border)
                    .child(self.slider_row(Param::GradeBlending, cx))
                    .child(self.slider_row(Param::GradeBalance, cx)),
            )
            .child(
                div().flex().justify_end().child(
                    Button::new("Reset")
                        .id(ui::id("grading-reset"))
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, _, cx| this.reset_grading_view(cx)))
                        .help("grading-reset-help", crate::strings::text(cx, crate::strings::text(cx, "Reset Color grading")), "Restore the default grade for the current view.", ACTIVATE),
                ),
            );
        div()
            .border_b_1()
            .border_color(p.border)
            .child(trigger)
            .child(DisclosurePanel::new("color-grading-panel", crate::strings::text(cx, crate::strings::text(cx, "Color grading"))).px(px(t.spacing.medium)).child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_have_stable_ids() {
        for view in GradingView::ALL {
            assert_eq!(GradingView::from_id(view.id()), Some(view));
        }
        assert_eq!(GradingView::from_id("nope"), None);
    }

    /// A wheel's value becomes whole slider values, with the hue kept inside 0–359.
    #[test]
    fn wheel_values_become_slider_values() {
        assert_eq!(slider_values(224.4, 0.347), (224.0, 35.0));
        assert_eq!(slider_values(359.6, 1.2), (0.0, 100.0));
        assert_eq!(slider_values(-10.0, -0.5), (350.0, 0.0));
        let settings = crate::imaging::Settings::default()
            .with(&[(Param::Grade(Zone::Midtones, Part::Hue), 120.0), (Param::Grade(Zone::Midtones, Part::Saturation), 40.0)]);
        assert_eq!(wheel_value(&settings, Zone::Midtones), (120.0, 0.4));
        assert_eq!(wheel_value(&settings, Zone::Shadows), (0.0, 0.0));
    }
}
