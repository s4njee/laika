//! Colour selection and tonal grading controls.
extern crate gpui_pre as gpui;

use gpui_pre::{
    App, Bounds, Context, DispatchPhase, EventEmitter, FocusHandle, Focusable, HitboxBehavior,
    IntoElement, KeyBinding, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Render, Rgba, StatefulInteractiveElement, Window, actions, canvas, div,
    point, prelude::*, px,
};
use mkit_core::{
    contrast::{composite, relative_luminance},
    theme::{ShadowToken, Theme},
};

/// Resolved card, handle and field colours; see the spec's "Theme tokens used" table.
#[derive(Clone, Copy)]
struct Look {
    /// Card border and wheel outlines (the shadcn "border" role).
    line: Rgba,
    muted: Rgba,
    /// `shadows.small`; transparent in high contrast.
    shadow: ShadowToken,
    handle_fill: Rgba,
    handle_border: Rgba,
    /// Handle ring, composited opaque over `background` so it reads over any wheel hue.
    handle_ring: Rgba,
    field_ring: Rgba,
    field_fill: Rgba,
    field_border: Rgba,
}
/// Mix `foreground` into `base` by `weight`, like CSS `color-mix(in srgb, ...)`.
fn mix(foreground: Rgba, base: Rgba, weight: f32) -> Rgba {
    composite(Rgba { a: weight, ..foreground }, Rgba { a: 1.0, ..base })
}
fn look(t: &Theme) -> Look {
    let c = t.colors;
    if t.name == "high-contrast" {
        return Look {
            line: c.border,
            muted: c.background,
            shadow: t.shadows.small,
            handle_fill: c.background,
            handle_border: c.accent,
            handle_ring: c.focus,
            field_ring: c.focus,
            field_fill: c.background,
            field_border: c.border,
        };
    }
    let dark = relative_luminance(c.background) < 0.5;
    let field_fill = if dark { mix(c.text, c.background, 0.15 * 0.3) } else { c.background };
    Look {
        line: if dark { mix(c.text, c.background, 0.1) } else { c.border },
        muted: mix(c.text, c.background, if dark { 0.12 } else { 0.04 }),
        shadow: t.shadows.small,
        handle_fill: c.background,
        handle_border: c.accent,
        handle_ring: composite(c.focus.opacity(0.5), c.background),
        field_ring: c.focus.opacity(0.5),
        field_fill,
        field_border: if dark { composite(c.text.opacity(0.15), field_fill) } else { c.border },
    }
}
/// The look of a disabled standalone wheel. GPUI applies element opacity to each painted part
/// separately, which would let the disc show through the handle, so the handle stays opaque and
/// its colours are mixed 50% into `background` instead; the disc itself is painted at
/// `DISABLED_ALPHA`. High contrast uses the `disabled` colour for lines, as other components do.
fn disabled_look(look: Look, t: &Theme) -> Look {
    let c = t.colors;
    let high_contrast = t.name == "high-contrast";
    let line = |color: Rgba| if high_contrast { c.disabled } else { color.opacity(DISABLED_ALPHA) };
    Look {
        line: line(look.line),
        handle_fill: mix(look.handle_fill, c.background, DISABLED_ALPHA),
        handle_border: if high_contrast {
            c.disabled
        } else {
            mix(look.handle_border, c.background, DISABLED_ALPHA)
        },
        shadow: ShadowToken {
            color: look.shadow.color.opacity(look.shadow.color.a * DISABLED_ALPHA),
            ..look.shadow
        },
        ..look
    }
}
/// Opacity of a disabled wheel, like the web look's `opacity: .5`.
const DISABLED_ALPHA: f32 = 0.5;
fn box_shadow(shadow: ShadowToken) -> gpui_pre::BoxShadow {
    gpui_pre::BoxShadow {
        color: shadow.color.into(),
        offset: point(px(shadow.x), px(shadow.y)),
        blur_radius: px(shadow.blur),
        spread_radius: px(shadow.spread),
        inset: false,
    }
}
/// shadcn/ui focus ring width, drawn outside a focused handle or field.
const FOCUS_RING_WIDTH: f32 = 3.0;
fn focus_ring(color: Rgba) -> gpui_pre::BoxShadow {
    gpui_pre::BoxShadow {
        color: color.into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(FOCUS_RING_WIDTH),
        inset: false,
    }
}
/// A Slider-thumb handle centred on `center` (relative to the wheel's top-left). GPUI keeps an
/// element's corner radius when spreading a ring shadow, so the focus ring is its own circle.
fn handle(
    center: (f32, f32),
    size: f32,
    focused: bool,
    look: Look,
    theme: &Theme,
) -> impl IntoElement {
    let ring_size = size + FOCUS_RING_WIDTH * 2.0;
    div()
        .absolute()
        .left(px(center.0 - ring_size / 2.0))
        .top(px(center.1 - ring_size / 2.0))
        .size(px(ring_size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(theme.radii.pill))
        .when(focused, |el| el.bg(look.handle_ring))
        .child(
            div()
                .flex_none()
                .size(px(size))
                .rounded(px(theme.radii.pill))
                .bg(look.handle_fill)
                .border(px(theme.borders.hairline))
                .border_color(look.handle_border)
                .when(!focused, |el| el.shadow(vec![box_shadow(look.shadow)])),
        )
}
/// Handle centre for a hue (degrees, zero at the top, clockwise) and a radius fraction.
fn handle_center(size: f32, radius: f32, hue: f64, amount: f64) -> (f32, f32) {
    let a = (hue - 90.0).to_radians();
    let rr = radius * amount as f32;
    (size / 2.0 + rr * a.cos() as f32, size / 2.0 + rr * a.sin() as f32)
}
fn stroke_circle(
    window: &mut Window,
    center: gpui_pre::Point<Pixels>,
    radius: Pixels,
    width: f32,
    color: Rgba,
) {
    let mut ring = gpui_pre::PathBuilder::stroke(px(width));
    for i in 0..=72 {
        let a = i as f32 / 72. * std::f32::consts::TAU;
        let at = point(center.x + radius * a.cos(), center.y + radius * a.sin());
        if i == 0 { ring.move_to(at) } else { ring.line_to(at) }
    }
    if let Ok(path) = ring.build() {
        window.paint_path(path, color);
    }
}
/// Paints a hue–saturation disc as `rings` × `segments` flat wedges. `color` maps the hue
/// (degrees, zero at the top, clockwise) and saturation (percent) at a wedge's middle to its fill.
fn paint_disc(
    window: &mut Window,
    center: gpui_pre::Point<Pixels>,
    radius: Pixels,
    rings: usize,
    segments: usize,
    color: impl Fn(f64, f64) -> Rgba,
) {
    for ring in 0..rings {
        let inner = radius * (ring as f32 / rings as f32);
        let outer = radius * ((ring + 1) as f32 / rings as f32);
        let saturation = (ring as f64 + 0.5) / rings as f64 * 100.0;
        for segment in 0..segments {
            let a0 = segment as f32 / segments as f32 * std::f32::consts::TAU;
            let a1 = (segment + 1) as f32 / segments as f32 * std::f32::consts::TAU;
            let mut wedge = gpui_pre::PathBuilder::fill();
            wedge.move_to(point(center.x + inner * a0.cos(), center.y + inner * a0.sin()));
            wedge.line_to(point(center.x + outer * a0.cos(), center.y + outer * a0.sin()));
            wedge.line_to(point(center.x + outer * a1.cos(), center.y + outer * a1.sin()));
            wedge.line_to(point(center.x + inner * a1.cos(), center.y + inner * a1.sin()));
            wedge.close();
            if let Ok(path) = wedge.build() {
                let hue =
                    wheel_hue((segment as f64 + 0.5) / segments as f64 * std::f64::consts::TAU);
                window.paint_path(path, color(hue, saturation));
            }
        }
    }
}
/// Where `position` is on a wheel filling `bounds`: its hue (degrees) and its distance from the
/// centre as a fraction of the wheel's radius, which is above 1 outside the wheel.
fn wheel_polar(bounds: Bounds<Pixels>, position: gpui_pre::Point<Pixels>) -> (f64, f32) {
    let center =
        point(bounds.origin.x + bounds.size.width / 2., bounds.origin.y + bounds.size.height / 2.);
    let dx = f32::from(position.x - center.x);
    let dy = f32::from(position.y - center.y);
    let radius = (f32::from(bounds.size.width.min(bounds.size.height)) / 2.).max(1.);
    (wheel_hue(dy.atan2(dx) as f64), dx.hypot(dy) / radius)
}
/// HSL lightness (percent) of the grading wheels' and `ColourWheel`'s disc: a fixed middle value,
/// so the hues read whatever is being edited.
const GRADE_LIGHTNESS: f64 = 50.0;

pub const KEY_CONTEXT: &str = "MkitColourTools";
actions!(colour_tools, [HueUp, HueDown, SaturationUp, SaturationDown, LightnessUp, LightnessDown]);

pub fn default_key_bindings() -> [KeyBinding; 6] {
    [
        KeyBinding::new("up", HueUp, Some(KEY_CONTEXT)),
        KeyBinding::new("down", HueDown, Some(KEY_CONTEXT)),
        KeyBinding::new("right", SaturationUp, Some(KEY_CONTEXT)),
        KeyBinding::new("left", SaturationDown, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-up", LightnessUp, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-down", LightnessDown, Some(KEY_CONTEXT)),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Srgb {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsl {
    pub hue: f64,
    pub saturation: f64,
    pub lightness: f64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    pub lightness: f64,
    pub chroma: f64,
    pub hue: f64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colour {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
}

impl Default for Colour {
    fn default() -> Self {
        Self { red: 0.22, green: 0.45, blue: 0.82 }
    }
}
impl Colour {
    pub fn from_srgb(value: Srgb) -> Self {
        Self {
            red: value.red as f64 / 255.0,
            green: value.green as f64 / 255.0,
            blue: value.blue as f64 / 255.0,
        }
    }
    pub fn to_srgb(self) -> Srgb {
        Srgb {
            red: (unit(self.red) * 255.0).round() as u8,
            green: (unit(self.green) * 255.0).round() as u8,
            blue: (unit(self.blue) * 255.0).round() as u8,
        }
    }
    pub fn from_hsl(value: Hsl) -> Self {
        let h = wrap_hue(value.hue) / 360.0;
        let s = unit(value.saturation / 100.0);
        let l = unit(value.lightness / 100.0);
        if s == 0.0 {
            return Self { red: l, green: l, blue: l };
        }
        let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
        let p = 2.0 * l - q;
        Self {
            red: hue_channel(p, q, h + 1.0 / 3.0),
            green: hue_channel(p, q, h),
            blue: hue_channel(p, q, h - 1.0 / 3.0),
        }
    }
    pub fn to_hsl(self) -> Hsl {
        let (r, g, b) = (unit(self.red), unit(self.green), unit(self.blue));
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let d = max - min;
        let l = (max + min) / 2.0;
        let (h, s) = if d == 0.0 {
            (0.0, 0.0)
        } else {
            let s = d / (1.0 - (2.0 * l - 1.0).abs());
            let h = if max == r {
                60.0 * (((g - b) / d).rem_euclid(6.0))
            } else if max == g {
                60.0 * ((b - r) / d + 2.0)
            } else {
                60.0 * ((r - g) / d + 4.0)
            };
            (h, s)
        };
        Hsl { hue: h, saturation: s * 100.0, lightness: l * 100.0 }
    }
    pub fn from_oklch(value: Oklch) -> Self {
        let l = unit(value.lightness);
        let c = if value.chroma.is_finite() { value.chroma.clamp(0.0, 0.5) } else { 0.0 };
        let h = wrap_hue(value.hue).to_radians();
        let a = c * h.cos();
        let b = c * h.sin();
        let l_ = l + 0.3963377774 * a + 0.2158037573 * b;
        let m_ = l - 0.1055613458 * a - 0.0638541728 * b;
        let s_ = l - 0.0894841775 * a - 1.2914855480 * b;
        let ll = l_ * l_ * l_;
        let mm = m_ * m_ * m_;
        let ss = s_ * s_ * s_;
        Self {
            red: unit(srgb(4.0767416621 * ll - 3.3077115913 * mm + 0.2309699292 * ss)),
            green: unit(srgb(-1.2684380046 * ll + 2.6097574011 * mm - 0.3413193965 * ss)),
            blue: unit(srgb(-0.0041960863 * ll - 0.7034186147 * mm + 1.7076147010 * ss)),
        }
    }
    pub fn to_oklch(self) -> Oklch {
        let r = linear(unit(self.red));
        let g = linear(unit(self.green));
        let b = linear(unit(self.blue));
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
        let ll = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
        let aa = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
        let bb = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
        Oklch { lightness: ll, chroma: aa.hypot(bb), hue: wrap_hue(bb.atan2(aa).to_degrees()) }
    }
    fn to_rgba(self) -> Rgba {
        Rgba {
            r: unit(self.red) as f32,
            g: unit(self.green) as f32,
            b: unit(self.blue) as f32,
            a: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GradeOffset {
    pub hue: f64,
    pub saturation: f64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Grading {
    pub shadows: GradeOffset,
    pub midtones: GradeOffset,
    pub highlights: GradeOffset,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ColourChanged(pub Colour);
impl EventEmitter<ColourChanged> for ColourTools {}
#[derive(Clone, Debug, PartialEq)]
pub struct GradingChanged(pub Grading);
impl EventEmitter<GradingChanged> for ColourTools {}

/// A stateful colour editing panel. Values are stored in sRGB and converted at the API boundary.
pub struct ColourTools {
    label: String,
    colour: Colour,
    grading: Grading,
    controlled: bool,
    focus: Option<FocusHandle>,
    wheel_bounds: Option<Bounds<Pixels>>,
    grade_bounds: [Option<Bounds<Pixels>>; 3],
    dragging: bool,
    grade_drag: Option<GradeZone>,
    active_grade: Option<GradeZone>,
    numeric_target: Option<NumericField>,
    numeric_buffer: String,
    numeric_original: Colour,
    numeric_focus: [Option<FocusHandle>; 9],
    grade_focus: [Option<FocusHandle>; 3],
}
impl ColourTools {
    pub fn new(label: impl Into<String>, colour: Colour) -> Self {
        Self::base(label, colour, false)
    }
    pub fn controlled(label: impl Into<String>, colour: Colour) -> Self {
        Self::base(label, colour, true)
    }
    fn base(label: impl Into<String>, colour: Colour, controlled: bool) -> Self {
        Self {
            label: label.into(),
            colour: sanitize(colour),
            grading: Grading::default(),
            controlled,
            focus: None,
            wheel_bounds: None,
            grade_bounds: [None; 3],
            dragging: false,
            grade_drag: None,
            active_grade: None,
            numeric_target: None,
            numeric_buffer: String::new(),
            numeric_original: sanitize(colour),
            numeric_focus: std::array::from_fn(|_| None),
            grade_focus: std::array::from_fn(|_| None),
        }
    }
    pub fn colour(&self) -> Colour {
        self.colour
    }
    pub fn grading(&self) -> Grading {
        self.grading
    }
    pub fn set_colour(&mut self, colour: Colour, cx: &mut Context<Self>) {
        self.colour = sanitize(colour);
        cx.notify();
    }
    pub fn set_grading(&mut self, grading: Grading, cx: &mut Context<Self>) {
        self.grading = sanitize_grading(grading);
        cx.notify();
    }
    pub fn set_srgb(&mut self, value: Srgb, cx: &mut Context<Self>) {
        self.propose_colour(Colour::from_srgb(value), cx);
    }
    pub fn set_hsl(&mut self, value: Hsl, cx: &mut Context<Self>) {
        self.propose_colour(Colour::from_hsl(value), cx);
    }
    pub fn set_oklch(&mut self, value: Oklch, cx: &mut Context<Self>) {
        self.propose_colour(Colour::from_oklch(value), cx);
    }
    pub fn set_grade(&mut self, zone: GradeZone, offset: GradeOffset, cx: &mut Context<Self>) {
        let mut next = self.grading;
        *grade_mut(&mut next, zone) =
            GradeOffset { hue: wrap_hue(offset.hue), saturation: unit(offset.saturation) };
        if next != self.grading {
            if !self.controlled {
                self.grading = next;
                cx.notify();
            }
            cx.emit(GradingChanged(next));
        }
    }
    fn propose_colour(&mut self, next: Colour, cx: &mut Context<Self>) {
        let next = sanitize(next);
        if next == self.colour {
            return;
        }
        if !self.controlled {
            self.colour = next;
            cx.notify();
        }
        cx.emit(ColourChanged(next));
    }
    fn adjust(&mut self, hue: f64, sat: f64, light: f64, cx: &mut Context<Self>) {
        if let Some(zone) = self.active_grade {
            let mut next = self.grading;
            let current = *grade_mut(&mut next, zone);
            *grade_mut(&mut next, zone) = GradeOffset {
                hue: wrap_hue(current.hue + hue),
                saturation: unit(current.saturation + sat / 100.0),
            };
            if next != self.grading {
                if !self.controlled {
                    self.grading = next;
                    cx.notify();
                }
                cx.emit(GradingChanged(next));
            }
            return;
        }
        let hsl = self.colour.to_hsl();
        self.propose_colour(
            Colour::from_hsl(Hsl {
                hue: hsl.hue + hue,
                saturation: hsl.saturation + sat,
                lightness: hsl.lightness + light,
            }),
            cx,
        );
    }
    fn begin_numeric(&mut self, field: NumericField, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.numeric_focus[field.index()].as_ref() {
            window.focus(focus, cx);
        }
        self.activate_numeric(field, cx);
    }
    fn activate_numeric(&mut self, field: NumericField, cx: &mut Context<Self>) {
        self.active_grade = None;
        self.numeric_target = Some(field);
        self.numeric_original = self.colour;
        self.numeric_buffer.clear();
        cx.notify();
    }
    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.numeric_target else { return };
        let key = event.keystroke.key.as_str();
        match key {
            "enter" => {
                self.numeric_target = None;
                self.numeric_buffer.clear();
                cx.notify();
            }
            "escape" => {
                let original = self.numeric_original;
                self.numeric_target = None;
                self.numeric_buffer.clear();
                self.propose_colour(original, cx);
                cx.notify();
            }
            "backspace" => {
                self.numeric_buffer.pop();
                self.apply_numeric(field, cx);
            }
            digit if digit.len() == 1 && digit.as_bytes()[0].is_ascii_digit() => {
                self.numeric_buffer.push_str(key);
                self.apply_numeric(field, cx);
            }
            "." | "period" if !self.numeric_buffer.contains('.') => {
                self.numeric_buffer.push('.');
                self.apply_numeric(field, cx);
            }
            "-" if self.numeric_buffer.is_empty() => {
                self.numeric_buffer.push('-');
                cx.notify();
            }
            _ => {}
        }
    }
    fn apply_numeric(&mut self, field: NumericField, cx: &mut Context<Self>) {
        let Ok(value) = self.numeric_buffer.parse::<f64>() else {
            cx.notify();
            return;
        };
        let hsl = self.colour.to_hsl();
        let lch = self.colour.to_oklch();
        let rgb = self.colour.to_srgb();
        let next = match field {
            NumericField::Red => Colour::from_srgb(Srgb {
                red: value.round().clamp(0., 255.) as u8,
                green: rgb.green,
                blue: rgb.blue,
            }),
            NumericField::Green => Colour::from_srgb(Srgb {
                red: rgb.red,
                green: value.round().clamp(0., 255.) as u8,
                blue: rgb.blue,
            }),
            NumericField::Blue => Colour::from_srgb(Srgb {
                red: rgb.red,
                green: rgb.green,
                blue: value.round().clamp(0., 255.) as u8,
            }),
            NumericField::HslHue => Colour::from_hsl(Hsl {
                hue: value,
                saturation: hsl.saturation,
                lightness: hsl.lightness,
            }),
            NumericField::HslSaturation => {
                Colour::from_hsl(Hsl { hue: hsl.hue, saturation: value, lightness: hsl.lightness })
            }
            NumericField::HslLightness => {
                Colour::from_hsl(Hsl { hue: hsl.hue, saturation: hsl.saturation, lightness: value })
            }
            NumericField::OklchLightness => {
                Colour::from_oklch(Oklch { lightness: value, chroma: lch.chroma, hue: lch.hue })
            }
            NumericField::OklchChroma => {
                Colour::from_oklch(Oklch { lightness: lch.lightness, chroma: value, hue: lch.hue })
            }
            NumericField::OklchHue => Colour::from_oklch(Oklch {
                lightness: lch.lightness,
                chroma: lch.chroma,
                hue: value,
            }),
        };
        self.propose_colour(next, cx);
    }
    fn hue_up(&mut self, _: &HueUp, _: &mut Window, cx: &mut Context<Self>) {
        self.adjust(1., 0., 0., cx);
    }
    fn hue_down(&mut self, _: &HueDown, _: &mut Window, cx: &mut Context<Self>) {
        self.adjust(-1., 0., 0., cx);
    }
    fn saturation_up(&mut self, _: &SaturationUp, _: &mut Window, cx: &mut Context<Self>) {
        self.adjust(0., 1., 0., cx);
    }
    fn saturation_down(&mut self, _: &SaturationDown, _: &mut Window, cx: &mut Context<Self>) {
        self.adjust(0., -1., 0., cx);
    }
    fn lightness_up(&mut self, _: &LightnessUp, _: &mut Window, cx: &mut Context<Self>) {
        self.adjust(0., 0., 1., cx);
    }
    fn lightness_down(&mut self, _: &LightnessDown, _: &mut Window, cx: &mut Context<Self>) {
        self.adjust(0., 0., -1., cx);
    }
    fn update_from_pointer(&mut self, position: gpui_pre::Point<Pixels>, cx: &mut Context<Self>) {
        let Some(bounds) = self.wheel_bounds else { return };
        let center = point(
            bounds.origin.x + bounds.size.width / 2.,
            bounds.origin.y + bounds.size.height / 2.,
        );
        let dx = f32::from(position.x - center.x);
        let dy = f32::from(position.y - center.y);
        let radius = f32::from(bounds.size.width.min(bounds.size.height)) / 2.0;
        let hsl = self.colour.to_hsl();
        self.propose_colour(
            Colour::from_hsl(Hsl {
                hue: wheel_hue(dy.atan2(dx) as f64),
                saturation: (dx.hypot(dy) / radius * 100.0).clamp(0., 100.) as f64,
                lightness: hsl.lightness,
            }),
            cx,
        );
    }
    fn update_grade_from_pointer(
        &mut self,
        zone: GradeZone,
        bounds: Bounds<Pixels>,
        position: gpui_pre::Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let (hue, distance) = wheel_polar(bounds, position);
        self.set_grade(zone, GradeOffset { hue, saturation: distance.clamp(0., 1.) as f64 }, cx);
    }
}

impl Focusable for ColourTools {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.focus.clone().unwrap_or_else(|| cx.focus_handle())
    }
}
impl Render for ColourTools {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let look = look(&theme);
        let keyboard = window.last_input_was_keyboard();
        let hsl = self.colour.to_hsl();
        let rgb = self.colour.to_srgb();
        let lch = self.colour.to_oklch();
        let focus = self.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        let mut numeric_focus = Vec::with_capacity(9);
        for index in 0..9 {
            if self.numeric_focus[index].is_none() {
                let handle = cx.focus_handle().tab_index(index as isize).tab_stop(true);
                self.numeric_focus[index] = Some(handle);
            }
            numeric_focus.push(self.numeric_focus[index].as_ref().unwrap().clone());
        }
        let wheel_entity = cx.entity();
        let root = div().id("mkit-colour-tools").key_context(KEY_CONTEXT)
            .flex().flex_col().gap(px(theme.spacing.medium)).p(px(theme.spacing.medium)).w_full()
            .rounded(px(theme.radii.large)).border(px(theme.borders.hairline)).border_color(look.line).bg(theme.colors.background).shadow(vec![box_shadow(look.shadow)])
            .text_color(theme.colors.text).role(gpui_pre::accesskit::Role::Group).aria_label(self.label.clone())
            .aria_description("Hue and saturation wheel with lightness control, colour values, and tonal grading wheels.");
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(theme.typography.body))
                    .font_weight(gpui_pre::FontWeight::SEMIBOLD)
                    .child("Colour"),
            )
            .child(
                div()
                    .text_size(px(theme.typography.caption))
                    .text_color(theme.colors.text_muted)
                    .child(format!("#{:02X}{:02X}{:02X}", rgb.red, rgb.green, rgb.blue)),
            );
        let wheel_size = theme.controls.large * 4.5;
        let wheel_focused = keyboard && focus.is_focused(window);
        let wheel_handle = handle(
            handle_center(
                wheel_size,
                wheel_size / 2.0 - theme.spacing.xsmall,
                hsl.hue,
                hsl.saturation / 100.0,
            ),
            theme.spacing.large,
            wheel_focused,
            look,
            &theme,
        );
        let wheel = div()
            .id("colour-hue-saturation-wheel")
            .relative()
            .size(px(wheel_size))
            .track_focus(&focus)
            .tab_stop(true)
            .on_action(cx.listener(Self::hue_up))
            .on_action(cx.listener(Self::hue_down))
            .on_action(cx.listener(Self::saturation_up))
            .on_action(cx.listener(Self::saturation_down))
            .on_action(cx.listener(Self::lightness_up))
            .on_action(cx.listener(Self::lightness_down))
            .role(gpui_pre::accesskit::Role::Slider)
            .aria_label("Hue and saturation")
            .aria_value(format!(
                "Hue {:.0} degrees, saturation {:.0} percent",
                hsl.hue, hsl.saturation
            ))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        wheel_entity.update(cx, |picker, _| picker.wheel_bounds = Some(bounds));
                        let center = point(
                            bounds.origin.x + bounds.size.width / 2.,
                            bounds.origin.y + bounds.size.height / 2.,
                        );
                        let radius = bounds.size.width.min(bounds.size.height) / 2.0
                            - px(theme.spacing.xsmall);
                        let current_lightness = wheel_entity.read(cx).colour.to_hsl().lightness;
                        paint_disc(window, center, radius, 5, 72, |hue, saturation| {
                            Colour::from_hsl(Hsl { hue, saturation, lightness: current_lightness })
                                .to_rgba()
                        });
                        stroke_circle(window, center, radius, theme.borders.hairline, look.line);
                        let down = wheel_entity.clone();
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture
                                && event.button == MouseButton::Left
                                && bounds.contains(&event.position)
                            {
                                down.update(cx, |picker, cx| {
                                    picker.dragging = true;
                                    picker.active_grade = None;
                                    window.focus(&picker.focus_handle(cx), cx);
                                    picker.update_from_pointer(event.position, cx);
                                });
                            }
                        });
                        let moved = wheel_entity.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                moved.update(cx, |picker, cx| {
                                    if picker.dragging {
                                        picker.update_from_pointer(event.position, cx);
                                    }
                                });
                            }
                        });
                        let up = wheel_entity.clone();
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                up.update(cx, |picker, _| picker.dragging = false);
                            }
                        });
                    },
                )
                .size_full(),
            )
            .child(wheel_handle);
        let wheel_row =
            div().flex().items_center().gap(px(theme.spacing.medium)).child(wheel).child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme.spacing.xsmall))
                    .child(
                        div()
                            .text_size(px(theme.typography.caption))
                            .text_color(theme.colors.text_muted)
                            .child("Numeric entry"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(theme.spacing.xsmall))
                            .child(numeric_cell(
                                "R",
                                rgb.red.to_string(),
                                NumericField::Red,
                                self,
                                &numeric_focus[0],
                                cx,
                                theme,
                            ))
                            .child(numeric_cell(
                                "G",
                                rgb.green.to_string(),
                                NumericField::Green,
                                self,
                                &numeric_focus[1],
                                cx,
                                theme,
                            ))
                            .child(numeric_cell(
                                "B",
                                rgb.blue.to_string(),
                                NumericField::Blue,
                                self,
                                &numeric_focus[2],
                                cx,
                                theme,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(theme.spacing.xsmall))
                            .child(numeric_cell(
                                "H°",
                                format!("{:.0}", hsl.hue),
                                NumericField::HslHue,
                                self,
                                &numeric_focus[3],
                                cx,
                                theme,
                            ))
                            .child(numeric_cell(
                                "S%",
                                format!("{:.0}", hsl.saturation),
                                NumericField::HslSaturation,
                                self,
                                &numeric_focus[4],
                                cx,
                                theme,
                            ))
                            .child(numeric_cell(
                                "L%",
                                format!("{:.0}", hsl.lightness),
                                NumericField::HslLightness,
                                self,
                                &numeric_focus[5],
                                cx,
                                theme,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(theme.spacing.xsmall))
                            .child(numeric_cell(
                                "L",
                                format!("{:.3}", lch.lightness),
                                NumericField::OklchLightness,
                                self,
                                &numeric_focus[6],
                                cx,
                                theme,
                            ))
                            .child(numeric_cell(
                                "C",
                                format!("{:.3}", lch.chroma),
                                NumericField::OklchChroma,
                                self,
                                &numeric_focus[7],
                                cx,
                                theme,
                            ))
                            .child(numeric_cell(
                                "H°",
                                format!("{:.0}", lch.hue),
                                NumericField::OklchHue,
                                self,
                                &numeric_focus[8],
                                cx,
                                theme,
                            )),
                    ),
            );
        let mut grades = div().flex().gap(px(theme.spacing.small));
        let grade_focus: Vec<FocusHandle> = self
            .grade_focus
            .iter_mut()
            .map(|slot| slot.get_or_insert_with(|| cx.focus_handle().tab_stop(true)).clone())
            .collect();
        let grade_size = theme.controls.large * 1.6;
        for (index, (name, offset)) in [
            ("Shadows", self.grading.shadows),
            ("Midtones", self.grading.midtones),
            ("Highlights", self.grading.highlights),
        ]
        .into_iter()
        .enumerate()
        {
            let entity = cx.entity();
            grades = grades.child(
                div()
                    .id(zone_for(index).id())
                    .track_focus(&grade_focus[index])
                    .tab_stop(true)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(theme.spacing.xsmall))
                    .role(gpui_pre::accesskit::Role::Slider)
                    .aria_label(name)
                    .aria_value(format!(
                        "Hue {:.0} degrees, saturation {:.0} percent",
                        offset.hue,
                        offset.saturation * 100.0
                    ))
                    .on_action(cx.listener(move |picker, _: &HueUp, _, cx| {
                        picker.active_grade = Some(zone_for(index));
                        picker.adjust(1., 0., 0., cx);
                    }))
                    .on_action(cx.listener(move |picker, _: &HueDown, _, cx| {
                        picker.active_grade = Some(zone_for(index));
                        picker.adjust(-1., 0., 0., cx);
                    }))
                    .on_action(cx.listener(move |picker, _: &SaturationUp, _, cx| {
                        picker.active_grade = Some(zone_for(index));
                        picker.adjust(0., 1., 0., cx);
                    }))
                    .on_action(cx.listener(move |picker, _: &SaturationDown, _, cx| {
                        picker.active_grade = Some(zone_for(index));
                        picker.adjust(0., -1., 0., cx);
                    }))
                    .child(
                        div()
                            .relative()
                            .size(px(grade_size))
                            .child(
                                canvas(
                                    move |_, _, _| (),
                                    move |bounds, (), window, cx| {
                                        entity.update(cx, |picker, _| {
                                            picker.grade_bounds[index] = Some(bounds)
                                        });
                                        let center = point(
                                            bounds.origin.x + bounds.size.width / 2.,
                                            bounds.origin.y + bounds.size.height / 2.,
                                        );
                                        let radius = bounds.size.width.min(bounds.size.height) / 2.
                                            - px(theme.borders.regular);
                                        paint_disc(
                                            window,
                                            center,
                                            radius,
                                            4,
                                            48,
                                            |hue, saturation| {
                                                Colour::from_hsl(Hsl {
                                                    hue,
                                                    saturation,
                                                    lightness: GRADE_LIGHTNESS,
                                                })
                                                .to_rgba()
                                            },
                                        );
                                        stroke_circle(
                                            window,
                                            center,
                                            radius,
                                            theme.borders.regular,
                                            look.line,
                                        );
                                        let zone = zone_for(index);
                                        let down = entity.clone();
                                        window.on_mouse_event(
                                            move |event: &MouseDownEvent, phase, window, cx| {
                                                if phase == DispatchPhase::Capture
                                                    && event.button == MouseButton::Left
                                                    && bounds.contains(&event.position)
                                                {
                                                    down.update(cx, |picker, cx| {
                                                        picker.grade_drag = Some(zone);
                                                        picker.active_grade = Some(zone);
                                                        window.focus(&picker.focus_handle(cx), cx);
                                                        picker.update_grade_from_pointer(
                                                            zone,
                                                            bounds,
                                                            event.position,
                                                            cx,
                                                        );
                                                    });
                                                }
                                            },
                                        );
                                        let moved = entity.clone();
                                        window.on_mouse_event(
                                            move |event: &MouseMoveEvent, phase, _, cx| {
                                                if phase == DispatchPhase::Capture {
                                                    moved.update(cx, |picker, cx| {
                                                        if picker.grade_drag == Some(zone) {
                                                            picker.update_grade_from_pointer(
                                                                zone,
                                                                bounds,
                                                                event.position,
                                                                cx,
                                                            );
                                                        }
                                                    });
                                                }
                                            },
                                        );
                                        let up = entity.clone();
                                        window.on_mouse_event(
                                            move |_: &MouseUpEvent, phase, _, cx| {
                                                if phase == DispatchPhase::Capture {
                                                    up.update(cx, |picker, _| {
                                                        picker.grade_drag = None
                                                    });
                                                }
                                            },
                                        );
                                    },
                                )
                                .size(px(grade_size)),
                            )
                            .child(handle(
                                handle_center(
                                    grade_size,
                                    grade_size / 2. - theme.borders.regular,
                                    offset.hue,
                                    offset.saturation,
                                ),
                                theme.spacing.medium,
                                keyboard && grade_focus[index].is_focused(window),
                                look,
                                &theme,
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(theme.typography.caption))
                            .text_color(theme.colors.text_muted)
                            .child(name),
                    ),
            );
        }
        let sample_unavailable = div()
            .flex()
            .items_center()
            .justify_between()
            .rounded(px(theme.radii.medium))
            .border(px(theme.borders.hairline))
            .border_color(look.line)
            .bg(look.muted)
            .px(px(theme.spacing.small))
            .py(px(theme.spacing.xsmall))
            .text_size(px(theme.typography.caption))
            .child(div().child("Eyedropper unavailable on this platform"))
            .child(div().text_color(theme.colors.text_muted).child("Unavailable"));
        root.child(header)
            .child(wheel_row)
            .child(
                div()
                    .text_size(px(theme.typography.caption))
                    .font_weight(gpui_pre::FontWeight::SEMIBOLD)
                    .child("Colour grading"),
            )
            .child(grades)
            .child(sample_unavailable)
    }
}

