//! Registry-backed command search and keyboard reference.

use gpui_pre::{
    AnyElement, AppContext, Context, Entity, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    Render, ScrollHandle, Subscription, WeakFocusHandle, Window, div, point, prelude::*, px,
};
use mkit::{
    command_palette::{ActionActivated, CommandAction, CommandPalette, OpenChanged},
    dialog,
};

use crate::{
    app::Laika,
    region::UiLanguage,
    shortcuts::{self, Command, Group, Keymaps, Platform},
    strings,
    ui::{palette, theme},
};

const RECENT_LIMIT: usize = 12;

#[path = "settings_commands.rs"]
mod settings_commands;

#[derive(Default)]
pub(crate) struct CommandTools {
    palette: Option<Palette>,
    sheet: Option<(Entity<dialog::Dialog>, Subscription)>,
    recent: Vec<Command>,
}

struct Palette {
    view: Entity<CommandPalette>,
    enabled: Vec<Command>,
    shortcuts_revision: u64,
    language: UiLanguage,
    settings: Vec<settings_commands::Action>,
    actions_enabled: bool,
    restore: WeakFocusHandle,
    _subscriptions: [Subscription; 2],
}

impl CommandTools {
    pub(crate) fn palette_open(&self) -> bool {
        self.palette.is_some()
    }

    pub(crate) fn sheet_open(&self) -> bool {
        self.sheet.is_some()
    }

    fn remember(&mut self, command: Command) {
        self.recent.retain(|&recent| recent != command);
        self.recent.insert(0, command);
        self.recent.truncate(RECENT_LIMIT);
    }
}

fn palette_actions(recent: &[Command], enabled: &[Command], maps: &Keymaps, language: UiLanguage) -> Vec<CommandAction> {
    recent
        .iter()
        .chain(enabled.iter().filter(|command| !recent.contains(command)))
        .copied()
        .filter(|command| enabled.contains(command))
        .map(|command| {
            let action = CommandAction::new(command.id(), strings::translated(language, command.title()))
                .group(strings::translated(language, command.group().name()))
                .keywords([command.id(), command.title()]);
            match command.shortcut_for(maps, Platform::CURRENT) {
                Some(key) => action.keybinding(key),
                None => action,
            }
        })
        .collect()
}

fn workflow_commands(prefs: &crate::settings::Prefs) -> impl Iterator<Item = CommandAction> + '_ {
    use crate::settings::{ACTIONS, EDITOR_PRESETS, SHORTCUTS};
    prefs.get(&ACTIONS).entries.iter().map(|workflow| {
        let action = CommandAction::new(format!("action:{}", workflow.id), workflow.name.clone()).group("Actions");
        match shortcuts::action_binding(workflow, prefs.get(&SHORTCUTS), prefs.get(&EDITOR_PRESETS)) {
            Some(key) => action.keybinding(key.label(Platform::CURRENT)),
            None => action,
        }
    })
}

