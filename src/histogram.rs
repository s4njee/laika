//! The interactive histogram and clipping overlays (L16).
//!
//! - The Develop histogram is mkit's `InteractiveHistogram`: five regions (Blacks, Shadows,
//!   Exposure, Highlights, Whites) highlight under the pointer and show their value; dragging
//!   one left or right edits that slider, a double-click resets it.
//! - Its two corner indicators light when shadows or highlights clip. Clicking one, or **J**
//!   for both, paints the clipped pixels in the loupe: blue where all channels are 0, red where
//!   any channel is 255. The marks are part of the develop output, so they follow every edit.
//! - With the pointer over the photo, the line under the histogram shows the RGB values there.

use gpui_pre::{AppContext, Context, Entity, IntoElement, Pixels, Point, Subscription, div, point, prelude::*, px};
use mkit::histogram::{
    Clip, ClippingToggled, DragPhase, Histogram as Chart, InteractiveHistogram, Region, RegionDragged, RegionNudged,
    RegionReset,
};

use crate::app::Laika;
use crate::imaging::{ClipOverlay, Histogram, Param};
use crate::ui::{palette, theme};

/// The tone regions of the histogram, darkest to brightest, as Lightroom divides it.
pub const REGIONS: [(Param, f32, f32); 5] = [
    (Param::Blacks, 0.0, 0.1),
    (Param::Shadows, 0.1, 0.3),
    (Param::Exposure, 0.3, 0.7),
    (Param::Highlights, 0.7, 0.9),
    (Param::Whites, 0.9, 1.0),
];

const RED: u32 = 0xef4444;
const GREEN: u32 = 0x22c55e;
const BLUE: u32 = 0x3b82f6;

fn region_param(id: &str) -> Option<Param> {
    REGIONS.iter().map(|r| r.0).find(|p| p.key() == id)
}

/// The channels as 0–1 values for the chart, with a light [1 2 1] blur so it reads like a
/// camera histogram rather than raw bins.
pub fn chart_values(histogram: &Histogram) -> [Vec<f32>; 3] {
    let max = histogram.r.iter().chain(&histogram.g).chain(&histogram.b).copied().max().unwrap_or(0).max(1) as f32;
    let smooth = |v: &Vec<u32>| -> Vec<f32> {
        let n = v.len();
        (0..n)
            .map(|i| {
                let at = |j: usize| v[j.min(n - 1)] as f32;
                (at(i.saturating_sub(1)) + 2.0 * at(i) + at(i + 1)) / 4.0 / max
            })
            .collect()
    };
    [smooth(&histogram.r), smooth(&histogram.g), smooth(&histogram.b)]
}

/// The value a region drag gives: `delta` is the travel as a fraction of the histogram's
/// width. A full width is four stops of Exposure, or the whole range of the other sliders.
pub fn drag_value(param: Param, start: f32, delta: f32) -> f32 {
    let (min, max, _) = param.range();
    let value = if param == Param::Exposure {
        ((start + delta * 4.0) * 20.0).round() / 20.0
    } else {
        (start + delta * 200.0).round()
    };
    value.clamp(min as f32, max as f32)
}

/// The Library's read-only histogram: the same overlay plot, without regions.
pub fn static_histogram(histogram: &Histogram, height: f32, cx: &gpui_pre::App) -> impl IntoElement + use<> {
    let p = palette(cx);
    let t = theme(cx);
    let [r, g, b] = chart_values(histogram);
    div().rounded(px(t.radii.small)).overflow_hidden().bg(p.background).child(
        Chart::new("Histogram", "Red, green and blue distributions of the selected photo")
            .rgb(r, g, b)
            .overlay(true)
            .bare(true)
            .channel_colors(gpui_pre::rgb(RED), gpui_pre::rgb(GREEN), gpui_pre::rgb(BLUE))
            .height(height),
    )
}

pub(crate) fn clipping_help(cx: &gpui_pre::App) -> [String; 2] {
    let binding = crate::shortcuts::Command::ToggleClipping.label(cx);
    [
        crate::develop_help::text("Shadow clipping", "Mark areas with no shadow detail.", &binding),
        crate::develop_help::text("Highlight clipping", "Mark clipped bright channels.", binding),
    ]
}