fn numeric_cell(
    label: &'static str,
    value: String,
    field: NumericField,
    picker: &ColourTools,
    focus: &FocusHandle,
    cx: &mut Context<ColourTools>,
    theme: Theme,
) -> impl IntoElement {
    let look = look(&theme);
    let editing = picker.numeric_target == Some(field);
    let shown = if editing { picker.numeric_buffer.clone() } else { value.clone() };
    div()
        .id(format!("colour-value-{}", field.id()))
        .track_focus(focus)
        .tab_stop(true)
        .flex()
        .flex_col()
        .gap(px(theme.spacing.xsmall))
        .px(px(theme.spacing.xsmall))
        .py(px(theme.spacing.xsmall))
        .rounded(px(theme.radii.medium))
        .border(px(theme.borders.regular))
        .border_color(if editing { theme.colors.focus } else { look.field_border })
        .bg(look.field_fill)
        .shadow(if editing {
            vec![focus_ring(look.field_ring)]
        } else {
            vec![box_shadow(look.shadow)]
        })
        .focus_visible(move |style| {
            style.border_color(theme.colors.focus).shadow(vec![focus_ring(look.field_ring)])
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _event, window, cx| this.begin_numeric(field, window, cx)),
        )
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            if this.numeric_target == Some(field) {
                this.on_key_down(event, window, cx);
            } else if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                this.begin_numeric(field, window, cx);
            }
        }))
        .role(gpui_pre::accesskit::Role::SpinButton)
        .aria_label(format!("{label} numeric colour value"))
        .aria_numeric_value(shown.parse().unwrap_or_else(|_| value.parse().unwrap_or(0.0)))
        .aria_min_numeric_value(field.range().0)
        .aria_max_numeric_value(field.range().1)
        .aria_value(if editing { shown.clone() } else { value })
        .child(
            div()
                .text_size(px(theme.typography.caption))
                .text_color(theme.colors.text_muted)
                .child(label),
        )
        .child(div().text_size(px(theme.typography.body)).child(if editing && shown.is_empty() {
            "Type value".to_owned()
        } else {
            shown
        }))
}
/// The value a [`ColourWheel`] was asked for by the pointer or the keyboard. An uncontrolled
/// wheel has already applied it; a controlled wheel waits for [`ColourWheel::set_value`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WheelChanged {
    pub hue: f64,
    pub saturation: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelDragPhase {
    Started,
    Ended,
}
/// Brackets a pointer drag on a [`ColourWheel`], so a host can make one undo step of it.
/// `Started` is emitted before that press's [`WheelChanged`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WheelDragged(pub WheelDragPhase);
/// A double-click on a [`ColourWheel`]: the host (or, uncontrolled, the wheel) puts it back to
/// the centre.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WheelReset;
impl EventEmitter<WheelChanged> for ColourWheel {}
impl EventEmitter<WheelDragged> for ColourWheel {}
impl EventEmitter<WheelReset> for ColourWheel {}