impl Laika {
    pub(crate) fn toggle_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.command_tools.palette_open() {
            self.close_command_palette(window, cx);
            return;
        }
        let enabled = self.enabled_commands(cx);
        if !enabled.contains(&Command::OpenCommandPalette) || self.context_menu.is_some() {
            return;
        }
        let settings = settings_commands::all(self);
        let mut actions = palette_actions(&self.command_tools.recent, &enabled, shortcuts::active(cx), strings::language(cx));
        actions.extend(settings.iter().map(settings_commands::Action::command));
        let actions_enabled = self.action_available(cx);
        if actions_enabled {
            actions.extend(workflow_commands(&self.prefs));
        }
        let view = cx.new(|_| CommandPalette::new(actions, true));
        let restore = window
            .focused(cx)
            .unwrap_or_else(|| self.focus.clone())
            .downgrade();
        let activated = cx.subscribe_in(
            &view,
            window,
            |app, _, event: &ActionActivated, window, cx| {
                // Work can finish or the catalog can change while the palette is open.
                let setting = event.id.starts_with("setting:").then(|| {
                    settings_commands::all(app).into_iter().find(|action| action.id == event.id)
                }).flatten();
                let command = app
                    .enabled_commands(cx)
                    .into_iter()
                    .find(|c| c.id() == event.id);
                app.close_command_palette(window, cx);
                if let Some(id) = event.id.strip_prefix("action:") {
                    app.run_selection_action(id, cx);
                    return;
                }
                if let Some(setting) = setting {
                    setting.apply(app, window, cx);
                    return;
                }
                if let Some(command) =
                    command.filter(|&command| command != Command::OpenCommandPalette)
                {
                    app.command_tools.remember(command);
                    command.invoke(app, window, cx);
                }
            },
        );
        let dismissed =
            cx.subscribe_in(&view, window, |app, _, event: &OpenChanged, window, cx| {
                if !event.0 {
                    app.close_command_palette(window, cx);
                }
            });
        self.command_tools.palette = Some(Palette {
            view,
            enabled,
            shortcuts_revision: shortcuts::revision(cx),
            language: strings::language(cx),
            settings,
            actions_enabled,
            restore,
            _subscriptions: [activated, dismissed],
        });
        cx.notify();
    }

    fn close_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(palette) = self.command_tools.palette.take() {
            let focus = palette
                .restore
                .upgrade()
                .unwrap_or_else(|| self.focus.clone());
            window.focus(&focus, cx);
            cx.notify();
        }
    }

    pub(crate) fn command_surfaces(
        &mut self,
        enabled: &[Command],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let settings = self.command_tools.palette.is_some().then(|| settings_commands::all(self));
        let actions_enabled = settings.is_some() && self.action_available(cx);
        if let Some(palette) = &mut self.command_tools.palette {
            let revision = shortcuts::revision(cx);
            let settings = settings.expect("the palette is open");
            if palette.enabled != enabled || palette.shortcuts_revision != revision || palette.language != strings::language(cx) || palette.settings != settings || palette.actions_enabled != actions_enabled {
                palette.enabled = enabled.to_vec();
                palette.shortcuts_revision = revision;
                palette.language = strings::language(cx);
                palette.settings = settings;
                palette.actions_enabled = actions_enabled;
                let mut actions = palette_actions(&self.command_tools.recent, enabled, shortcuts::active(cx), strings::language(cx));
                actions.extend(palette.settings.iter().map(settings_commands::Action::command));
                if actions_enabled {
                    actions.extend(workflow_commands(&self.prefs));
                }
                palette
                    .view
                    .update(cx, |view, cx| view.set_actions(actions, cx));
            }
            return Some(
                div()
                    .absolute()
                    .inset_0()
                    .child(palette.view.clone())
                    .into_any_element(),
            );
        }
        self.command_tools
            .sheet
            .as_ref()
            .map(|(sheet, _)| sheet.clone().into_any_element())
    }

    pub(crate) fn open_shortcut_sheet(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self
            .enabled_commands(cx)
            .contains(&Command::ShowShortcutSheet)
            || self.context_menu.is_some()
        {
            return;
        }
        let reading_focus = cx.focus_handle();
        let reading = reading_focus.clone();
        let panel = cx.new(|_| ShortcutSheet {
            focus: reading,
            scroll: ScrollHandle::new(),
        });
        let restore = window.focused(cx).unwrap_or_else(|| self.focus.clone());
        let sheet = cx.new(|_| {
            dialog::Dialog::with_content("Keyboard Shortcuts", move || panel.clone())
                .focus_stops(vec![reading_focus])
                .return_focus_to(&restore)
        });
        let closed = cx.subscribe(&sheet, |app, _, changed: &dialog::OpenChanged, cx| {
            if !changed.0 {
                app.command_tools.sheet = None;
                cx.notify();
            }
        });
        self.command_tools.sheet = Some((sheet, closed));
        cx.notify();
    }
}

const SECTIONS: &[(&str, &[Group])] = &[
    (
        "General",
        &[
            Group::App,
            Group::File,
            Group::Edit,
            Group::View,
            Group::Window,
            Group::Help,
        ],
    ),
    (
        "Library",
        &[
            Group::Library,
            Group::Navigation,
            Group::Photo,
            Group::Rating,
            Group::Labels,
            Group::SmartPreviews,
            Group::AlbumActions,
        ],
    ),
    (
        "Develop",
        &[
            Group::Develop,
            Group::Adjustments,
            Group::Crop,
            Group::Curve,
            Group::Zoom,
        ],
    ),
];

