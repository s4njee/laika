//! Background options for a cutout, beside its editable Masks layers.

use gpui_pre::{Context, Div, div, prelude::*, px};
use mkit::button::{Button, Size, Variant};
use mkit::text_field::TextField;

use crate::{
    app::Laika,
    imaging::{
        annotation::Ink,
        cutout::{self, Background},
    },
    ui,
};

impl Laika {
    pub(crate) fn render_cutout_controls(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        cutout::mask_index(&self.masks())?;
        let background = self.photo().settings.cutout_background;
        let colour = match background {
            Background::Solid(colour) => colour,
            _ => [255; 3],
        };
        let choices = [
            ("Transparent", "transparent", Background::Transparent),
            ("Colour", "colour", Background::Solid(colour)),
            ("Blur", "blur", Background::Blur),
        ];
        let t = ui::theme(cx);
        let p = ui::palette(cx);
        let mut panel = div()
            .debug_selector(|| "cutout-controls".into())
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .child(ui::group_label("Cutout background", cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(t.spacing.xsmall))
                    .children(choices.map(|(label, key, choice)| {
                        div().debug_selector(move || format!("cutout-{key}")).child(
                            Button::new(label)
                                .id(ui::id(&format!("cutout-{key}")))
                                .size(Size::Small)
                                .variant(if background == choice {
                                    Variant::Default
                                } else {
                                    Variant::Secondary
                                })
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.set_cutout_background(choice, cx)
                                })),
                        )
                    })),
            );
        if let Background::Solid([r, g, b]) = background {
            let id = self.selected;
            let field = match &self.cutout_colour {
                Some((photo, saved, field)) if *photo == id && *saved == colour => field.clone(),
                _ => {
                    let field = cx.new(|cx| {
                        let mut field =
                            TextField::new(cx).with_placeholder("Hex background colour");
                        field.set_value(Ink([r, g, b, 255]).hex(), cx);
                        field
                    });
                    self.cutout_colour = Some((id, colour, field.clone()));
                    field
                }
            };
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.small))
                    .child(div().flex_1().min_w(px(0.0)).child(field.clone()))
                    .child(
                        Button::new("Apply Colour")
                            .id(ui::id("cutout-apply-colour"))
                            .size(Size::Small)
                            .variant(Variant::Secondary)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(Ink([r, g, b, _])) = Ink::parse(field.read(cx).text()) {
                                    app.set_cutout_background(Background::Solid([r, g, b]), cx);
                                } else {
                                    app.show_notice("Enter a hex colour such as #FFFFFF.", cx);
                                }
                            })),
                    ),
            );
        }
        Some(panel.child(div().text_size(px(t.typography.caption)).text_color(p.text_muted)
            .child("Add or subtract with Brush to refine the edge. PNG and TIFF keep transparency.")))
    }
}
