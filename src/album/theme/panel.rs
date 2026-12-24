//! The Album workspace's Theme section.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui_pre::{
    AnyElement, Context, Entity, Focusable, FontWeight, IntoElement, Render, RenderImage,
    Subscription, WeakEntity, Window, div, prelude::*, px, rgb,
};
use mkit::{
    button::{Button, Size, Variant},
    colour_tools::{Colour, ColourWheel, WheelChanged, WheelDragPhase, WheelDragged},
    slider::{ChangeRequested, InteractionCancelled, InteractionEnded, Slider},
    switch::{ChangeRequested as SwitchChanged, Switch},
    text_field::{InputChanged, TextField},
};
use serde_json::{Value, json};

use super::{
    BUILT_INS, MAX_TITLE_SIZE, MIN_CONTRAST, MIN_TITLE_SIZE, Pairing, Palette, Theme, colour,
    contrast, fix_contrast, mix, rgb_value,
};
use crate::{
    app::{Laika, Module},
    catalog::{Origin, load_source},
    imaging::{Prepared, Settings, develop},
    ui,
    undo::Group,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Swatch {
    Page,
    Surround,
    Ink,
    Accent,
}

impl Swatch {
    const ALL: [Self; 4] = [Self::Page, Self::Surround, Self::Ink, Self::Accent];

    fn label(self) -> &'static str {
        match self {
            Self::Page => "Page",
            Self::Surround => "Surround",
            Self::Ink => "Ink",
            Self::Accent => "Accent",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Surround => "surround",
            Self::Ink => "ink",
            Self::Accent => "accent",
        }
    }

    fn value(self, colors: Palette) -> u32 {
        match self {
            Self::Page => colors.page,
            Self::Surround => colors.surround,
            Self::Ink => colors.ink,
            Self::Accent => colors.accent,
        }
    }

    fn set(self, colors: &mut Palette, value: u32) {
        match self {
            Self::Page => colors.page = value,
            Self::Surround => colors.surround = value,
            Self::Ink => colors.ink = value,
            Self::Accent => colors.accent = value,
        }
    }
}

#[derive(Clone, Copy)]
enum Range {
    Title,
    Radius,
    Lightness,
}

impl Range {
    const ALL: [Self; 3] = [Self::Title, Self::Radius, Self::Lightness];

    fn bounds(self) -> (&'static str, f64, f64) {
        match self {
            Self::Title => ("Title size", MIN_TITLE_SIZE.into(), MAX_TITLE_SIZE.into()),
            Self::Radius => ("Rounded corners", 0.0, 16.0),
            Self::Lightness => ("Lightness", 0.0, 100.0),
        }
    }
}

pub(crate) struct Panel {
    app: WeakEntity<Laika>,
    scope: (u64, String),
    settings: Theme,
    saved_path: PathBuf,
    saved: BTreeMap<String, Theme>,
    name: Entity<TextField>,
    hex: Entity<TextField>,
    active: Option<Swatch>,
    wheel: Entity<ColourWheel>,
    sliders: [Entity<Slider>; 3],
    captions: Entity<Switch>,
    zoom: Entity<Switch>,
    placed: usize,
    sampling: bool,
    proposal: Option<Palette>,
    _subscriptions: Vec<Subscription>,
}

