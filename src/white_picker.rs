//! The white balance picker (W) and Auto white balance (L23).
//!
//! While the picker is on, the loupe's viewport reports the pointer instead of panning with it.
//! Under the pointer the photo's own light is averaged over a 3 × 3 or 5 × 5 block of the
//! pixels on show, and the white balance that would make it grey is worked out: a small loupe
//! beside the pointer shows the pixels, the block and the Temp and Tint a click would set, and
//! the Navigator shows the photo as it would become. A click sets them as one history step;
//! Escape (or W, or Done) puts the tool away without touching the photo.

use crate::develop_help::{ControlHelp, ACTIVATE};
use std::sync::Arc;

use gpui_pre::{
    App, Bounds, Context, Div, Entity, Hsla, Point, Subscription, TextAlign, TextRun, Window, div, fill, font,
    point, prelude::*, px, quad, size,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::checkbox::{self, Checkbox};
use mkit::segmented_control::{self, Item as Segment, SegmentedControl};
use mkit::viewport::{OverlayFrame, PointerInput, PointerPhase};

use crate::app::{Module, Preview, Laika};
use crate::history::HoverSource;
use crate::imaging::white::{self, Pick};
use crate::imaging::{Param, Prepared};
use crate::ui::{self, MONO, palette, rgba, theme};

/// The loupe beside the pointer: this many of the photo's pixels a side, each drawn this large.
const GRID: usize = 11;
const CELL: f32 = 12.0;
/// The sides the sampled block can have.
const SIZES: [usize; 2] = [3, 5];

/// What is under the pointer, for the loupe painted over the photo.
#[derive(Clone, Debug, PartialEq)]
pub struct Readout {
    /// The pointer, in logical pixels from the viewport canvas's corner.
    pub local: Point<f32>,
    /// The pixel of the photo on show that the pointer is on.
    pub at: (usize, usize),
    /// The pixels around it as they are on show, row by row; `None` off the photo's edge.
    pub cells: Vec<Option<[u8; 3]>>,
    /// The side of the sampled block.
    pub size: usize,
    /// The block's average colour on show, in percent.
    pub shown: [f32; 3],
    /// What a click would do.
    pub pick: Pick,
    /// The Temp and Tint a click would set, as the sliders would read.
    pub text: String,
}

pub struct WhitePicker {
    pub on: bool,
    /// The side of the sampled block: 3 or 5.
    pub size: usize,
    /// A click puts the tool away.
    pub auto_dismiss: bool,
    /// Where the pointer last was over the photo.
    pointer: Option<Point<f32>>,
    pub size_control: Entity<SegmentedControl>,
    pub dismiss: Entity<Checkbox>,
}

pub fn new_picker(cx: &mut Context<Laika>) -> (WhitePicker, Vec<Subscription>) {
    let size_control = cx.new(|_| {
        SegmentedControl::controlled(
            "Sample size",
            SIZES.iter().map(|n| {
                let label = format!("{n} × {n}");
                crate::develop_help::segment(Segment::new(n.to_string(), label.clone()), &label, "Average this square of pixels when sampling white balance.")
            }).collect(),
            Some("5".into()),
        )
    });
    let dismiss = cx.new(|_| Checkbox::controlled("Auto dismiss", true));
    let subscriptions = vec![
        cx.subscribe(&size_control, |this, _, e: &segmented_control::ValueChanged, cx| {
            if let Some(size) = e.0.as_deref().and_then(|v| v.parse().ok()).filter(|n| SIZES.contains(n)) {
                this.picker.size = size;
                this.read_picker(cx);
                cx.notify();
            }
        }),
        cx.subscribe(&dismiss, |this, _, e: &checkbox::ChangeRequested, cx| {
            this.picker.auto_dismiss = e.0;
            cx.notify();
        }),
    ];
    (WhitePicker { on: false, size: 5, auto_dismiss: true, pointer: None, size_control, dismiss }, subscriptions)
}

impl Laika {
    /// W: take the picker out, or put it away.
    pub fn toggle_white_picker(&mut self, cx: &mut Context<Self>) {
        self.close_annotate(cx);
        if !self.has_photos() || self.photo().exif.video.is_some() {
            return;
        }
        if self.picker.on {
            return self.close_white_picker(cx);
        }
        self.set_module(Module::Develop, cx);
        self.close_retouch(cx);
        // One tool on the photo at a time, and the picker reads the photo as it is edited.
        if self.crop_tool.is_some() {
            self.close_crop_tool(true, cx);
        }
        self.cancel_film_picker(cx);
        self.target = None;
        self.curve.drag = None;
        self.mixer.drag = None;
        self.lens_panel.guided = false;
        if self.before {
            self.toggle_before(cx);
        }
        self.picker.on = true;
        self.picker.pointer = None;
        // Temp and Tint are in Basic: show what a click does.
        self.show_adjustment(crate::workspace::Section::Basic, cx);
        cx.notify();
    }

    /// Put the picker away. The photo is as the last click (if any) left it.
    pub fn close_white_picker(&mut self, cx: &mut Context<Self>) {
        if !self.picker.on {
            return;
        }
        self.picker.on = false;
        self.clear_picker_readout(cx);
        cx.notify();
    }

    fn clear_picker_readout(&mut self, cx: &mut Context<Self>) {
        self.picker.pointer = None;
        if self.loupe.picker.borrow_mut().take().is_some() {
            self.viewport.update(cx, |_, cx| cx.notify());
        }
        self.unhover(Some(HoverSource::WhiteBalance), cx);
    }

    /// Each frame: another tool, the Before view or leaving Develop puts the picker away, and
    /// the viewport reports the pointer exactly while the picker is on.
    pub fn sync_picker(&mut self, cx: &mut Context<Self>) {
        let blocked = !self.has_photos()
            || self.module != Module::Develop
            || self.crop_tool.is_some()
            || self.target.is_some()
            || self.lens_panel.guided
            || self.loupe.show_before.get();
        if self.picker.on && blocked {
            self.picker.on = false;
            self.clear_picker_readout(cx);
        }
        // The masking tool reads the pointer on the photo the same way.
        let on = self.picker.on || self.masking.on || self.retouch.mode().is_some() || self.annotate_panel.is_some();
        if self.loupe.bounds.get().is_some() && self.viewport.read(cx).reports_pointer() != on {
            self.viewport.update(cx, |viewport, cx| viewport.set_pointer_events(on, cx));
        }
        let size = self.picker.size.to_string();
        if self.picker.size_control.read(cx).value() != Some(size.as_str()) {
            self.picker.size_control.update(cx, |control, cx| control.set_value(Some(size), cx));
        }
        let dismiss = self.picker.auto_dismiss;
        if self.picker.dismiss.read(cx).is_checked() != dismiss {
            self.picker.dismiss.update(cx, |check, cx| check.set_checked(dismiss, cx));
        }
    }

    /// The viewport says where the pointer is.
    pub(crate) fn picker_pointer(&mut self, e: &PointerInput, cx: &mut Context<Self>) {
        if !self.picker.on {
            return;
        }
        match e.phase {
            PointerPhase::Moved | PointerPhase::Dragged => {
                self.picker.pointer = Some(e.local);
                self.read_picker(cx);
            }
            PointerPhase::Pressed => {
                self.picker.pointer = Some(e.local);
                self.read_picker(cx);
                self.pick_white_balance(cx);
            }
            PointerPhase::Released => {}
            PointerPhase::Left => self.clear_picker_readout(cx),
        }
    }

    /// The develop preview of the selected photo, when it is the one on show.
    fn picker_source(&self) -> Option<Arc<Prepared>> {
        match &self.preview {
            Preview { photo: Some(id), prepared: Some(prepared), .. } if *id == self.selected => Some(prepared.clone()),
            _ => None,
        }
    }

    /// Work out what is under the pointer, for the loupe and the Navigator.
    pub(crate) fn read_picker(&mut self, cx: &mut Context<Self>) {
        if !self.picker.on {
            return;
        }
        let readout = self.picker.pointer.and_then(|local| self.picker_readout(local, cx));
        match &readout {
            // The Navigator shows the photo as a click would leave it.
            Some(Readout { pick: Pick::White { temp, tint }, .. }) => {
                let mut settings = self.photo().settings;
                settings.set(Param::Temp, *temp);
                settings.set(Param::Tint, *tint);
                self.hover(HoverSource::WhiteBalance, settings, cx);
            }
            _ => self.unhover(Some(HoverSource::WhiteBalance), cx),
        }
        if *self.loupe.picker.borrow() != readout {
            *self.loupe.picker.borrow_mut() = readout;
            self.viewport.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    fn picker_readout(&self, local: Point<f32>, cx: &App) -> Option<Readout> {
        let bounds = self.loupe.bounds.get()?;
        let position = point(bounds.origin.x + px(local.x), bounds.origin.y + px(local.y));
        let (x, y, w, h) = self.loupe_pixel(position, cx)?;
        let prepared = self.picker_source()?;
        let photo = self.photo();
        let settings = self.view_settings(photo.settings);
        // While a new develop is on its way the image on show may be of another shape.
        let (ow, oh) = settings.orientation.size(prepared.width(), prepared.height());
        if settings.crop.output_size(ow, oh) != (w as u32, h as u32) {
            return None;
        }
        let image = self.loupe.image.borrow().clone()?;
        // Clipping marks replace pixels in the image on show; read from before them.
        let clean = self.preview.clean.as_deref().filter(|bytes| bytes.len() == w * h * 4);
        let bytes = match clean {
            Some(bytes) => bytes.as_slice(),
            None => image.as_bytes(0)?,
        };
        let pixel = |x: i64, y: i64| {
            (x >= 0 && y >= 0 && x < w as i64 && y < h as i64).then(|| {
                let at = (y as usize * w + x as usize) * 4;
                [bytes[at + 2], bytes[at + 1], bytes[at]]
            })
        };
        let half = (GRID / 2) as i64;
        let cells: Vec<_> = (-half..=half)
            .flat_map(|dy| (-half..=half).map(move |dx| (dx, dy)))
            .map(|(dx, dy)| pixel(x as i64 + dx, y as i64 + dy))
            .collect();
        let size = self.picker.size;
        let reach = (size / 2) as i64;
        let (mut sum, mut count) = ([0.0f32; 3], 0.0f32);
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                if let Some(rgb) = pixel(x as i64 + dx, y as i64 + dy) {
                    for c in 0..3 {
                        sum[c] += rgb[c] as f32;
                    }
                    count += 1.0;
                }
            }
        }
        let shown = sum.map(|c| c / count.max(1.0) / 255.0 * 100.0);
        let light = white::sample(&prepared, &settings, (x, y), size)?;
        let as_shot = prepared.source.as_shot.or(photo.as_shot);
        let pick = white::pick(&settings, as_shot.unwrap_or(photo.white()), light);
        let text = match pick {
            Pick::White { temp, tint } => {
                let (temp, tint) = (Param::Temp.format_for(temp, as_shot), Param::Tint.format_for(tint, as_shot));
                if as_shot.is_some() { format!("{temp}  Tint {tint}") } else { format!("Temp {temp}  Tint {tint}") }
            }
            Pick::TooBright => "Too bright to read".into(),
            Pick::TooDark => "Too dark to read".into(),
        };
        Some(Readout { local, at: (x, y), cells, size, shown, pick, text })
    }

    /// A click with the picker: set the white balance read under the pointer, as one history step.
    fn pick_white_balance(&mut self, cx: &mut Context<Self>) {
        let Some(readout) = self.loupe.picker.borrow().clone() else { return };
        match readout.pick {
            Pick::White { temp, tint } => {
                let settings = self.photo().settings;
                if (settings.get(Param::Temp), settings.get(Param::Tint)) != (temp, tint) {
                    let text = readout.text.replace("  ", ", ");
                    self.edit(cx, |photo| {
                        photo.settings.set(Param::Temp, temp);
                        photo.settings.set(Param::Tint, tint);
                        let key = format!("white-pick-{}", photo.history.len());
                        photo.record(key, "White balance", text);
                    });
                }
                if self.picker.auto_dismiss {
                    self.close_white_picker(cx);
                }
            }
            Pick::TooBright => self.show_notice("That spot is too bright to read a colour from: pick a grey that isn't blown out", cx),
            Pick::TooDark => self.show_notice("That spot is too dark to read a colour from", cx),
        }
    }

    /// ⇧⌘U, or Auto in the White balance menu: read the white balance from the whole photo.
    pub fn auto_white_balance(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        let prepared = match self.picker_source() {
            Some(prepared) => prepared,
            None => match self.thumbs.get(&self.selected) {
                Some(thumb) => Arc::new(Prepared::new(thumb.source.clone())),
                None => return,
            },
        };
        let photo = self.photo();
        let white = prepared.source.as_shot.unwrap_or(photo.white());
        let Some((temp, tint)) = white::auto(&prepared, &photo.settings, white) else {
            // The menu went to Auto; it shows what the photo has again.
            self.sync_controls(cx);
            return self.show_notice("Nothing in this photo to read white balance from", cx);
        };
        self.edit(cx, |photo| {
            photo.settings.set(Param::Temp, temp);
            photo.settings.set(Param::Tint, tint);
            let key = format!("white-auto-{}", photo.history.len());
            photo.record(key, "White balance", "Auto");
        });
    }

    /// The picker's options, in the toolbar under the photo while it is on.
    pub fn render_picker_bar(&mut self, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        div()
            .flex()
            .items_center()
            .gap(px(t.spacing.medium))
            .debug_selector(|| "white-picker-bar".into())
            .child(div().text_color(p.text_muted).child("White balance picker"))
            .child(div().debug_selector(|| "white-picker-size".into()).child(self.picker.size_control.clone().help("tip-picker-size", "Picker size", "Change the area averaged around the sampled pixel.", "← / → to choose")))
            .child(div().debug_selector(|| "white-picker-dismiss".into()).child(self.picker.dismiss.clone().help("tip-auto-dismiss", "Auto dismiss", "Close the white balance picker after sampling a color.", ACTIVATE)))
            .child(
                div().debug_selector(|| "white-picker-done".into()).child(
                    Button::new("Done")
                        .id(ui::id("white-picker-done"))
                        .variant(ButtonVariant::Secondary)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, _, cx| this.close_white_picker(cx)))
                        .help("white-picker-done-help", "Done picking", "Close the white balance picker and keep the sampled balance.", "Escape"),
                ),
            )
    }
}

