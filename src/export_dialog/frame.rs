use gpui_pre::{Context, Entity, IntoElement, Subscription, div, prelude::*, px};
use mkit::form_layout::{FormLayout, FormRow};
use mkit::scrubbable_number_field::{self as number_field, ScrubbableNumberField};
use mkit::select::{self as select_field, Select};
use mkit::text_field::{self as text_field, TextField};

use super::{ExportPanel, number, select, text};
use crate::imaging::annotation::{
    Ink,
    frame::{Colour, Framing, MAX_TRIM, Ratio, Trim},
};
use crate::ui::{self, theme};

const FILLS: &[(&str, &str)] = &[("solid", "Solid colour"), ("blur", "Blurred photo")];

pub(super) struct Controls {
    ratio: Entity<Select>,
    fill: Entity<Select>,
    padding_colour: Entity<TextField>,
    border: TrimControls,
    mat: TrimControls,
}

struct TrimControls {
    width: Entity<ScrubbableNumberField>,
    colour: Entity<TextField>,
}

fn hex(Colour([r, g, b]): Colour) -> String {
    Ink([r, g, b, 255]).hex()
}

fn read_colour(field: &Entity<TextField>, cx: &gpui_pre::App) -> Option<Colour> {
    let Ink([r, g, b, 255]) = Ink::parse(field.read(cx).text().as_ref())? else {
        return None;
    };
    Some(Colour([r, g, b]))
}

impl TrimControls {
    fn new(label: &str, trim: Trim, cx: &mut Context<ExportPanel>) -> Self {
        Self {
            width: number(
                label,
                f64::from(trim.width),
                0.0,
                f64::from(MAX_TRIM),
                1.0,
                cx,
            ),
            colour: text("Hex colour", &hex(trim.colour), cx),
        }
    }

    fn read(&self, cx: &gpui_pre::App) -> (Trim, bool) {
        let width = self.width.read(cx).value().round() as u16;
        let colour = read_colour(&self.colour, cx);
        (
            Trim {
                width,
                colour: colour.unwrap_or_default(),
            },
            width == 0 || colour.is_some(),
        )
    }

    fn load(&self, trim: Trim, cx: &mut Context<ExportPanel>) {
        self.width
            .update(cx, |field, cx| field.set_value(f64::from(trim.width), cx));
        self.colour
            .update(cx, |field, cx| field.set_value(hex(trim.colour), cx));
    }

    fn row(&self, label: &str, cx: &gpui_pre::App) -> FormRow {
        let width = div().w(px(90.0)).child(self.width.clone());
        let colour = div().w(px(110.0)).child(self.colour.clone());
        FormRow::new(
            label,
            div()
                .flex()
                .items_center()
                .gap(px(theme(cx).spacing.small))
                .child(width)
                .child("px")
                .children((self.width.read(cx).value() > 0.0).then_some(colour)),
        )
    }
}

impl Controls {
    pub(super) fn new(framing: Framing, cx: &mut Context<ExportPanel>) -> Self {
        Self {
            ratio: select("Canvas ratio", Ratio::OPTIONS, framing.ratio.id(), cx),
            fill: select(
                "Padding fill",
                FILLS,
                if framing.blur { "blur" } else { "solid" },
                cx,
            ),
            padding_colour: text("Hex colour", &hex(framing.padding_colour), cx),
            border: TrimControls::new("Border width", framing.border, cx),
            mat: TrimControls::new("Inner mat width", framing.mat, cx),
        }
    }

    pub(super) fn subscribe(&self, subs: &mut Vec<Subscription>, cx: &mut Context<ExportPanel>) {
        for field in [&self.ratio, &self.fill] {
            subs.push(
                cx.subscribe(field, |panel, _, _: &select_field::ValueChanged, cx| {
                    panel.changed(cx)
                }),
            );
        }
        for field in [&self.padding_colour, &self.border.colour, &self.mat.colour] {
            subs.push(
                cx.subscribe(field, |panel, _, _: &text_field::InputChanged, cx| {
                    panel.changed(cx)
                }),
            );
        }
        for field in [&self.border.width, &self.mat.width] {
            subs.push(
                cx.subscribe(field, |panel, _, _: &number_field::ValueChanged, cx| {
                    panel.changed(cx)
                }),
            );
        }
    }

    pub(super) fn read(&self, cx: &gpui_pre::App) -> (Framing, Option<&'static str>) {
        let ratio = Ratio::from_id(self.ratio.read(cx).value().unwrap_or_default());
        let blur = self.fill.read(cx).value() == Some("blur");
        let padding = read_colour(&self.padding_colour, cx);
        let (border, border_valid) = self.border.read(cx);
        let (mat, mat_valid) = self.mat.read(cx);
        let problem = if !border_valid {
            Some("Enter an opaque hex colour for the border.")
        } else if !mat_valid {
            Some("Enter an opaque hex colour for the inner mat.")
        } else if ratio != Ratio::Photo && !blur && padding.is_none() {
            Some("Enter an opaque hex colour for the padding.")
        } else {
            None
        };
        (
            Framing {
                ratio,
                blur,
                padding_colour: padding.unwrap_or_default(),
                border,
                mat,
            },
            problem,
        )
    }

    pub(super) fn load(&self, framing: Framing, cx: &mut Context<ExportPanel>) {
        self.ratio.update(cx, |field, cx| {
            field.set_value(Some(framing.ratio.id().into()), cx)
        });
        self.fill.update(cx, |field, cx| {
            field.set_value(Some(if framing.blur { "blur" } else { "solid" }.into()), cx)
        });
        self.padding_colour.update(cx, |field, cx| {
            field.set_value(hex(framing.padding_colour), cx)
        });
        self.border.load(framing.border, cx);
        self.mat.load(framing.mat, cx);
    }

    pub(super) fn form(&self, framing: Framing, cx: &gpui_pre::App) -> FormLayout {
        let mut form = FormLayout::new()
            .id(ui::id("export-form-framing"))
            .compact(true)
            .label_width(120.0)
            .row(FormRow::new(
                "Canvas ratio",
                div()
                    .w(px(170.0))
                    .child(self.ratio.clone().into_any_element()),
            ));
        if framing.ratio != Ratio::Photo {
            let fill = div().w(px(170.0)).child(self.fill.clone());
            let colour = div().w(px(110.0)).child(self.padding_colour.clone());
            form = form.row(FormRow::new(
                "Padding",
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme(cx).spacing.small))
                    .child(fill)
                    .children((!framing.blur).then_some(colour)),
            ));
        }
        form.row(self.border.row("Border", cx))
            .row(self.mat.row("Inner mat", cx))
    }
}