pub fn new_view(cx: &mut Context<Laika>) -> (Entity<InteractiveHistogram>, Vec<Subscription>) {
    let view = cx.new(|cx| {
        let mut histogram = InteractiveHistogram::new("Histogram")
            .height(76.0)
            .channel_colors(gpui_pre::rgb(RED), gpui_pre::rgb(GREEN), gpui_pre::rgb(BLUE))
            // Lightroom's overlay colours: blue for crushed shadows, red for blown highlights.
            .clip_colors(gpui_pre::rgb(BLUE), gpui_pre::rgb(RED));
        if crate::develop_help::SUPPORTED {
            let [shadows, highlights] = clipping_help(cx);
            histogram = histogram.clip_tooltips(shadows, highlights);
        }
        histogram
    });
    let subscriptions = vec![
        cx.subscribe(&view, |this, _, e: &RegionDragged, cx| this.histogram_dragged(e, cx)),
        cx.subscribe(&view, |this, _, e: &RegionNudged, cx| {
            let Some(param) = region_param(&e.id) else { return };
            let step = if param == Param::Exposure { 0.05 } else { 1.0 };
            let value = this.photo().settings.get(param) + e.steps as f32 * step;
            this.edit(cx, |photo| photo.set_param(param, value));
        }),
        cx.subscribe(&view, |this, _, e: &RegionReset, cx| {
            if let Some(param) = region_param(&e.0) {
                this.histogram_drag = None;
                this.edit(cx, |photo| photo.set_param(param, 0.0));
            }
        }),
        cx.subscribe(&view, |this, _, e: &ClippingToggled, cx| {
            let mut overlay = this.clip_overlay;
            match e.0 {
                Clip::Shadows => overlay.shadows = !overlay.shadows,
                Clip::Highlights => overlay.highlights = !overlay.highlights,
            }
            this.set_clip_overlay(overlay, cx);
        }),
    ];
    (view, subscriptions)
}

impl Laika {
    /// Bring the histogram view in line with the photo. Called every frame; the view ignores
    /// what hasn't changed.
    pub fn sync_histogram(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        let histogram = &self.preview.histogram;
        let [r, g, b] = chart_values(histogram);
        let extended = self.loupe.range.get().is_hdr();
        let white = if extended { crate::imaging::hdr::WHITE_POSITION } else { 1.0 };
        let clipped = (histogram.clipped_shadows, histogram.clipped_highlights);
        let photo = self.photo();
        let regions: Vec<Region> = REGIONS
            .iter()
            .map(|&(param, start, end)| {
                let end = if extended && param == Param::Whites { 1.0 } else { end * white };
                let region = Region::new(param.key(), param.label(), start * white, end)
                    .value_text(photo.format(param, photo.settings.get(param)));
                if crate::develop_help::SUPPORTED {
                    let description = match param {
                        Param::Blacks => "Adjust the darkest tones.",
                        Param::Shadows => "Adjust detail in the shadows.",
                        Param::Exposure => "Adjust the overall brightness.",
                        Param::Highlights => "Adjust the bright details.",
                        _ => "Adjust the brightest tones.",
                    };
                    region.tooltip(crate::develop_help::text(param.label(), description,
                        "Drag left or right · ↑ / ↓ to adjust · Double-click or R to reset"))
                } else { region }
            })
            .collect();
        let summary = match clipped {
            (false, false) => "Red, green and blue distributions; nothing is clipped",
            (true, false) => "Red, green and blue distributions; shadows are clipped",
            (false, true) => "Red, green and blue distributions; highlights are clipped",
            (true, true) => "Red, green and blue distributions; shadows and highlights are clipped",
        };
        let caption = (!extended).then_some(self.pixel_readout).flatten().map(|[r, g, b]| {
            let percent = |v: u8| v as f32 / 255.0 * 100.0;
            format!("R {:.1}  G {:.1}  B {:.1} %", percent(r), percent(g), percent(b))
        });
        let overlay = self.clip_overlay;
        self.histogram_view.update(cx, |view, cx| {
            view.set_rgb(r, g, b, cx);
            view.set_regions(regions, cx);
            view.set_summary(summary, cx);
            view.set_clipping(clipped.0, clipped.1, cx);
            view.set_clipping_shown(overlay.shadows, overlay.highlights, cx);
            let rgb = |[r, g, b]: [u8; 3]| gpui_pre::rgb(u32::from_be_bytes([0, r, g, b]));
            view.set_clip_colors(rgb(overlay.shadow_color), rgb(overlay.highlight_color), cx);
            view.set_caption(caption, cx);
        });
    }

    /// A drag on a histogram region edits its slider, as one history step.
    pub(crate) fn histogram_dragged(&mut self, e: &RegionDragged, cx: &mut Context<Self>) {
        let Some(param) = region_param(&e.id) else { return };
        if e.phase == DragPhase::Started {
            self.histogram_drag = Some((param, self.photo().settings.get(param)));
            return;
        }
        let Some((dragged, start)) = self.histogram_drag.filter(|(p, _)| *p == param) else { return };
        let value = drag_value(dragged, start, e.delta);
        if self.photo().settings.get(dragged) != value {
            self.photo_mut().set_param(dragged, value);
            self.sync_controls(cx);
            self.request_develop(cx);
        }
        if e.phase == DragPhase::Ended {
            self.histogram_drag = None;
            self.save_now(cx);
        }
        cx.notify();
    }