impl Panel {
    fn new(
        app: WeakEntity<Laika>,
        scope: (u64, String),
        settings: Theme,
        saved_path: PathBuf,
        placed: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions = Vec::new();
        let name = cx.new(|cx| TextField::new(cx).with_label("Theme name"));
        subscriptions.push(cx.subscribe(&name, |_, _, _: &InputChanged, cx| cx.notify()));
        let hex = cx.new(|cx| TextField::new(cx).with_label("Hex color"));
        subscriptions.push(cx.subscribe(&hex, |panel, _, event: &InputChanged, cx| {
            if let Some(value) = parse_hex(&event.0) {
                panel.set_active_color(value, true, cx);
            }
        }));
        let focus = hex.read(cx).focus_handle(cx);
        subscriptions.push(cx.on_blur(&focus, window, |panel, _, cx| {
            panel.sync_color(cx);
            panel.end_gesture(cx);
        }));
        let wheel = cx.new(|_| ColourWheel::controlled("Hue and saturation", 0.0, 0.0).size(112.0));
        subscriptions.push(cx.subscribe(&wheel, |panel, _, event: &WheelChanged, cx| {
            if let Some(swatch) = panel.active {
                let mut hsl = colour(swatch.value(panel.settings.colors)).to_hsl();
                hsl.hue = event.hue;
                hsl.saturation = event.saturation * 100.0;
                panel.set_active_color(rgb_value(Colour::from_hsl(hsl)), true, cx);
            }
        }));
        subscriptions.push(cx.subscribe(&wheel, |panel, _, event: &WheelDragged, cx| {
            if event.0 == WheelDragPhase::Ended {
                panel.end_gesture(cx);
            }
        }));
        let sliders = Range::ALL.map(|range| {
            let (label, min, max) = range.bounds();
            let initial = match range {
                Range::Title => settings.title_size.into(),
                Range::Radius => settings.radius.into(),
                Range::Lightness => 0.0,
            };
            let control = cx.new(|_| Slider::controlled(label, vec![initial], min, max, 1.0));
            subscriptions.push(cx.subscribe(
                &control,
                move |panel, _, event: &ChangeRequested, cx| {
                    let Some(&value) = event.0.first() else {
                        return;
                    };
                    match range {
                        Range::Title => panel.edit(Some("title"), cx, |theme| {
                            theme.title_size = value.round() as u8
                        }),
                        Range::Radius => panel.edit(Some("radius"), cx, |theme| {
                            theme.radius = value.round() as u8
                        }),
                        Range::Lightness => {
                            if let Some(swatch) = panel.active {
                                let mut hsl = colour(swatch.value(panel.settings.colors)).to_hsl();
                                hsl.lightness = value;
                                panel.set_active_color(rgb_value(Colour::from_hsl(hsl)), true, cx);
                            }
                        }
                    }
                },
            ));
            subscriptions.push(
                cx.subscribe(&control, |panel, _, _: &InteractionEnded, cx| {
                    panel.end_gesture(cx)
                }),
            );
            subscriptions.push(
                cx.subscribe(&control, |panel, _, _: &InteractionCancelled, cx| {
                    panel.end_gesture(cx)
                }),
            );
            control
        });
        let captions = cx.new(|_| Switch::controlled("Show captions", settings.show_captions));
        subscriptions.push(
            cx.subscribe(&captions, |panel, _, event: &SwitchChanged, cx| {
                panel.edit(None, cx, |theme| theme.show_captions = event.0);
            }),
        );
        let zoom = cx.new(|_| Switch::controlled("Hover zoom", settings.hover_zoom));
        subscriptions.push(cx.subscribe(&zoom, |panel, _, event: &SwitchChanged, cx| {
            panel.edit(None, cx, |theme| theme.hover_zoom = event.0);
        }));
        let saved = read_saved(&saved_path);
        Self {
            app,
            scope,
            settings,
            saved_path,
            saved,
            name,
            hex,
            active: None,
            wheel,
            sliders,
            captions,
            zoom,
            placed,
            sampling: false,
            proposal: None,
            _subscriptions: subscriptions,
        }
    }

    fn edit(
        &mut self,
        group: Option<&'static str>,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Theme),
    ) {
        let applied = self
            .app
            .update(cx, |app, cx| {
                if !self.matches(app) {
                    return None;
                }
                let group = group.map(|field| Group::AlbumTheme(self.scope.1.clone(), field));
                app.edit_album_grouped("change album theme", group, cx, |catalog, id| {
                    let album = catalog.albums.get_mut(id).expect("active album");
                    let before = album.theme;
                    change(&mut album.theme);
                    if album.theme == before {
                        return false;
                    }
                    album.changed = true;
                    true
                })
                .then(|| app.active_album().expect("active album").theme)
            })
            .ok()
            .flatten();
        if let Some(settings) = applied {
            self.sync(settings, self.placed, cx);
        }
    }

    fn matches(&self, app: &Laika) -> bool {
        app.module == Module::Album
            && app.generation == self.scope.0
            && app
                .active_album()
                .is_some_and(|album| album.collection == self.scope.1)
    }

    fn end_gesture(&self, cx: &mut Context<Self>) {
        self.app
            .update(cx, |app, _| {
                if self.matches(app) {
                    app.undo_log.end_text_edit();
                }
            })
            .ok();
    }