/// Paint the picker's loupe beside the pointer: the pixels around it, the sampled block
/// outlined, the colour there and what a click would set. It runs in the viewport's overlay
/// layer, over the photo.
pub fn paint_readout(readout: &Readout, frame: &OverlayFrame, window: &mut Window, cx: &mut App) {
    let p = palette(cx);
    let t = theme(cx);
    const PAD: f32 = 6.0;
    const GAP: f32 = 18.0;
    let grid = GRID as f32 * CELL;
    let line = t.typography.caption + 4.0;
    let (width, height) = (grid + 2.0 * PAD, PAD + grid + 4.0 + 2.0 * line + PAD);
    let (vw, vh) = (f32::from(frame.bounds.size.width), f32::from(frame.bounds.size.height));
    // Below and to the right of the pointer, or on the other side where there's no room.
    let left = if readout.local.x + GAP + width <= vw { readout.local.x + GAP } else { readout.local.x - GAP - width };
    let top = if readout.local.y + GAP + height <= vh { readout.local.y + GAP } else { readout.local.y - GAP - height };
    let origin = point(frame.bounds.origin.x + px(left), frame.bounds.origin.y + px(top));
    let panel = Bounds::new(origin, size(px(width), px(height)));
    window.paint_quad(quad(panel, px(t.radii.medium), rgba(0x0a0a0a, 0.9), px(1.0), p.border, Default::default()));

    let corner = point(origin.x + px(PAD), origin.y + px(PAD));
    let cell = |column: f32, row: f32, columns: f32, rows: f32| {
        Bounds::new(point(corner.x + px(column * CELL), corner.y + px(row * CELL)), size(px(columns * CELL), px(rows * CELL)))
    };
    for (i, rgb) in readout.cells.iter().enumerate() {
        let (column, row) = ((i % GRID) as f32, (i / GRID) as f32);
        let colour: Hsla = match rgb {
            Some([r, g, b]) => gpui_pre::Rgba { r: *r as f32 / 255.0, g: *g as f32 / 255.0, b: *b as f32 / 255.0, a: 1.0 }.into(),
            None => rgba(0x000000, 0.0),
        };
        window.paint_quad(fill(cell(column, row, 1.0, 1.0), colour));
    }
    // The sampled block: a light line with a dark one around it, to show on any photo.
    let first = (GRID / 2 - readout.size / 2) as f32;
    let block = cell(first, first, readout.size as f32, readout.size as f32);
    let clear = rgba(0x000000, 0.0);
    window.paint_quad(quad(block.dilate(px(1.0)), px(0.0), clear, px(1.0), rgba(0x000000, 0.8), Default::default()));
    window.paint_quad(quad(block, px(0.0), clear, px(1.0), rgba(0xffffff, 0.95), Default::default()));

    let mut text = |text: String, row: f32, colour: Hsla| {
        let run = TextRun { len: text.len(), font: font(MONO), color: colour, background_color: None, underline: None, strikethrough: None };
        let shaped = window.text_system().shape_line(text.into(), px(t.typography.caption), &[run], None);
        let at = point(corner.x, corner.y + px(grid + 4.0 + row * line));
        let _ = shaped.paint(at, px(line), TextAlign::Left, None, window, cx);
    };
    let [r, g, b] = readout.shown;
    text(format!("R {r:.1} G {g:.1} B {b:.1}"), 0.0, p.text_muted.into());
    text(readout.text.clone(), 1.0, p.text.into());
}