    /// Show or hide the clipping marks in the loupe.
    pub fn set_clip_overlay(&mut self, overlay: ClipOverlay, cx: &mut Context<Self>) {
        if self.clip_overlay != overlay {
            self.clip_overlay = overlay;
            self.request_develop(cx);
            cx.notify();
        }
    }

    /// J: both clipping overlays on, or both off if either is showing.
    pub fn toggle_clipping(&mut self, cx: &mut Context<Self>) {
        let on = !self.clip_overlay.any();
        self.set_clip_overlay(ClipOverlay { shadows: on, highlights: on, ..self.clip_overlay }, cx);
    }

    /// The pointer moved over the loupe (a window position), or left it: read the pixel there.
    pub fn loupe_hover(&mut self, position: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let pixel = position.and_then(|position| self.pixel_at(position, cx));
        if pixel != self.pixel_readout {
            self.pixel_readout = pixel;
            cx.notify();
        }
    }

    /// The pixel of the loupe's image under a window position: its x and y, and the image's
    /// width and height.
    pub(crate) fn loupe_pixel(&self, position: Point<Pixels>, cx: &gpui_pre::App) -> Option<(usize, usize, usize, usize)> {
        if self.loupe.show_before.get() || self.crop_tool.is_some() {
            return None;
        }
        let bounds = self.loupe.bounds.get()?;
        let transform = self.loupe.live_transform(bounds.size).unwrap_or_else(|| self.viewport.read(cx).transform());
        let (bounds, transform) = if let Some(layout) = self.loupe.comparison.get() {
            let after = layout.panes(bounds)[1];
            if !after.contains(&position) {
                return None;
            }
            (after, layout.pane_transform(bounds, after, transform))
        } else {
            (bounds, transform)
        };
        let local = point(f32::from(position.x - bounds.origin.x), f32::from(position.y - bounds.origin.y));
        let world = transform.screen_to_world(local);
        let size = self.loupe.image.borrow().as_ref()?.size(0);
        let (w, h) = (i32::from(size.width), i32::from(size.height));
        let (x, y) = (world.x.floor() as i32, world.y.floor() as i32);
        (x >= 0 && y >= 0 && x < w && y < h).then_some((x as usize, y as usize, w as usize, h as usize))
    }

    /// The developed RGB under a window position, from the preview (without clipping marks).
    fn pixel_at(&self, position: Point<Pixels>, cx: &gpui_pre::App) -> Option<[u8; 3]> {
        let (x, y, w, h) = self.loupe_pixel(position, cx)?;
        let image = self.loupe.image.borrow().clone()?;
        let at = (y * w + x) * 4;
        // The marks replace pixels in the image on show; the values come from before them.
        let clean = self.preview.clean.as_deref().filter(|bytes| bytes.len() == w * h * 4);
        let bytes = match clean {
            Some(bytes) => bytes.as_slice(),
            None => image.as_bytes(0)?,
        };
        let bgra = bytes.get(at..at + 4)?;
        Some([bgra[2], bgra[1], bgra[0]])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_drags_map_to_slider_values() {
        // A tenth of the width is 20 units, or 0.4 of a stop, from where the drag started.
        assert_eq!(drag_value(Param::Highlights, 10.0, -0.1), -10.0);
        assert_eq!(drag_value(Param::Highlights, 10.0, 0.004), 11.0);
        assert!((drag_value(Param::Exposure, 0.35, 0.1) - 0.75).abs() < 1e-5);
        // Steps of a twentieth of a stop, and the sliders' ends hold.
        assert!((drag_value(Param::Exposure, 0.0, 0.03) - 0.10).abs() < 1e-5);
        assert_eq!(drag_value(Param::Whites, 90.0, 0.5), 100.0);
        assert_eq!(drag_value(Param::Exposure, 0.0, -3.0), -5.0);
        // Every region is a slider, and together they cover the axis.
        assert_eq!(REGIONS.first().unwrap().1, 0.0);
        assert_eq!(REGIONS.last().unwrap().2, 1.0);
        assert!(REGIONS.windows(2).all(|w| w[0].2 == w[1].1));
        assert!(REGIONS.iter().all(|r| region_param(r.0.key()) == Some(r.0)));
    }

    #[test]
    fn chart_values_are_smoothed_and_normalised() {
        let mut histogram = Histogram::empty();
        histogram.r[10] = 400;
        histogram.g[0] = 800;
        let [r, g, b] = chart_values(&histogram);
        assert_eq!((r.len(), g.len(), b.len()), (64, 64, 64));
        assert_eq!((r[9], r[10], r[11], r[12]), (0.125, 0.25, 0.125, 0.0));
        assert_eq!(g[0], 0.75);
        assert!(b.iter().all(|v| *v == 0.0));
    }
}