    fn sync(&mut self, settings: Theme, placed: usize, cx: &mut Context<Self>) {
        let changed = self.settings != settings || self.placed != placed;
        self.placed = placed;
        if !changed {
            return;
        }
        let colors_changed = settings.colors != self.settings.colors;
        self.settings = settings;
        sync_slider(
            &self.sliders[Range::Title as usize],
            settings.title_size.into(),
            cx,
        );
        sync_slider(
            &self.sliders[Range::Radius as usize],
            settings.radius.into(),
            cx,
        );
        for (control, checked) in [
            (&self.captions, settings.show_captions),
            (&self.zoom, settings.hover_zoom),
        ] {
            control.update(cx, |control, cx| {
                if control.is_checked() != checked {
                    control.set_checked(checked);
                    cx.notify();
                }
            });
        }
        if colors_changed {
            self.sync_color(cx);
        }
        cx.notify();
    }

    fn sync_color(&self, cx: &mut Context<Self>) {
        if let Some(swatch) = self.active {
            let value = swatch.value(self.settings.colors);
            let hsl = colour(value).to_hsl();
            self.hex.update(cx, |hex, cx| {
                if parse_hex(hex.text()) != Some(value) {
                    hex.set_value(format!("#{value:06X}"), cx);
                }
            });
            self.wheel.update(cx, |wheel, cx| {
                let saturation = hsl.saturation / 100.0;
                if wheel.hue() != hsl.hue || wheel.saturation() != saturation {
                    wheel.set_value(hsl.hue, saturation, cx);
                }
            });
            sync_slider(&self.sliders[Range::Lightness as usize], hsl.lightness, cx);
        }
    }

    fn set_active_color(&mut self, value: u32, group: bool, cx: &mut Context<Self>) {
        if let Some(swatch) = self.active {
            self.edit(group.then(|| swatch.id()), cx, |theme| {
                swatch.set(&mut theme.colors, value)
            });
        }
    }

    fn toggle_swatch(&mut self, swatch: Swatch, cx: &mut Context<Self>) {
        self.end_gesture(cx);
        self.active = if self.active == Some(swatch) {
            None
        } else {
            Some(swatch)
        };
        self.sync_color(cx);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let name: String = self.name.read(cx).text().trim().chars().take(80).collect();
        if name.is_empty() {
            return;
        }
        match save_theme(&self.saved_path, &name, self.settings) {
            Ok((name, saved)) => {
                self.saved = saved;
                self.name.update(cx, |field, cx| field.set_value("", cx));
                self.app
                    .update(cx, |app, cx| {
                        app.show_notice(format!("Saved theme {name}"), cx)
                    })
                    .ok();
                cx.notify();
            }
            Err(error) => {
                self.app
                    .update(cx, |app, cx| {
                        app.show_notice(format!("Couldn’t save the theme: {error}"), cx)
                    })
                    .ok();
            }
        }
    }