/// A hue–saturation disc with one handle: angle is hue, distance from the centre is saturation.
///
/// The root element is exactly `size` × `size` px with no card, padding or visible label, so a
/// host can lay several out in a row. Hue zero is at the top and increases clockwise.
pub struct ColourWheel {
    label: String,
    hue: f64,
    saturation: f64,
    controlled: bool,
    size: Option<f32>,
    disabled: bool,
    dragging: bool,
    focus: std::cell::OnceCell<FocusHandle>,
}
impl ColourWheel {
    /// Uncontrolled: the wheel keeps its own value and reports changes.
    pub fn new(label: impl Into<String>, hue: f64, saturation: f64) -> Self {
        Self::base(label, hue, saturation, false)
    }
    /// Controlled: the wheel only proposes changes; the host calls `set_value`.
    pub fn controlled(label: impl Into<String>, hue: f64, saturation: f64) -> Self {
        Self::base(label, hue, saturation, true)
    }
    fn base(label: impl Into<String>, hue: f64, saturation: f64, controlled: bool) -> Self {
        let (hue, saturation) = wheel_value(hue, saturation);
        Self {
            label: label.into(),
            hue,
            saturation,
            controlled,
            size: None,
            disabled: false,
            dragging: false,
            focus: std::cell::OnceCell::new(),
        }
    }
    /// Diameter in px. Default `theme.controls.large * 3.0`.
    pub fn size(mut self, size: f32) -> Self {
        self.size = (size.is_finite() && size > 0.0).then_some(size);
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// Hue in degrees, 0 up to (not including) 360.
    pub fn hue(&self) -> f64 {
        self.hue
    }
    /// Saturation, 0 (centre) to 1 (rim).
    pub fn saturation(&self) -> f64 {
        self.saturation
    }
    /// Notifies; emits nothing.
    pub fn set_value(&mut self, hue: f64, saturation: f64, cx: &mut Context<Self>) {
        (self.hue, self.saturation) = wheel_value(hue, saturation);
        cx.notify();
    }
    /// Disabling a wheel during a drag ends the drag (`WheelDragged(Ended)`).
    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            if disabled {
                self.end_drag(cx);
            }
        }
        cx.notify();
    }
    fn propose(&mut self, hue: f64, saturation: f64, cx: &mut Context<Self>) {
        let (hue, saturation) = wheel_value(hue, saturation);
        if hue == self.hue && saturation == self.saturation {
            return;
        }
        if !self.controlled {
            self.hue = hue;
            self.saturation = saturation;
            cx.notify();
        }
        cx.emit(WheelChanged { hue, saturation });
    }
    /// A keyboard step: `hue` in degrees, `saturation` as a fraction.
    fn step(&mut self, hue: f64, saturation: f64, cx: &mut Context<Self>) {
        if !self.disabled {
            self.propose(self.hue + hue, self.saturation + saturation, cx);
        }
    }
    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.dragging {
            self.dragging = false;
            cx.emit(WheelDragged(WheelDragPhase::Ended));
        }
    }
    /// A press that the wheel's hitbox received; `bounds` is the wheel's root square.
    fn pointer_down(
        &mut self,
        event: &MouseDownEvent,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled || event.button != MouseButton::Left {
            return;
        }
        let (hue, distance) = wheel_polar(bounds, event.position);
        if distance > 1.0 {
            return;
        }
        window.focus(&self.focus_handle(cx), cx);
        // A press while a drag is still open means its release never arrived.
        self.end_drag(cx);
        if event.click_count == 2 {
            if !self.controlled && (self.hue != 0.0 || self.saturation != 0.0) {
                self.hue = 0.0;
                self.saturation = 0.0;
                cx.notify();
            }
            cx.emit(WheelReset);
            return;
        }
        self.dragging = true;
        cx.emit(WheelDragged(WheelDragPhase::Started));
        self.propose(hue, distance as f64, cx);
    }
    fn pointer_move(
        &mut self,
        event: &MouseMoveEvent,
        bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if !self.dragging {
            return;
        }
        if event.pressed_button.is_none() {
            // The release happened where the window did not see it.
            self.end_drag(cx);
            return;
        }
        let (hue, distance) = wheel_polar(bounds, event.position);
        self.propose(hue, distance.clamp(0., 1.) as f64, cx);
    }
    fn pointer_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if event.button == MouseButton::Left {
            self.end_drag(cx);
        }
    }
}
impl Focusable for ColourWheel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        // GPUI takes a tracked handle's own tab-stop flag, not the element's.
        self.focus.get_or_init(|| cx.focus_handle().tab_stop(true)).clone()
    }
}
impl Render for ColourWheel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let disabled = self.disabled;
        let look = if disabled { disabled_look(look(&theme), &theme) } else { look(&theme) };
        let focus = self.focus_handle(cx);
        let default_size = theme.controls.large * 3.0;
        let size = self.size.unwrap_or(default_size);
        // The grading wheels' disc up to the default size; the main wheel's finer one above it.
        let (rings, segments) = if size > default_size { (5, 72) } else { (4, 48) };
        let disc_radius = size / 2.0 - theme.borders.regular;
        let alpha = if disabled { DISABLED_ALPHA } else { 1.0 };
        let focused = !disabled && window.last_input_was_keyboard() && focus.is_focused(window);
        let entity = cx.entity();
        let mut root = div()
            .id("mkit-colour-wheel")
            .debug_selector(|| "mkit-colour-wheel".into())
            .key_context(KEY_CONTEXT)
            .relative()
            .flex_none()
            .size(px(size))
            .role(gpui_pre::accesskit::Role::Slider)
            .aria_label(self.label.clone())
            .aria_value(format!(
                "Hue {:.0} degrees, saturation {:.0} percent",
                self.hue,
                self.saturation * 100.0
            ))
            .when(disabled, |el| el.a11y_synthetic_children(|b| b.parent_node().set_disabled()));
        if !disabled {
            // A disabled wheel takes no focus, from a press or from Tab.
            // No lightness handlers: those actions pass to the host.
            root = root
                .track_focus(&focus)
                .on_action(cx.listener(|wheel, _: &HueUp, _, cx| wheel.step(1., 0., cx)))
                .on_action(cx.listener(|wheel, _: &HueDown, _, cx| wheel.step(-1., 0., cx)))
                .on_action(cx.listener(|wheel, _: &SaturationUp, _, cx| wheel.step(0., 0.01, cx)))
                .on_action(
                    cx.listener(|wheel, _: &SaturationDown, _, cx| wheel.step(0., -0.01, cx)),
                );
        }
        root.child(
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |bounds, hitbox, window, _| {
                    let center = bounds.center();
                    paint_disc(
                        window,
                        center,
                        px(disc_radius),
                        rings,
                        segments,
                        |hue, saturation| {
                            Colour::from_hsl(Hsl { hue, saturation, lightness: GRADE_LIGHTNESS })
                                .to_rgba()
                                .opacity(alpha)
                        },
                    );
                    stroke_circle(
                        window,
                        center,
                        px(disc_radius),
                        theme.borders.regular,
                        look.line,
                    );
                    let down = entity.clone();
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        // The hitbox test respects occlusion, so a press on a popup painted over
                        // the wheel does not move it.
                        if phase == DispatchPhase::Capture
                            && hitbox.is_hovered_at(event.position, window)
                        {
                            down.update(cx, |wheel, cx| {
                                wheel.pointer_down(event, bounds, window, cx)
                            });
                        }
                    });
                    // Window-level, so a drag keeps tracking outside the disc and the window.
                    let moved = entity.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            moved.update(cx, |wheel, cx| wheel.pointer_move(event, bounds, cx));
                        }
                    });
                    let up = entity.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            up.update(cx, |wheel, cx| wheel.pointer_up(event, cx));
                        }
                    });
                },
            )
            .size_full(),
        )
        .child(handle(
            handle_center(size, disc_radius, self.hue, self.saturation),
            theme.spacing.medium,
            focused,
            look,
            &theme,
        ))
    }
}
/// A wheel value made finite and brought into range: hue in [0, 360), saturation in [0, 1].
fn wheel_value(hue: f64, saturation: f64) -> (f64, f64) {
    let hue = wrap_hue(hue);
    // `rem_euclid` rounds a tiny negative hue up to 360.
    (if hue < 360.0 { hue } else { 0.0 }, unit(saturation))
}
fn unit(v: f64) -> f64 {
    if v.is_finite() { v.clamp(0., 1.) } else { 0. }
}
fn wrap_hue(h: f64) -> f64 {
    if h.is_finite() { h.rem_euclid(360.) } else { 0. }
}
fn sanitize(c: Colour) -> Colour {
    Colour { red: unit(c.red), green: unit(c.green), blue: unit(c.blue) }
}
fn sanitize_grading(g: Grading) -> Grading {
    Grading {
        shadows: GradeOffset {
            hue: wrap_hue(g.shadows.hue),
            saturation: unit(g.shadows.saturation),
        },
        midtones: GradeOffset {
            hue: wrap_hue(g.midtones.hue),
            saturation: unit(g.midtones.saturation),
        },
        highlights: GradeOffset {
            hue: wrap_hue(g.highlights.hue),
            saturation: unit(g.highlights.saturation),
        },
    }
}
fn grade_mut(g: &mut Grading, z: GradeZone) -> &mut GradeOffset {
    match z {
        GradeZone::Shadows => &mut g.shadows,
        GradeZone::Midtones => &mut g.midtones,
        GradeZone::Highlights => &mut g.highlights,
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradeZone {
    Shadows,
    Midtones,
    Highlights,
}
impl GradeZone {
    fn id(self) -> &'static str {
        match self {
            Self::Shadows => "colour-grade-shadows",
            Self::Midtones => "colour-grade-midtones",
            Self::Highlights => "colour-grade-highlights",
        }
    }
}
fn zone_for(index: usize) -> GradeZone {
    match index {
        0 => GradeZone::Shadows,
        1 => GradeZone::Midtones,
        _ => GradeZone::Highlights,
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NumericField {
    Red,
    Green,
    Blue,
    HslHue,
    HslSaturation,
    HslLightness,
    OklchLightness,
    OklchChroma,
    OklchHue,
}
impl NumericField {
    fn range(self) -> (f64, f64) {
        match self {
            Self::Red | Self::Green | Self::Blue => (0.0, 255.0),
            Self::HslHue | Self::OklchHue => (0.0, 360.0),
            Self::HslSaturation | Self::HslLightness => (0.0, 100.0),
            Self::OklchLightness => (0.0, 1.0),
            Self::OklchChroma => (0.0, 0.5),
        }
    }
    fn index(self) -> usize {
        match self {
            Self::Red => 0,
            Self::Green => 1,
            Self::Blue => 2,
            Self::HslHue => 3,
            Self::HslSaturation => 4,
            Self::HslLightness => 5,
            Self::OklchLightness => 6,
            Self::OklchChroma => 7,
            Self::OklchHue => 8,
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::Red => "srgb-red",
            Self::Green => "srgb-green",
            Self::Blue => "srgb-blue",
            Self::HslHue => "hsl-hue",
            Self::HslSaturation => "hsl-saturation",
            Self::HslLightness => "hsl-lightness",
            Self::OklchLightness => "oklch-lightness",
            Self::OklchChroma => "oklch-chroma",
            Self::OklchHue => "oklch-hue",
        }
    }
}
fn hue_channel(p: f64, q: f64, mut t: f64) -> f64 {
    if t < 0. {
        t += 1.
    };
    if t > 1. {
        t -= 1.
    };
    if t < 1. / 6. {
        p + (q - p) * 6. * t
    } else if t < 0.5 {
        q
    } else if t < 2. / 3. {
        p + (q - p) * (2. / 3. - t) * 6.
    } else {
        p
    }
}
fn linear(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}
fn srgb(v: f64) -> f64 {
    if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn wheel_hue(angle_radians: f64) -> f64 {
    (angle_radians.to_degrees() + 90.0).rem_euclid(360.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wheel_hue_matches_pointer_and_marker_orientation() {
        assert!((wheel_hue(-std::f64::consts::FRAC_PI_2) - 0.0).abs() < 1e-9);
        assert!((wheel_hue(0.0) - 90.0).abs() < 1e-9);
        assert!((wheel_hue(std::f64::consts::FRAC_PI_2) - 180.0).abs() < 1e-9);
    }
    #[test]
    fn srgb_round_trip_is_exact_for_bytes() {
        for c in [
            Srgb { red: 255, green: 0, blue: 0 },
            Srgb { red: 19, green: 87, blue: 221 },
            Srgb { red: 0, green: 0, blue: 0 },
        ] {
            assert_eq!(Colour::from_srgb(c).to_srgb(), c);
        }
    }
    #[test]
    fn hsl_round_trip_preserves_primary_and_gray() {
        for c in [
            Srgb { red: 255, green: 0, blue: 0 },
            Srgb { red: 0, green: 255, blue: 0 },
            Srgb { red: 102, green: 102, blue: 102 },
        ] {
            let out = Colour::from_hsl(Colour::from_srgb(c).to_hsl()).to_srgb();
            assert!((out.red as i16 - c.red as i16).abs() <= 1);
            assert!((out.green as i16 - c.green as i16).abs() <= 1);
            assert!((out.blue as i16 - c.blue as i16).abs() <= 1);
        }
    }
    #[test]
    fn oklch_round_trip_stays_within_one_byte_in_gamut() {
        for c in [
            Srgb { red: 255, green: 0, blue: 0 },
            Srgb { red: 20, green: 100, blue: 220 },
            Srgb { red: 128, green: 128, blue: 128 },
        ] {
            let out = Colour::from_oklch(Colour::from_srgb(c).to_oklch()).to_srgb();
            assert!((out.red as i16 - c.red as i16).abs() <= 1);
            assert!((out.green as i16 - c.green as i16).abs() <= 1);
            assert!((out.blue as i16 - c.blue as i16).abs() <= 1);
        }
    }

    #[test]
    fn out_of_srgb_oklch_is_clipped_per_channel_and_read_back_from_rgb() {
        let requested = Oklch { lightness: 0.6, chroma: 0.5, hue: 40.0 };
        let clipped = Colour::from_oklch(requested);
        assert_eq!(clipped.to_srgb(), Srgb { red: 255, green: 0, blue: 0 });
        let read_back = clipped.to_oklch();
        assert!((read_back.lightness - requested.lightness).abs() > 0.01);
        assert!((read_back.chroma - requested.chroma).abs() > 0.1);
        assert!((read_back.hue - requested.hue).abs() > 1.0);
    }
}

#[cfg(test)]
mod gpui_tests {
    use super::*;
    use gpui_pre::{Entity, Modifiers, Subscription, TestAppContext, VisualTestContext};

    #[gpui_pre::test]
    fn numeric_entry_accepts_digits_and_emits_colour_proposal(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        let (picker, visual) =
            cx.add_window_view(|_, _| ColourTools::new("Colour", Colour::default()));
        let changes = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = changes.clone();
        let _subscription = visual.update(|_, app| {
            app.subscribe(&picker, move |_, event: &ColourChanged, _| {
                log.borrow_mut().push(event.0)
            })
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.update(|window, cx| {
            let focus = picker.read(cx).numeric_focus[0].clone().unwrap();
            focus.focus(window, cx);
        });
        visual.simulate_keystrokes("enter");
        assert_eq!(
            picker.read_with(visual, |picker, _| picker.numeric_target),
            Some(NumericField::Red)
        );
        visual.simulate_keystrokes("2 0 0 enter");
        let red = picker.read_with(visual, |picker, _| picker.colour.to_srgb().red);
        assert_eq!(red, 200);
        assert_eq!(changes.borrow().last().unwrap().to_srgb().red, 200);
    }

    #[gpui_pre::test]
    fn grading_wheel_pointer_and_keyboard_change_selected_zone(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let (picker, visual) =
            cx.add_window_view(|_, _| ColourTools::new("Colour", Colour::default()));
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = picker.read_with(visual, |picker, _| picker.grade_bounds[0]).unwrap();
        let point = point(bounds.origin.x + bounds.size.width - px(5.), bounds.center().y);
        visual.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
        assert!(picker.read_with(visual, |picker, _| picker.grading.shadows.saturation) > 0.5);
        let before = picker.read_with(visual, |picker, _| picker.grading.shadows.hue);
        visual.update(|window, cx| {
            let focus = picker.read(cx).grade_focus[0].clone().unwrap();
            focus.focus(window, cx);
        });
        visual.simulate_keystrokes("up");
        let after = picker.read_with(visual, |picker, _| picker.grading.shadows.hue);
        assert_ne!(before, after);
        assert_eq!(
            picker.read_with(visual, |picker, _| picker.grading.midtones),
            GradeOffset::default()
        );
    }

    #[gpui_pre::test]
    fn controlled_numeric_input_proposes_until_owner_echo_and_equal_input_is_noop(
        cx: &mut TestAppContext,
    ) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        let original = Colour::default();
        let (picker, visual) =
            cx.add_window_view(|_, _| ColourTools::controlled("Colour", original));
        let proposals = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let observed = proposals.clone();
        let _subscription = visual.update(|_, app| {
            app.subscribe(&picker, move |_, event: &ColourChanged, _| {
                observed.borrow_mut().push(event.0);
            })
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.update(|window, cx| {
            let focus = picker.read(cx).numeric_focus[0].as_ref().unwrap().clone();
            focus.focus(window, cx);
        });
        visual.simulate_keystrokes("enter 2 0 0 enter");

        let proposal = *proposals.borrow().last().expect("typed colour proposal");
        assert_eq!(proposal.to_srgb().red, 200);
        assert_eq!(picker.read_with(visual, |picker, _| picker.colour), original);
        let proposal_count = proposals.borrow().len();
        picker.update(visual, |picker, cx| picker.set_colour(proposal, cx));
        assert_eq!(picker.read_with(visual, |picker, _| picker.colour), proposal);
        picker.update(visual, |picker, cx| picker.set_srgb(proposal.to_srgb(), cx));
        assert_eq!(
            proposals.borrow().len(),
            proposal_count,
            "equal owner echo is not a new proposal"
        );
    }

    #[gpui_pre::test]
    fn controlled_grading_keyboard_proposes_then_owner_echoes_and_equal_set_is_noop(
        cx: &mut TestAppContext,
    ) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let (picker, visual) =
            cx.add_window_view(|_, _| ColourTools::controlled("Colour", Colour::default()));
        let proposals = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let observed = proposals.clone();
        let _subscription = visual.update(|_, app| {
            app.subscribe(&picker, move |_, event: &GradingChanged, _| {
                observed.borrow_mut().push(event.0);
            })
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.update(|window, cx| {
            let focus = picker.read(cx).grade_focus[0].as_ref().unwrap().clone();
            focus.focus(window, cx);
        });
        visual.simulate_keystrokes("up");

        let requested = *proposals.borrow().last().expect("grading proposal");
        assert_eq!(requested.shadows, GradeOffset { hue: 1.0, saturation: 0.0 });
        assert_eq!(picker.read_with(visual, |picker, _| picker.grading), Grading::default());
        let proposal_count = proposals.borrow().len();
        picker.update(visual, |picker, cx| picker.set_grading(requested, cx));
        assert_eq!(picker.read_with(visual, |picker, _| picker.grading), requested);
        picker.update(visual, |picker, cx| {
            picker.set_grade(GradeZone::Shadows, requested.shadows, cx)
        });
        assert_eq!(
            proposals.borrow().len(),
            proposal_count,
            "equal grading echo is not a new proposal"
        );

        visual.simulate_keystrokes("up");
        assert_eq!(proposals.borrow().last().unwrap().shadows.hue, 2.0);
        assert_eq!(picker.read_with(visual, |picker, _| picker.grading), requested);
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Seen {
        Changed(f64, f64),
        Drag(WheelDragPhase),
        Reset,
    }
    type SeenLog = std::rc::Rc<std::cell::RefCell<Vec<Seen>>>;
    /// Mounts `wheel` as the window root with keys bound, and records everything it emits.
    fn mount_wheel(
        cx: &mut TestAppContext,
        wheel: ColourWheel,
    ) -> (Entity<ColourWheel>, &mut VisualTestContext, SeenLog, [Subscription; 3]) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        cx.update(|app| app.bind_keys(default_key_bindings()));
        let (view, visual) = cx.add_window_view(|_, _| wheel);
        let seen = SeenLog::default();
        let (changed, dragged, reset) = (seen.clone(), seen.clone(), seen.clone());
        let subscriptions = visual.update(|_, app| {
            [
                app.subscribe(&view, move |_, event: &WheelChanged, _| {
                    changed.borrow_mut().push(Seen::Changed(event.hue, event.saturation))
                }),
                app.subscribe(&view, move |_, event: &WheelDragged, _| {
                    dragged.borrow_mut().push(Seen::Drag(event.0))
                }),
                app.subscribe(&view, move |_, _: &WheelReset, _| {
                    reset.borrow_mut().push(Seen::Reset)
                }),
            ]
        });
        redraw(visual);
        (view, visual, seen, subscriptions)
    }
    fn redraw(visual: &mut VisualTestContext) {
        visual.update(|window, cx| window.draw(cx).clear(cx));
    }
    fn wheel_bounds(visual: &mut VisualTestContext) -> Bounds<Pixels> {
        visual.debug_bounds("mkit-colour-wheel").expect("the wheel's root is rendered")
    }
    /// A window position `x`, `y` radii right of and below the wheel's centre.
    fn on_wheel(bounds: Bounds<Pixels>, x: f32, y: f32) -> gpui_pre::Point<Pixels> {
        let radius = bounds.size.width / 2.;
        point(bounds.center().x + radius * x, bounds.center().y + radius * y)
    }
    fn value(wheel: &Entity<ColourWheel>, visual: &mut VisualTestContext) -> (f64, f64) {
        wheel.read_with(visual, |wheel, _| (wheel.hue(), wheel.saturation()))
    }
    /// Degrees between two hues, the short way round.
    fn hue_gap(a: f64, b: f64) -> f64 {
        let gap = (a - b).rem_euclid(360.0);
        gap.min(360.0 - gap)
    }
    fn click(visual: &mut VisualTestContext, at: gpui_pre::Point<Pixels>) {
        visual.simulate_click(at, Modifiers::default());
    }
    fn double_press(visual: &mut VisualTestContext, at: gpui_pre::Point<Pixels>) {
        visual.simulate_event(MouseDownEvent {
            position: at,
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count: 2,
            first_mouse: false,
        });
        visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    }
    fn is_focused(wheel: &Entity<ColourWheel>, visual: &mut VisualTestContext) -> bool {
        visual.update(|window, cx| wheel.read(cx).focus_handle(cx).is_focused(window))
    }
    fn focus_wheel(wheel: &Entity<ColourWheel>, visual: &mut VisualTestContext) {
        visual.update(|window, cx| {
            let focus = wheel.read(cx).focus_handle(cx);
            focus.focus(window, cx);
        });
    }

    #[gpui_pre::test]
    fn wheel_root_is_exactly_its_size_and_defaults_to_three_large_controls(
        cx: &mut TestAppContext,
    ) {
        let (_, visual, _, _subscriptions) = mount_wheel(cx, ColourWheel::new("Shadows", 0., 0.));
        let large = visual.update(|_, cx| cx.global::<Theme>().controls.large);
        assert_eq!(wheel_bounds(visual).size, gpui_pre::size(px(large * 3.0), px(large * 3.0)));
    }

    #[gpui_pre::test]
    fn wheel_press_sets_hue_from_the_angle_and_saturation_from_the_distance(
        cx: &mut TestAppContext,
    ) {
        let (wheel, visual, _, _subscriptions) =
            mount_wheel(cx, ColourWheel::new("Shadows", 300., 0.2).size(160.));
        let bounds = wheel_bounds(visual);
        assert_eq!(bounds.size, gpui_pre::size(px(160.), px(160.)));
        // Hue zero is at the top and increases clockwise.
        for (x, y, hue) in [(0., -0.5, 0.), (0.5, 0., 90.), (0., 0.5, 180.), (-0.5, 0., 270.)] {
            click(visual, on_wheel(bounds, x, y));
            let (got_hue, got_saturation) = value(&wheel, visual);
            assert!(hue_gap(got_hue, hue) < 1e-3, "press at {x}, {y}: hue {got_hue}");
            assert!((0.0..360.0).contains(&got_hue));
            assert!((got_saturation - 0.5).abs() < 1e-6, "half-way out is saturation 0.5");
        }
        click(visual, bounds.center());
        assert_eq!(value(&wheel, visual).1, 0.0, "the centre is saturation 0");
        click(visual, on_wheel(bounds, 0.6, 0.6));
        let (hue, saturation) = value(&wheel, visual);
        assert!(hue_gap(hue, 135.) < 1e-3);
        assert!((saturation - 0.6 * std::f64::consts::SQRT_2).abs() < 1e-6);
        // The rim is saturation 1 (the last pixel inside the root square).
        click(visual, point(bounds.right() - px(0.5), bounds.center().y));
        let (hue, saturation) = value(&wheel, visual);
        assert!(hue_gap(hue, 90.) < 1e-3);
        assert!(saturation > 0.99 && saturation <= 1.0);
    }

    #[gpui_pre::test]
    fn wheel_drag_is_bracketed_tracks_outside_the_disc_and_clamps_to_the_rim(
        cx: &mut TestAppContext,
    ) {
        let (wheel, visual, seen, _subscriptions) =
            mount_wheel(cx, ColourWheel::new("Shadows", 0., 0.).size(120.));
        let bounds = wheel_bounds(visual);
        // A press in a corner of the root square is outside the disc.
        click(visual, on_wheel(bounds, 0.9, 0.9));
        assert!(seen.borrow().is_empty());
        assert!(!wheel.read_with(visual, |wheel, _| wheel.dragging));

        let held = Some(MouseButton::Left);
        visual.simulate_mouse_down(
            on_wheel(bounds, 0.5, 0.),
            MouseButton::Left,
            Modifiers::default(),
        );
        assert!(wheel.read_with(visual, |wheel, _| wheel.dragging));
        assert!(is_focused(&wheel, visual), "a press focuses the wheel");
        visual.simulate_mouse_move(on_wheel(bounds, 0., 0.25), held, Modifiers::default());
        // Unchanged position: no event.
        visual.simulate_mouse_move(on_wheel(bounds, 0., 0.25), held, Modifiers::default());
        // Far outside the disc (and the root square): still tracking, clamped to the rim.
        visual.simulate_mouse_move(on_wheel(bounds, 0., 3.), held, Modifiers::default());
        visual.simulate_mouse_up(on_wheel(bounds, 0., 3.), MouseButton::Left, Modifiers::default());
        // After the release moves do nothing.
        visual.simulate_mouse_move(on_wheel(bounds, -0.5, 0.), None, Modifiers::default());

        let seen = seen.borrow();
        assert_eq!(seen.len(), 5, "{seen:?}");
        assert_eq!(seen[0], Seen::Drag(WheelDragPhase::Started), "Started comes first");
        let Seen::Changed(hue, saturation) = seen[1] else { panic!("{seen:?}") };
        assert!(hue_gap(hue, 90.) < 1e-3 && (saturation - 0.5).abs() < 1e-6);
        let Seen::Changed(hue, saturation) = seen[2] else { panic!("{seen:?}") };
        assert!(hue_gap(hue, 180.) < 1e-3 && (saturation - 0.25).abs() < 1e-6);
        let Seen::Changed(hue, saturation) = seen[3] else { panic!("{seen:?}") };
        assert!(hue_gap(hue, 180.) < 1e-3);
        assert_eq!(saturation, 1.0);
        assert_eq!(seen[4], Seen::Drag(WheelDragPhase::Ended));
        assert_eq!(value(&wheel, visual), (hue, 1.0), "uncontrolled: the wheel moved");
    }

    #[gpui_pre::test]
    fn wheel_move_with_no_button_held_ends_a_drag_whose_release_was_lost(cx: &mut TestAppContext) {
        let (wheel, visual, seen, _subscriptions) =
            mount_wheel(cx, ColourWheel::new("Shadows", 0., 0.).size(120.));
        let bounds = wheel_bounds(visual);
        visual.simulate_mouse_down(
            on_wheel(bounds, 0.5, 0.),
            MouseButton::Left,
            Modifiers::default(),
        );
        let before = value(&wheel, visual);
        visual.simulate_mouse_move(on_wheel(bounds, 0., 0.5), None, Modifiers::default());
        visual.simulate_mouse_move(on_wheel(bounds, -0.5, 0.), None, Modifiers::default());
        assert_eq!(value(&wheel, visual), before, "the lost-release move changes nothing");
        assert!(!wheel.read_with(visual, |wheel, _| wheel.dragging));
        let seen = seen.borrow();
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert_eq!(seen[0], Seen::Drag(WheelDragPhase::Started));
        assert!(matches!(seen[1], Seen::Changed(..)));
        assert_eq!(seen[2], Seen::Drag(WheelDragPhase::Ended));
    }

    #[gpui_pre::test]
    fn controlled_wheel_proposes_without_mutating_until_the_host_sets_the_value(
        cx: &mut TestAppContext,
    ) {
        let (wheel, visual, seen, _subscriptions) =
            mount_wheel(cx, ColourWheel::controlled("Shadows", 210., 0.35).size(120.));
        let bounds = wheel_bounds(visual);
        let held = Some(MouseButton::Left);
        visual.simulate_mouse_down(
            on_wheel(bounds, 0.5, 0.),
            MouseButton::Left,
            Modifiers::default(),
        );
        visual.simulate_mouse_move(on_wheel(bounds, 0., 0.5), held, Modifiers::default());
        visual.simulate_mouse_up(
            on_wheel(bounds, 0., 0.5),
            MouseButton::Left,
            Modifiers::default(),
        );
        assert_eq!(value(&wheel, visual), (210., 0.35), "a controlled wheel never moves itself");
        focus_wheel(&wheel, visual);
        visual.simulate_keystrokes("up right");
        assert_eq!(value(&wheel, visual), (210., 0.35));
        {
            let seen = seen.borrow();
            assert_eq!(seen.len(), 6, "{seen:?}");
            assert_eq!(seen[0], Seen::Drag(WheelDragPhase::Started));
            assert!(
                matches!(seen[1], Seen::Changed(hue, s) if hue_gap(hue, 90.) < 1e-3 && (s - 0.5).abs() < 1e-6)
            );
            assert!(
                matches!(seen[2], Seen::Changed(hue, s) if hue_gap(hue, 180.) < 1e-3 && (s - 0.5).abs() < 1e-6)
            );
            assert_eq!(seen[3], Seen::Drag(WheelDragPhase::Ended));
            assert_eq!(seen[4], Seen::Changed(211., 0.35));
            assert!(
                matches!(seen[5], Seen::Changed(hue, s) if hue == 210. && (s - 0.36).abs() < 1e-9)
            );
        }

        // The host accepts a value: `set_value` moves the wheel and emits nothing.
        let Seen::Changed(hue, saturation) = seen.borrow()[2] else { panic!() };
        seen.borrow_mut().clear();
        wheel.update(visual, |wheel, cx| wheel.set_value(hue, saturation, cx));
        assert_eq!(value(&wheel, visual), (hue, saturation));
        assert!(seen.borrow().is_empty(), "set_value emits nothing");
        // Pressing where the handle already is asks for nothing new.
        redraw(visual);
        click(visual, on_wheel(bounds, 0., 0.5));
        assert_eq!(
            *seen.borrow(),
            [Seen::Drag(WheelDragPhase::Started), Seen::Drag(WheelDragPhase::Ended)],
            "an unchanged value is not a proposal"
        );
        // Values are brought into range.
        wheel.update(visual, |wheel, cx| wheel.set_value(-30., 7., cx));
        assert_eq!(value(&wheel, visual), (330., 1.));
        wheel.update(visual, |wheel, cx| wheel.set_value(f64::NAN, f64::INFINITY, cx));
        assert_eq!(value(&wheel, visual), (0., 0.));
        wheel.update(visual, |wheel, cx| wheel.set_value(-1e-20, 0.5, cx));
        assert!(value(&wheel, visual).0 < 360.0, "hue never reads 360");
    }

    #[gpui_pre::test]
    fn wheel_keyboard_steps_hue_by_a_degree_and_saturation_by_a_percent(cx: &mut TestAppContext) {
        let (wheel, visual, seen, _subscriptions) =
            mount_wheel(cx, ColourWheel::new("Shadows", 359.5, 0.995));
        visual.simulate_keystrokes("up");
        assert!(seen.borrow().is_empty(), "keys need focus");
        focus_wheel(&wheel, visual);
        visual.simulate_keystrokes("up");
        assert_eq!(value(&wheel, visual), (0.5, 0.995), "hue wraps at 360");
        visual.simulate_keystrokes("down down");
        assert_eq!(value(&wheel, visual), (358.5, 0.995));
        visual.simulate_keystrokes("right");
        assert_eq!(value(&wheel, visual), (358.5, 1.0), "saturation stops at 1");
        visual.simulate_keystrokes("right");
        assert_eq!(seen.borrow().len(), 4, "a step that changes nothing emits nothing");
        visual.simulate_keystrokes("left");
        let (hue, saturation) = value(&wheel, visual);
        assert_eq!(hue, 358.5);
        assert!((saturation - 0.99).abs() < 1e-9);
        // The wheel has no lightness: those actions are not handled here.
        visual.simulate_keystrokes("shift-up shift-down");
        assert_eq!(value(&wheel, visual), (hue, saturation));
        let seen = seen.borrow();
        assert_eq!(seen.len(), 5, "{seen:?}");
        assert_eq!(seen[0], Seen::Changed(0.5, 0.995));
        assert_eq!(seen[4], Seen::Changed(hue, saturation), "the event carries the new value");
        assert!(seen.iter().all(|event| matches!(event, Seen::Changed(..))), "keys are not drags");
    }

    #[gpui_pre::test]
    fn wheel_double_click_emits_reset_without_a_drag(cx: &mut TestAppContext) {
        let (wheel, visual, seen, _subscriptions) =
            mount_wheel(cx, ColourWheel::new("Shadows", 210., 0.35).size(120.));
        let bounds = wheel_bounds(visual);
        double_press(visual, on_wheel(bounds, 0.5, 0.));
        assert_eq!(*seen.borrow(), [Seen::Reset], "no drag and no WheelChanged");
        assert_eq!(value(&wheel, visual), (0., 0.), "uncontrolled: back to the centre");
        assert!(!wheel.read_with(visual, |wheel, _| wheel.dragging));
        // A move after the double-click's release is not a drag.
        visual.simulate_mouse_move(
            on_wheel(bounds, 0., 0.5),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        assert_eq!(seen.borrow().len(), 1);
        // Already at the centre: still a reset for the host.
        double_press(visual, bounds.center());
        assert_eq!(*seen.borrow(), [Seen::Reset, Seen::Reset]);
    }

    #[gpui_pre::test]
    fn controlled_wheel_double_click_asks_for_a_reset_and_keeps_its_value(cx: &mut TestAppContext) {
        let (wheel, visual, seen, _subscriptions) =
            mount_wheel(cx, ColourWheel::controlled("Shadows", 210., 0.35).size(120.));
        let bounds = wheel_bounds(visual);
        double_press(visual, on_wheel(bounds, 0.5, 0.));
        assert_eq!(*seen.borrow(), [Seen::Reset]);
        assert_eq!(value(&wheel, visual), (210., 0.35));
    }

    #[gpui_pre::test]
    fn disabled_wheel_ignores_pointer_and_keys_and_leaves_the_tab_order(cx: &mut TestAppContext) {
        let (wheel, visual, seen, _subscriptions) =
            mount_wheel(cx, ColourWheel::new("Shadows", 210., 0.35).size(120.).disabled(true));
        let bounds = wheel_bounds(visual);
        assert_eq!(bounds.size, gpui_pre::size(px(120.), px(120.)));
        click(visual, on_wheel(bounds, 0.5, 0.));
        double_press(visual, on_wheel(bounds, 0.5, 0.));
        visual.simulate_mouse_down(
            on_wheel(bounds, 0., 0.5),
            MouseButton::Left,
            Modifiers::default(),
        );
        visual.simulate_mouse_move(
            on_wheel(bounds, 0., -0.5),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        visual.simulate_mouse_up(
            on_wheel(bounds, 0., -0.5),
            MouseButton::Left,
            Modifiers::default(),
        );
        assert!(!is_focused(&wheel, visual), "a press does not focus a disabled wheel");
        visual.update(|window, cx| window.focus_next(cx));
        assert!(!is_focused(&wheel, visual), "a disabled wheel is not a tab stop");
        // Even with the focus handle focused, keys do nothing.
        focus_wheel(&wheel, visual);
        visual.simulate_keystrokes("up down left right");
        assert!(seen.borrow().is_empty(), "{:?}", seen.borrow());
        assert_eq!(value(&wheel, visual), (210., 0.35));

        visual.update(|window, cx| window.blur(cx));
        wheel.update(visual, |wheel, cx| wheel.set_disabled(false, cx));
        redraw(visual);
        visual.update(|window, cx| window.focus_next(cx));
        assert!(is_focused(&wheel, visual), "an enabled wheel is a tab stop");
        visual.simulate_keystrokes("up");
        assert_eq!(value(&wheel, visual), (211., 0.35));

        // Disabling during a drag closes the bracket.
        seen.borrow_mut().clear();
        visual.simulate_mouse_down(
            on_wheel(bounds, 0.5, 0.),
            MouseButton::Left,
            Modifiers::default(),
        );
        wheel.update(visual, |wheel, cx| wheel.set_disabled(true, cx));
        visual.run_until_parked();
        let seen = seen.borrow();
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert_eq!(seen[0], Seen::Drag(WheelDragPhase::Started));
        assert_eq!(seen[2], Seen::Drag(WheelDragPhase::Ended));
    }

    struct CoveredWheel {
        wheel: Entity<ColourWheel>,
        covered: bool,
    }
    impl Render for CoveredWheel {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .size_full()
                .child(self.wheel.clone())
                .when(self.covered, |el| el.child(div().id("popup").absolute().inset_0().occlude()))
        }
    }

    #[gpui_pre::test]
    fn a_press_on_something_painted_over_the_wheel_does_not_move_it(cx: &mut TestAppContext) {
        cx.update(mkit_core::theme::set_shadcn_light_theme);
        let (host, visual) = cx.add_window_view(|_, cx| CoveredWheel {
            wheel: cx.new(|_| ColourWheel::new("Shadows", 210., 0.35).size(120.)),
            covered: true,
        });
        let wheel = host.read_with(visual, |host, _| host.wheel.clone());
        redraw(visual);
        let bounds = wheel_bounds(visual);
        click(visual, on_wheel(bounds, 0.5, 0.));
        assert_eq!(value(&wheel, visual), (210., 0.35), "the popup took the press");
        assert!(!wheel.read_with(visual, |wheel, _| wheel.dragging));
        host.update(visual, |host, cx| {
            host.covered = false;
            cx.notify();
        });
        redraw(visual);
        click(visual, on_wheel(bounds, 0.5, 0.));
        let (hue, saturation) = value(&wheel, visual);
        assert!(hue_gap(hue, 90.) < 1e-3 && (saturation - 0.5).abs() < 1e-6);
    }
}
