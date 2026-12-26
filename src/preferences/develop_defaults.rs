//! Editor for the global Develop recipe and camera rules.

use gpui_pre::{AppContext, Context, Div, Entity, Subscription, Window, div, prelude::*, px};
use mkit::{
    scrubbable_number_field::{ScrubbableNumberField, ValueCommitted},
    select::{OptionItem, Select, ValueChanged},
    text_field::TextField,
};

use super::Panel;
use crate::{
    develop_defaults::{CameraRule, Recipe},
    imaging::{Param, profile},
    presets::DevelopPreset,
    settings::{DEVELOP_DEFAULTS, Prefs},
    ui::theme,
};

const AMOUNTS: [Param; 3] = [
    Param::SharpenAmount,
    Param::NoiseLuminance,
    Param::NoiseColor,
];

#[derive(Default)]
pub(super) struct Editor {
    selected: Option<CameraRule>,
    captured: Option<(DevelopPreset, String)>,
    controls: Option<Controls>,
}

struct Controls {
    camera: Entity<TextField>,
    iso_min: Entity<TextField>,
    iso_max: Entity<TextField>,
    profile: Entity<Select>,
    amounts: [Entity<ScrubbableNumberField>; 3],
    preset: Option<PresetPicker>,
    _subscriptions: Vec<Subscription>,
}

struct PresetPicker {
    options: Vec<OptionItem>,
    select: Entity<Select>,
    _subscription: Subscription,
}

impl Controls {
    fn new(window: &mut Window, cx: &mut Context<Panel>) -> Self {
        let text = |label, cx: &mut Context<Panel>| {
            cx.new(|cx| TextField::new(cx).with_label(label).with_placeholder(label))
        };
        let profile = cx.new(|_| {
            let options = profile::PROFILES
                .iter()
                .map(|p| OptionItem::new(p.id, p.name))
                .collect();
            Select::controlled("Profile", options, None)
        });
        let mut subscriptions =
            vec![
                cx.subscribe_in(&profile, window, |panel, _, e: &ValueChanged, _, cx| {
                    if let Some(profile) = profile::PROFILES
                        .iter()
                        .find(|p| e.0.as_deref() == Some(p.id))
                    {
                        panel.edit_develop_recipe(cx, |recipe| recipe.profile = profile.id);
                    }
                }),
            ];
        let amounts = AMOUNTS.map(|param| {
            let (lo, hi, step) = param.range();
            let label = match param {
                Param::SharpenAmount => "Sharpening amount",
                Param::NoiseLuminance => "Luminance noise reduction",
                _ => "Color noise reduction",
            };
            let field = cx.new(|_| {
                ScrubbableNumberField::new(f64::from(param.default_value()))
                    .label(label)
                    .bounds(Some(lo), Some(hi))
                    .step(step)
            });
            subscriptions.push(cx.subscribe_in(
                &field,
                window,
                move |panel, _, e: &ValueCommitted, _, cx| {
                    panel.edit_develop_recipe(cx, |recipe| match param {
                        Param::SharpenAmount => recipe.sharpening = e.value as f32,
                        Param::NoiseLuminance => recipe.luminance = e.value as f32,
                        _ => recipe.color = e.value as f32,
                    });
                },
            ));
            field
        });
        Self {
            camera: text("EXIF camera model", cx),
            iso_min: text("ISO from", cx),
            iso_max: text("ISO to", cx),
            profile,
            amounts,
            preset: None,
            _subscriptions: subscriptions,
        }
    }

    fn preset_picker(
        &mut self,
        presets: &[DevelopPreset],
        current: Option<&DevelopPreset>,
        window: &mut Window,
        cx: &mut Context<Panel>,
    ) -> Entity<Select> {
        let mut options = vec![OptionItem::new("custom", "Custom recipe")];
        if let Some(preset) = current {
            options
                .push(OptionItem::new("selected", format!("Using {}", preset.name)).disabled(true));
        }
        options.extend(presets.iter().enumerate().map(|(index, preset)| {
            OptionItem::new(
                index.to_string(),
                format!("{} / {}", preset.folder, preset.name),
            )
        }));
        if self
            .preset
            .as_ref()
            .is_none_or(|picker| picker.options != options)
        {
            let select = cx.new(|_| Select::controlled("Starting recipe", options.clone(), None));
            let ids: Vec<_> = presets.iter().map(|preset| preset.id.clone()).collect();
            let subscription =
                cx.subscribe_in(&select, window, move |panel, _, e: &ValueChanged, _, cx| {
                    if e.0.as_deref() == Some("custom") {
                        panel.edit_develop_recipe(cx, |recipe| recipe.preset = None);
                    } else if let Some(id) =
                        e.0.as_deref()
                            .and_then(|id| id.parse::<usize>().ok())
                            .and_then(|index| ids.get(index))
                    {
                        let preset = panel
                            .owner
                            .upgrade()
                            .and_then(|app| app.read(cx).presets.get(id));
                        if let Some(mut preset) = preset {
                            preset.builtin = false;
                            panel.edit_develop_recipe(cx, |recipe| recipe.preset = Some(preset));
                        }
                    }
                });
            self.preset = Some(PresetPicker {
                options,
                select,
                _subscription: subscription,
            });
        }
        let select = self.preset.as_ref().unwrap().select.clone();
        sync_select(
            &select,
            if current.is_some() {
                "selected"
            } else {
                "custom"
            },
            cx,
        );
        select
    }