    fn sample(&mut self, cx: &mut Context<Self>) {
        if self.sampling {
            return;
        }
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let app = app.read(cx);
        if !self.matches(app) {
            return;
        }
        let Some(album) = app.active_album() else {
            return;
        };
        let photos: Vec<_> = album
            .cells
            .iter()
            .filter(|cell| cell.placed && app.catalog.contains(cell.photo))
            .map(|cell| cell.photo)
            .collect();
        let count = photos.len().min(12);
        if count == 0 {
            return;
        }
        let samples: Vec<_> = (0..count)
            .map(|index| {
                let id = photos[(2 * index + 1) * photos.len() / (2 * count)];
                let photo = app.catalog.photo(id);
                Sample {
                    cached: app.current_thumb_image(id),
                    origin: photo.origin.clone(),
                    settings: photo.settings,
                    white: photo.white(),
                }
            })
            .collect();
        self.sampling = true;
        self.proposal = None;
        let light = super::light_page(self.settings.colors.page);
        let worker = cx
            .background_executor()
            .spawn(async move { sample_palette(samples, light) });
        cx.spawn(async move |panel, cx| {
            let palette = worker.await;
            panel
                .update(cx, |panel, cx| {
                    panel.sampling = false;
                    panel.proposal = palette;
                    if palette.is_none() {
                        panel
                            .app
                            .update(cx, |app, cx| {
                                app.show_notice("Couldn’t read photos for a palette", cx)
                            })
                            .ok();
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn range(&self, range: Range, text: String, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = ui::theme(cx);
        let (label, ..) = range.bounds();
        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.xsmall))
            .debug_selector(move || {
                format!("album-theme-{}", label.to_lowercase().replace(' ', "-"))
            })
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(px(t.typography.caption))
                    .child(label)
                    .child(ui::numeric(text, cx)),
            )
            .child(self.sliders[range as usize].clone())
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = ui::theme(cx);
        let p = ui::palette(cx);
        let settings = self.settings;
        let colors = settings.colors;
        let name_entered = !self.name.read(cx).text().trim().is_empty();
        div()
            .id("album-theme-settings")
            .debug_selector(|| "album-theme-settings".into())
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .child(
                div().flex().flex_wrap().gap(px(t.spacing.xsmall)).children(
                    BUILT_INS
                        .into_iter()
                        .map(|(name, theme)| preset_button(name, theme, settings, cx)),
                ),
            )
            .when(!self.saved.is_empty(), |root| {
                root.child(
                    div().flex().flex_wrap().gap(px(t.spacing.xsmall)).children(
                        self.saved
                            .iter()
                            .map(|(name, theme)| preset_button(name, *theme, settings, cx)),
                    ),
                )
            })
            .child(
                div()
                    .text_size(px(t.typography.caption))
                    .child("Type pairing"),
            )
            .child(div().flex().flex_col().gap(px(t.spacing.xsmall)).children(
                Pairing::ALL.into_iter().map(|pairing| {
                    let selected = pairing == settings.pairing;
                    div()
                        .debug_selector(move || format!("album-theme-pairing-{}", pairing.id()))
                        .child(
                            Button::new(pairing.name())
                                .id(ui::id(pairing.id()))
                                .variant(if selected {
                                    Variant::Secondary
                                } else {
                                    Variant::Outline
                                })
                                .size(Size::Small)
                                .leading(
                                    div()
                                        .font_family(pairing.caption_font())
                                        .font_weight(if pairing == Pairing::Mono {
                                            FontWeight::NORMAL
                                        } else {
                                            pairing.title_weight()
                                        })
                                        .text_size(px(18.0))
                                        .child("Aa"),
                                )
                                .on_click(cx.listener(move |panel, _, _, cx| {
                                    panel.edit(None, cx, |theme| theme.pairing = pairing)
                                })),
                        )
                }),
            ))
            .child(self.range(Range::Title, format!("{} px", settings.title_size), cx))
            .child(div().text_size(px(t.typography.caption)).child("Palette"))
            .children(Swatch::ALL.into_iter().map(|swatch| {
                let color = swatch.value(colors);
                let ratio = contrast(color, colors.page);
                let warning =
                    matches!(swatch, Swatch::Ink | Swatch::Accent) && ratio < MIN_CONTRAST;
                div()
                    .flex()
                    .flex_col()
                    .gap(px(t.spacing.xsmall))
                    .debug_selector(move || format!("album-theme-{}", swatch.id()))
                    .child(
                        Button::new(format!("{}  #{color:06X}", swatch.label()))
                            .id(ui::id(swatch.id()))
                            .size(Size::Small)
                            .variant(if self.active == Some(swatch) {
                                Variant::Secondary
                            } else {
                                Variant::Outline
                            })
                            .leading(chip(color, 14.0, cx))
                            .on_click(
                                cx.listener(move |panel, _, _, cx| panel.toggle_swatch(swatch, cx)),
                            ),
                    )
                    .when(warning, |row| {
                        row.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .debug_selector(move || {
                                    format!("album-theme-contrast-{}", swatch.id())
                                })
                                .child(
                                    div()
                                        .text_size(px(t.typography.caption))
                                        .text_color(t.colors.warning)
                                        .child(format!("{ratio:.2}:1 · needs 4.5:1")),
                                )
                                .child(
                                    div()
                                        .debug_selector(move || {
                                            format!("album-theme-fix-{}", swatch.id())
                                        })
                                        .child(
                                            Button::new("Fix")
                                                .id(ui::id(&format!(
                                                    "album-theme-fix-{}",
                                                    swatch.id()
                                                )))
                                                .size(Size::Small)
                                                .variant(Variant::Ghost)
                                                .aria_label(format!(
                                                    "Fix {} contrast",
                                                    swatch.label().to_lowercase()
                                                ))
                                                .on_click(cx.listener(move |panel, _, _, cx| {
                                                    panel.edit(None, cx, |theme| {
                                                        let fixed = fix_contrast(
                                                            swatch.value(theme.colors),
                                                            theme.colors.page,
                                                        );
                                                        swatch.set(&mut theme.colors, fixed);
                                                    })
                                                })),
                                        ),
                                ),
                        )
                    })
                    .when(self.active == Some(swatch), |row| {
                        row.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(t.spacing.xsmall))
                                .child(div().flex().justify_center().child(self.wheel.clone()))
                                .child(self.range(
                                    Range::Lightness,
                                    format!("{:.0}%", colour(color).to_hsl().lightness),
                                    cx,
                                ))
                                .child(
                                    div()
                                        .debug_selector(|| "album-theme-hex".into())
                                        .child(self.hex.clone()),
                                ),
                        )
                    })
            }))
            .child(
                div().debug_selector(|| "album-theme-sample".into()).child(
                    Button::new(if self.sampling {
                        "Sampling photos…"
                    } else {
                        "Sample from photos"
                    })
                    .id(ui::id("album-theme-sample"))
                    .size(Size::Small)
                    .variant(Variant::Outline)
                    .disabled(self.placed == 0 || self.sampling)
                    .on_click(cx.listener(|panel, _, _, cx| panel.sample(cx))),
                ),
            )
            .when_some(self.proposal, |root, proposal| {
                root.child(
                    div()
                        .debug_selector(|| "album-theme-proposal".into())
                        .flex()
                        .items_center()
                        .gap(px(t.spacing.small))
                        .child(div().flex().gap(px(t.spacing.xsmall)).children(
                            Swatch::ALL.map(|swatch| chip(swatch.value(proposal), 14.0, cx)),
                        ))
                        .child(
                            Button::new("Apply palette")
                                .id(ui::id("album-theme-apply-palette"))
                                .size(Size::Small)
                                .variant(Variant::Outline)
                                .on_click(cx.listener(move |panel, _, _, cx| {
                                    panel.proposal = None;
                                    panel.edit(None, cx, |theme| theme.colors = proposal);
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(
                div()
                    .debug_selector(|| "album-theme-captions".into())
                    .child(self.captions.clone()),
            )
            .child(
                div()
                    .debug_selector(|| "album-theme-hover-zoom".into())
                    .child(self.zoom.clone()),
            )
            .child(self.range(Range::Radius, format!("{} px", settings.radius), cx))
            .child(
                div()
                    .pt(px(t.spacing.xsmall))
                    .border_t_1()
                    .border_color(p.border)
                    .flex()
                    .flex_col()
                    .gap(px(t.spacing.xsmall))
                    .child(
                        div()
                            .debug_selector(|| "album-theme-name".into())
                            .child(self.name.clone()),
                    )
                    .child(
                        div().debug_selector(|| "album-theme-save".into()).child(
                            Button::new("Save theme")
                                .id(ui::id("album-theme-save"))
                                .size(Size::Small)
                                .variant(Variant::Outline)
                                .disabled(!name_entered)
                                .on_click(cx.listener(|panel, _, _, cx| panel.save(cx))),
                        ),
                    ),
            )
    }
}

fn preset_button(
    name: &str,
    theme: Theme,
    current: Theme,
    cx: &Context<Panel>,
) -> impl IntoElement + use<> {
    let key = format!("album-theme-preset-{name}");
    div().debug_selector(move || key.clone()).child(
        Button::new(name)
            .id(ui::id(name))
            .size(Size::Small)
            .variant(if current == theme {
                Variant::Secondary
            } else {
                Variant::Outline
            })
            .on_click(cx.listener(move |panel, _, _, cx| {
                panel.edit(None, cx, |settings| *settings = theme)
            })),
    )
}

fn chip(color: u32, size: f32, cx: &Context<Panel>) -> gpui_pre::Div {
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(3.0))
        .border_1()
        .border_color(ui::palette(cx).border)
        .bg(rgb(color))
}

fn sync_slider(control: &Entity<Slider>, value: f64, cx: &mut Context<Panel>) {
    control.update(cx, |control, cx| {
        if (control.values()[0] - value).abs() >= 0.01 {
            control.set_value(vec![value], cx);
        }
    });
}

fn parse_hex(text: &str) -> Option<u32> {
    let text = text.trim();
    let hex = text.strip_prefix('#').unwrap_or(text);
    (hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

fn saved_themes(value: &Value) -> BTreeMap<String, Theme> {
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, value)| value.is_object())
        .map(|(name, value)| (name.clone(), Theme::from_json(value)))
        .collect()
}

fn read_saved(path: &Path) -> BTreeMap<String, Theme> {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .map_or_else(BTreeMap::new, |value| saved_themes(&value))
}

fn save_theme(
    path: &Path,
    label: &str,
    theme: Theme,
) -> std::io::Result<(String, BTreeMap<String, Theme>)> {
    crate::prefs::modify_json(path, |value| {
        let mut saved = saved_themes(value);
        let available = |name: &str| {
            !BUILT_INS
                .iter()
                .any(|(builtin, _)| builtin.eq_ignore_ascii_case(name))
                && !saved.keys().any(|key| key.eq_ignore_ascii_case(name))
        };
        let mut name = label.to_owned();
        let mut suffix = 2;
        while !available(&name) {
            name = format!("{label} ({suffix})");
            suffix += 1;
        }
        saved.insert(name.clone(), theme);
        *value = json!(
            saved
                .iter()
                .map(|(key, theme)| (key.clone(), theme.to_json()))
                .collect::<serde_json::Map<_, _>>()
        );
        (true, (name, saved))
    })
}

struct Sample {
    cached: Option<Arc<RenderImage>>,
    origin: Origin,
    settings: Settings,
    white: (f32, f32),
}

fn sample_palette(samples: Vec<Sample>, light: bool) -> Option<Palette> {
    // Select a common colour, with a higher weight for colours that stand out in the photos.
    let mut bins = BTreeMap::<[u8; 3], (u32, [u32; 3])>::new();
    let mut tally = |pixels: &[u8]| {
        for pixel in pixels
            .chunks_exact(4)
            .step_by((pixels.len() / 4 / 2500).max(1))
        {
            let rgb = [pixel[2], pixel[1], pixel[0]];
            let entry = bins.entry(rgb.map(|value| value / 24)).or_default();
            entry.0 += 1;
            for (sum, channel) in entry.1.iter_mut().zip(rgb) {
                *sum += u32::from(channel);
            }
        }
    };
    for sample in samples {
        if let Some(image) = sample.cached {
            if let Some(pixels) = image.as_bytes(0) {
                tally(pixels);
                continue;
            }
        }
        if let Ok(source) = load_source(&sample.origin, Some(192)) {
            let white = source.as_shot.unwrap_or(sample.white);
            let prepared = Prepared::for_one_develop(Arc::new(source));
            tally(&develop(&prepared, &sample.settings, white).bgra);
        }
    }
    let accent = bins
        .into_values()
        .map(|(count, rgb)| {
            let [r, g, b] = rgb.map(|total| (total / count) as u8);
            let color = u32::from_be_bytes([0, r, g, b]);
            let chroma = r.max(g).max(b) - r.min(g).min(b);
            (color, f64::from(count).sqrt() * (24.0 + f64::from(chroma)))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))?
        .0;
    let (page, surround, ink) = if light {
        (0xffffff, 0xeae4dc, 0x161718)
    } else {
        (0x111416, 0x090c0e, 0xf4f0eb)
    };
    let page = mix(page, accent, 0.11);
    Some(Palette {
        page,
        surround: mix(surround, accent, 0.08),
        ink: fix_contrast(mix(ink, accent, 0.08), page),
        accent: fix_contrast(accent, page),
    })
}

impl Laika {
    pub(in crate::album) fn render_album_theme(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let album = self.active_album()?;
        let scope = (self.generation, album.collection.clone());
        let settings = album.theme;
        let placed = album.placed_count();
        if let Some(panel) = &self.album_workspace.theme_panel
            && panel.read(cx).scope == scope
        {
            panel.update(cx, |panel, cx| panel.sync(settings, placed, cx));
            return Some(panel.clone().into_any_element());
        }
        let saved_path = if self.prefs_enabled {
            crate::export::presets_path().with_file_name("album-themes.json")
        } else {
            self.catalog_path.with_extension("album-themes.json")
        };
        let app = cx.weak_entity();
        let panel = cx.new(|cx| Panel::new(app, scope, settings, saved_path, placed, window, cx));
        self.album_workspace.theme_panel = Some(panel.clone());
        Some(panel.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn album_theme_saves_user_palettes_without_overwriting_existing_themes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("themes.json");
        let mut theme = Theme::default();
        theme.title_size = 54;
        theme.pairing = Pairing::Light;
        theme.show_captions = false;
        let (name, _) = save_theme(&path, "Blue hour", theme).unwrap();
        assert_eq!(name, "Blue hour");
        let (second, _) = save_theme(&path, "Blue hour", Theme::default()).unwrap();
        assert_eq!(second, "Blue hour (2)");
        assert_eq!(read_saved(&path)["Blue hour"], theme);
        assert_eq!(read_saved(&path)[&second], Theme::default());
    }
}
