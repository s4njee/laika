//! The film setup in Basic. The base picker shows the whole scan so the crop can
//! stay on the photographed frame while the clear film border is sampled.

use gpui_pre::{Context, Div, Entity, Pixels, Point, Subscription, div, prelude::*, px};
use mkit::button::{Button, Size, Variant};
use mkit::precision_slider::{self, PrecisionSlider};
use mkit::select::{self, OptionItem, Select};

use crate::app::Laika;
use crate::develop::labelled_row;
use crate::develop_help::{ACTIVATE, CHOOSE, ControlHelp, SLIDER};
use crate::imaging::negative::{MAX_BALANCE, MIN_BALANCE, Negative, Stock};
use crate::target::TargetTool;
use crate::ui::{self, palette, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilmSample {
    Base,
    Neutral,
}

pub(crate) struct NegativePanel {
    stock: Entity<Select>,
    balance: [Entity<PrecisionSlider>; 3],
}

pub(crate) fn new_panel(cx: &mut Context<Laika>) -> (NegativePanel, Vec<Subscription>) {
    let stock = cx.new(|_| {
        let mut options = vec![OptionItem::new("off", "Off")];
        options.extend(Stock::ALL.map(|stock| OptionItem::new(stock.id(), stock.label())));
        Select::controlled("Negative", options, Some("off".into()))
    });
    let names = ["Red balance", "Green balance", "Blue balance"];
    let balance = names.map(|name| {
        cx.new(|_| {
            PrecisionSlider::controlled(name, 100.0, f64::from(MIN_BALANCE) * 100.0, f64::from(MAX_BALANCE) * 100.0, 1.0).reset_value(100.0)
        })
    });
    let mut subscriptions = vec![cx.subscribe(&stock, |app, _, event: &select::ValueChanged, cx| {
        app.set_negative_stock(event.0.as_deref().and_then(Stock::from_id), cx);
    })];
    for (channel, slider) in balance.iter().enumerate() {
        subscriptions.push(cx.subscribe(slider, move |app, _, event: &precision_slider::ChangeRequested, cx| {
            if !app.has_photos() {
                return;
            }
            let current = app.photo().settings.negative;
            let Some(mut negative) = current.filter(|n| n.stock == Stock::Colour && n.base().is_some()) else {
                return;
            };
            negative.set_balance(channel, event.0 as f32 / 100.0);
            if Some(negative) != current {
                app.edit(cx, |photo| {
                    photo.settings.negative = Some(negative);
                    photo.record(
                        format!("film-balance-{channel}"),
                        "Film negative",
                        format!("{} {:.0}%", names[channel], negative.balance()[channel] * 100.0),
                    );
                });
            }
        }));
    }
    (NegativePanel { stock, balance }, subscriptions)
}

impl Laika {
    fn set_negative_stock(&mut self, stock: Option<Stock>, cx: &mut Context<Self>) {
        if !self.has_photos() || self.photo().exif.video.is_some() {
            return;
        }
        let previous = self.photo().settings.negative;
        if previous.map(|n| n.stock) == stock {
            return;
        }
        self.cancel_film_picker(cx);
        let next = stock.map(|stock| {
            let mut negative = previous.unwrap_or_else(|| Negative::new(stock));
            negative.stock = stock;
            negative
        });
        self.edit(cx, |photo| {
            photo.settings.negative = next;
            photo.record(
                format!("film-stock-{}", photo.history.len()),
                "Film negative",
                stock.map_or("Off", Stock::label),
            );
        });
        if next.is_some_and(|negative| negative.base().is_none()) {
            self.toggle_target(TargetTool::Film(FilmSample::Base), cx);
        }
    }

    pub(crate) fn sync_negative_controls(&mut self, cx: &mut Context<Self>) {
        let negative = self.photo().settings.negative;
        if negative.is_none() {
            self.cancel_film_picker(cx);
        }
        let id = negative.map_or("off", |n| n.stock.id());
        if self.negative.stock.read(cx).value() != Some(id) {
            self.negative.stock.update(cx, |select, cx| select.set_value(Some(id.into()), cx));
        }
        let values = negative.map_or([1.0; 3], Negative::balance);
        for (slider, value) in self.negative.balance.iter().zip(values) {
            let value = f64::from((value * 100.0).round());
            if slider.read(cx).value() != value {
                slider.update(cx, |slider, cx| slider.set_value(value, cx));
            }
        }
    }

    pub(crate) fn cancel_film_picker(&mut self, cx: &mut Context<Self>) -> bool {
        if !matches!(self.target, Some(TargetTool::Film(_))) {
            return false;
        }
        self.target = None;
        self.request_develop(cx);
        cx.notify();
        true
    }

    pub(crate) fn film_pick(&mut self, sample: FilmSample, at: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        let settings = self.photo().settings;
        let Some(mut negative) = settings.negative else { return };
        let view = self.view_settings(settings);
        if self.preview.photo != Some(self.selected) || self.preview.shown_settings != Some(view) {
            self.show_notice("Wait for the film preview, then click again.", cx);
            return;
        }
        let Some((x, y, _, _)) = self.loupe_pixel(at, cx) else { return };
        let Some(prepared) = self.preview.prepared.as_ref() else { return };
        let Some(light) = crate::imaging::white::sample_scan(prepared, &view, (x, y), 5) else {
            return;
        };
        let (accepted, label, hint) = match sample {
            FilmSample::Base => (
                negative.set_base(light),
                "Sampled film base",
                "Choose a bright, clear area of unexposed film between frames or at the border.",
            ),
            FilmSample::Neutral => (
                negative.balance_from_neutral(light),
                "Balanced from neutral",
                "Choose a midtone that was grey in the original scene.",
            ),
        };
        if !accepted {
            self.show_notice(hint, cx);
            return;
        }
        self.target = None;
        self.edit(cx, |photo| {
            photo.settings.negative = Some(negative);
            photo.record(format!("film-pick-{}", photo.history.len()), "Film negative", label);
        });
    }

    pub(crate) fn render_negative(&mut self, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let p = palette(cx);
        let mut section = div().flex().flex_col().gap(px(t.spacing.xsmall)).child(
            labelled_row("Negative", cx).child(
                div()
                    .debug_selector(|| "film-stock".into())
                    .flex_1()
                    .min_w(px(0.0))
                    .child(self.negative.stock.clone().help(
                        "film-stock-help",
                        "Negative stock",
                        "Choose the kind of film in this scan.",
                        CHOOSE,
                    )),
            ),
        );
        let Some(negative) = self.photo().settings.negative else {
            return section;
        };
        let base = negative.base().is_some();
        let tool = |sample, id: &'static str, label, turned_on, hint, cx: &mut Context<Self>| {
            let active = self.target == Some(TargetTool::Film(sample));
            div().debug_selector(move || id.into()).child(
                Button::new(if active { turned_on } else { label })
                    .id(ui::id(id))
                    .variant(if active { Variant::Default } else { Variant::Secondary })
                    .size(Size::Small)
                    .on_click(cx.listener(move |app, _, _, cx| app.toggle_target(TargetTool::Film(sample), cx)))
                    .help(id, label, hint, ACTIVATE),
            )
        };
        section = section.child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(t.spacing.xsmall))
                .child(tool(
                    FilmSample::Base,
                    "film-base-picker",
                    if base { "Resample film base" } else { "Pick film base" },
                    "Cancel base picker",
                    "Sample clear unexposed film from the border or between frames.",
                    cx,
                ))
                .when(negative.stock == Stock::Colour && base, |row| {
                    row.child(tool(
                        FilmSample::Neutral,
                        "film-neutral-picker",
                        "Pick neutral",
                        "Cancel neutral picker",
                        "Balance channels from a grey midtone in the original scene.",
                        cx,
                    ))
                }),
        );
        let hint = match self.target {
            Some(TargetTool::Film(FilmSample::Base)) => Some("Click clear unexposed film at the border or between frames."),
            Some(TargetTool::Film(FilmSample::Neutral)) => Some("Click a midtone that was grey in the original scene."),
            _ if !base => Some("Sample the film base to begin conversion."),
            _ => None,
        };
        if let Some(hint) = hint {
            section = section.child(div().text_color(p.text_muted).text_size(px(t.typography.caption)).child(hint));
        }
        if base && negative.stock == Stock::Colour {
            let sliders = self.negative.balance.clone();
            section = section.children(["Red", "Green", "Blue"].into_iter().zip(sliders).zip(negative.balance()).map(
                |((label, slider), value)| {
                    labelled_row(label, cx)
                        .child(div().flex_1().min_w(px(0.0)).child(slider.help(
                            &format!("film-{label}-help"),
                            label,
                            "Adjust this channel’s response to film density.",
                            SLIDER,
                        )))
                        .child(
                            div()
                                .text_color(p.text_muted)
                                .text_size(px(t.typography.caption))
                                .child(format!("{:.0}%", value * 100.0)),
                        )
                },
            ));
        }
        section.when(base && self.selected_count() > 1, |section| {
            section.child(
                div().debug_selector(|| "film-sync".into()).child(
                    Button::new("Sync film calibration")
                        .id(ui::id("film-sync"))
                        .variant(Variant::Outline)
                        .size(Size::Small)
                        .on_click(cx.listener(|app, _, _, cx| app.sync_film_negative(cx)))
                        .help(
                            "film-sync-help",
                            "Sync film calibration",
                            "Apply the stock, base and balance to the other selected frames.",
                            ACTIVATE,
                        ),
                ),
            )
        })
    }
}