    fn read_rule(&self, cx: &Context<Panel>) -> Result<CameraRule, &'static str> {
        let lo = self.iso_min.read(cx).text().trim();
        let hi = self.iso_max.read(cx).text().trim();
        let iso = if lo.is_empty() && hi.is_empty() {
            None
        } else {
            Some(
                lo.parse::<u32>()
                    .ok()
                    .zip(hi.parse::<u32>().ok())
                    .filter(|(lo, hi)| *lo > 0 && lo <= hi)
                    .ok_or("Enter a positive ISO start and end, or leave both empty.")?,
            )
        };
        CameraRule::new(self.camera.read(cx).text(), iso)
            .ok_or("Enter the camera model as it appears in EXIF.")
    }
}

fn sync_select(select: &Entity<Select>, value: &'static str, cx: &mut Context<Panel>) {
    if select.read(cx).value() != Some(value) {
        select.update(cx, |select, cx| select.set_value(Some(value.into()), cx));
    }
}

impl Panel {
    pub(crate) fn stage_develop_default(
        &mut self,
        preset: DevelopPreset,
        camera: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(controls) = &self.develop_defaults.controls {
            controls
                .camera
                .update(cx, |field, cx| field.set_value(camera.clone(), cx));
            controls
                .iso_min
                .update(cx, |field, cx| field.set_value("", cx));
            controls
                .iso_max
                .update(cx, |field, cx| field.set_value("", cx));
        }
        self.develop_defaults.selected = None;
        self.develop_defaults.captured = Some((preset, camera));
        cx.notify();
    }