struct ShortcutSheet {
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl Render for ShortcutSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let p = palette(cx);
        let view = window.viewport_size();
        let width = (view.width - px(100.0)).max(px(220.0)).min(px(1060.0));
        let height = (view.height * 0.72).min(px(660.0));
        let columns = width >= px(780.0);
        let section = |&(title, groups): &(&'static str, &'static [Group])| {
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(t.spacing.medium))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .children(groups.iter().filter_map(|&group| {
                    let rows: Vec<_> = Command::ALL
                        .iter()
                        .copied()
                        .filter(|command| command.group() == group && command.available())
                        .filter_map(|command| {
                            let key = command.shortcut_for(shortcuts::active(cx), Platform::CURRENT)?;
                            Some(
                                div()
                                    .debug_selector(move || format!("shortcut-sheet-{}", command.id()))
                                    .flex()
                                    .items_start()
                                    .justify_between()
                                    .gap(px(t.spacing.small))
                                    .py(px(3.0))
                                    .border_b_1()
                                    .border_color(p.border)
                                    .child(div().min_w(px(0.0)).child(strings::text(cx, command.title())))
                                    .child(div().debug_selector({
                                        let key = key.clone();
                                        move || format!("shortcut-sheet-key-{}-{key}", command.id())
                                    }).flex_none().text_color(p.text_muted).child(key)),
                            )
                        })
                        .collect();
                    (!rows.is_empty()).then(|| {
                        div()
                            .child(
                                div()
                                    .text_size(px(t.typography.caption))
                                    .text_color(p.text_muted)
                                    .child(strings::text(cx, group.name())),
                            )
                            .children(rows)
                    })
                }))
        };
        div()
            .w(width)
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .child(
                div()
                    .id("shortcut-sheet-scroll")
                    .debug_selector(|| "shortcut-sheet-scroll".into())
                    .track_focus(&self.focus)
                    .h(height)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .on_key_down(cx.listener(move |sheet, event: &KeyDownEvent, window, cx| {
                        let step = match event.keystroke.key.as_str() {
                            "up" => px(28.0),
                            "down" => -px(28.0),
                            "pageup" => height,
                            "pagedown" => -height,
                            "home" => sheet.scroll.max_offset().y,
                            "end" => -sheet.scroll.max_offset().y,
                            _ => return,
                        };
                        let y = (sheet.scroll.offset().y + step)
                            .clamp(-sheet.scroll.max_offset().y, px(0.0));
                        sheet.scroll.set_offset(point(px(0.0), y));
                        cx.stop_propagation();
                        window.prevent_default();
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .when(!columns, |content| content.flex_col())
                            .items_start()
                            .gap(px(t.spacing.large))
                            .pr(px(t.spacing.small))
                            .children(SECTIONS.iter().map(section)),
                    ),
            )
            .child(
                div()
                    .text_size(px(t.typography.caption))
                    .text_color(p.text_muted)
                    .child("Esc to close"),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_keeps_recent_available_commands_first() {
        let mut tools = CommandTools::default();
        tools.remember(Command::Export);
        tools.remember(Command::ShowDevelop);
        tools.remember(Command::Export);
        assert_eq!(tools.recent, [Command::Export, Command::ShowDevelop]);
        let menu = [Command::OpenCatalogs, Command::ShowDevelop];
        let actions = palette_actions(&tools.recent, &menu, &Keymaps::default(), UiLanguage::Us);
        assert_eq!(
            actions
                .iter()
                .map(|action| action.id.as_str())
                .collect::<Vec<_>>(),
            ["ShowDevelop", "OpenCatalogs"]
        );
        assert!(actions[0].keybinding.is_some());
    }

    #[test]
    fn the_shortcut_sheet_has_a_section_for_each_registry_group() {
        for command in Command::ALL {
            let sections = SECTIONS
                .iter()
                .filter(|(_, groups)| groups.contains(&command.group()))
                .count();
            assert_eq!(sections, 1, "{}", command.id());
        }
    }
}