    fn edit_develop_recipe(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Recipe),
    ) -> bool {
        let target = self.develop_defaults.selected.clone();
        self.write_scoped(cx, |prefs| {
            let mut defaults = prefs.get(&DEVELOP_DEFAULTS).clone();
            let recipe = if let Some(target) = target {
                let Some((_, recipe)) = defaults
                    .cameras
                    .iter_mut()
                    .find(|(rule, _)| *rule == target)
                else {
                    return;
                };
                recipe
            } else {
                &mut defaults.global
            };
            edit(recipe);
            prefs.set(&DEVELOP_DEFAULTS, defaults);
        })
    }

    fn add_camera_rule(&mut self, cx: &mut Context<Self>) {
        let Some(controls) = &self.develop_defaults.controls else {
            return;
        };
        let rule = match controls.read_rule(cx) {
            Ok(rule) => rule,
            Err(error) => {
                self.status = Some(error.into());
                cx.notify();
                return;
            }
        };
        let mut result = Ok(());
        let saved = self.write_scoped(cx, |prefs| {
            let mut defaults = prefs.get(&DEVELOP_DEFAULTS).clone();
            let inherited = defaults.recipe(&rule.camera, None).clone();
            result = defaults.insert(rule.clone(), inherited);
            if result.is_ok() {
                prefs.set(&DEVELOP_DEFAULTS, defaults);
            }
        });
        match result {
            Ok(()) if saved => self.develop_defaults.selected = Some(rule),
            Err(error) => self.status = Some(error.into()),
            _ => {}
        }
        cx.notify();
    }

    fn remove_camera_rule(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.develop_defaults.selected.clone() else {
            return;
        };
        if self.write_scoped(cx, |prefs| {
            let mut defaults = prefs.get(&DEVELOP_DEFAULTS).clone();
            defaults.cameras.retain(|(rule, _)| *rule != target);
            prefs.set(&DEVELOP_DEFAULTS, defaults);
        }) {
            self.develop_defaults.selected = None;
        }
    }

    pub(in crate::preferences) fn develop_defaults_control(
        &mut self,
        prefs: &Prefs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let defaults = prefs.get(&DEVELOP_DEFAULTS);
        let selected = self
            .develop_defaults
            .selected
            .as_ref()
            .and_then(|selected| defaults.cameras.iter().find(|(rule, _)| rule == selected));
        if selected.is_none() {
            self.develop_defaults.selected = None;
        }
        let recipe = selected.map_or(&defaults.global, |(_, recipe)| recipe);
        let presets = self
            .owner
            .upgrade()
            .map_or_else(Vec::new, |app| app.read(cx).presets.all());
        let controls = self.develop_defaults.controls.get_or_insert_with(|| {
            let controls = Controls::new(window, cx);
            if let Some((_, camera)) = &self.develop_defaults.captured {
                controls
                    .camera
                    .update(cx, |field, cx| field.set_value(camera.clone(), cx));
            }
            controls
        });
        let preset = controls.preset_picker(&presets, recipe.preset.as_ref(), window, cx);
        sync_select(&controls.profile, recipe.profile, cx);
        let spacing = px(theme(cx).spacing.small);
        let mut custom = div()
            .flex()
            .flex_col()
            .gap(spacing)
            .child(controls.profile.clone());
        for (index, value) in [recipe.sharpening, recipe.luminance, recipe.color]
            .into_iter()
            .enumerate()
        {
            let field = controls.amounts[index].clone();
            if field.read(cx).value() != f64::from(value) {
                field.update(cx, |field, cx| field.set_value(f64::from(value), cx));
            }
            let label = [
                "Sharpening amount",
                "Luminance noise reduction",
                "Color noise reduction",
            ][index];
            custom = custom.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(spacing)
                    .child(label)
                    .child(div().w(px(100.0)).child(field)),
            );
        }
        let (camera, iso_min, iso_max) = (
            controls.camera.clone(),
            controls.iso_min.clone(),
            controls.iso_max.clone(),
        );
        let rules = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(spacing)
            .child(self.button(
                "settings-develop-global",
                "Global Default",
                selected.is_none(),
                |panel, _, cx| {
                    panel.develop_defaults.selected = None;
                    cx.notify();
                },
                cx,
            ))
            .children(
                defaults
                    .cameras
                    .iter()
                    .enumerate()
                    .map(|(index, (rule, _))| {
                        let rule = rule.clone();
                        let active = selected.is_some_and(|(selected, _)| *selected == rule);
                        self.button(
                            format!("settings-develop-rule-{index}"),
                            rule.label(),
                            active,
                            move |panel, _, cx| {
                                panel.develop_defaults.selected = Some(rule.clone());
                                cx.notify();
                            },
                            cx,
                        )
                    }),
            );
        div()
            .flex()
            .flex_col()
            .gap(spacing)
            .child(rules)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(spacing)
                    .child(div().flex_1().min_w(px(140.0)).child(camera))
                    .child(div().w(px(80.0)).child(iso_min))
                    .child(div().w(px(80.0)).child(iso_max))
                    .child(self.button(
                        "settings-develop-rule-add",
                        "Add Camera Rule",
                        false,
                        |panel, _, cx| panel.add_camera_rule(cx),
                        cx,
                    )),
            )
            .child(self.note(
                "Leave the ISO fields empty to match every ISO for this camera.",
                cx,
            ))
            .when(selected.is_some(), |row| {
                row.child(self.button(
                    "settings-develop-rule-remove",
                    "Remove Selected Rule",
                    false,
                    |panel, _, cx| panel.remove_camera_rule(cx),
                    cx,
                ))
            })
            .when(self.develop_defaults.captured.is_some(), |row| {
                row.child(self.note(
                    "Select a target above and apply the settings captured from Develop.",
                    cx,
                ))
                .child(self.button(
                    "settings-develop-captured",
                    "Use This Photo",
                    false,
                    |panel, _, cx| {
                        if let Some((preset, _)) = panel.develop_defaults.captured.clone()
                            && panel.edit_develop_recipe(cx, |recipe| recipe.preset = Some(preset))
                        {
                            panel.develop_defaults.captured = None;
                        }
                    },
                    cx,
                ))
            })
            .child(preset)
            .when(recipe.preset.is_none(), |row| {
                row.child(custom.child(self.button(
                    "settings-develop-lens",
                    if recipe.lens {
                        "Lens Corrections On"
                    } else {
                        "Lens Corrections Off"
                    },
                    false,
                    |panel, _, cx| {
                        panel.edit_develop_recipe(cx, |recipe| recipe.lens = !recipe.lens);
                    },
                    cx,
                )))
            })
    }
}
