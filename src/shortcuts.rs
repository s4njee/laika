//! Keyboard commands, their focus contexts, and their labels.

use gpui_pre::{App, Global, KeyBinding, actions};

mod sets;
pub(crate) use sets::{Binding, Keymaps, MAX_KEYS};
use mkit::curve_editor::{
    DeletePoint, FineDown, FineLeft, FineRight, FineUp, NudgeDown, NudgeLeft, NudgeRight, NudgeUp,
};

pub const KEY_CONTEXT: &str = "Laika";

const PLAIN: &str = "Laika && !TextField && !TextArea && !TagInput && !SearchField && !ScrubbableNumberField && !Dialog && !ContextMenu && !MenuBar && !CommandPalette";
const NAVIGATION: &str = "Laika && !TextField && !TextArea && !TagInput && !SearchField && !ScrubbableNumberField && !Dialog && !ContextMenu && !CurveEditor && !MenuBar && !CommandPalette && !WorkspaceDivider && !TimelineCalendar && !MkitToggleGroup && !AlbumFocalPoint";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    Mac,
    Pc,
}

impl Platform {
    pub(crate) const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::Mac
    } else {
        Self::Pc
    };

    pub(crate) const ALL: [Self; 2] = [Self::Mac, Self::Pc];

    fn binding(self, template: &str) -> String {
        let secondary = if self == Self::Mac { "cmd" } else { "ctrl" };
        template.split('-').map(|part| {
            if part.eq_ignore_ascii_case("secondary") { secondary } else { part }
        }).collect::<Vec<_>>().join("-")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    App,
    File,
    Edit,
    Photo,
    Rating,
    Labels,
    SmartPreviews,
    Develop,
    Adjustments,
    Crop,
    Curve,
    Library,
    Navigation,
    View,
    Zoom,
    AlbumActions,
    Window,
    Help,
}

impl Group {
    pub(crate) const TOP_LEVEL: &[Self] = &[
        Self::App,
        Self::File,
        Self::Edit,
        Self::Photo,
        Self::Develop,
        Self::Library,
        Self::View,
        Self::Window,
        Self::Help,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::App => "Laika",
            Self::File => "File",
            Self::Edit => "Edit",
            Self::Photo => "Photo",
            Self::Rating => "Rating",
            Self::Labels => "Colour Label",
            Self::SmartPreviews => "Smart Previews",
            Self::Develop => "Develop",
            Self::Adjustments => "Settings",
            Self::Crop => "Crop Options",
            Self::Curve => "Tone Curve Points",
            Self::Library => "Library",
            Self::Navigation => "Photo Navigation",
            Self::View => "View",
            Self::Zoom => "Zoom",
            Self::AlbumActions => "Album Actions",
            Self::Window => "Window",
            Self::Help => "Help",
        }
    }

    pub(crate) fn submenus(self) -> &'static [Self] {
        match self {
            Self::Photo => &[Self::Rating, Self::Labels, Self::SmartPreviews],
            Self::Develop => &[Self::Adjustments, Self::Crop, Self::Curve],
            Self::View => &[Self::Zoom, Self::Navigation, Self::AlbumActions],
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Scope {
    Window,
    Plain,
    Navigation,
    CollectionNavigation,
    Album,
    AlbumControls,
    Timeline,
    OutsideDialogs,
    PaletteToggle,
    Workspace,
    Curve,
    DevelopPhoto,
    SurveyPhoto,
    StackView,
    OutsideStack,
    Cull,
    OutsideCull,
}

impl Scope {
    fn predicate(self) -> &'static str {
        match self {
            Self::Window => "Laika && !CommandPalette",
            Self::Plain => PLAIN,
            Self::StackView => "LaikaStack && !TextField && !TextArea && !TagInput && !SearchField && !ScrubbableNumberField && !Dialog && !ContextMenu && !MenuBar && !CommandPalette",
            Self::OutsideStack => "Laika && !LaikaStack && !TextField && !TextArea && !TagInput && !SearchField && !ScrubbableNumberField && !Dialog && !ContextMenu && !MenuBar && !CommandPalette",
            Self::Navigation => NAVIGATION,
            Self::CollectionNavigation => "Laika && !LaikaAlbum && !TextField && !TextArea && !TagInput && !SearchField && !ScrubbableNumberField && !Dialog && !ContextMenu && !CurveEditor && !MenuBar && !CommandPalette && !WorkspaceDivider && !TimelineCalendar",
            Self::Album => "LaikaAlbum && !TextField && !TextArea && !TagInput && !SearchField && !ScrubbableNumberField && !Dialog && !ContextMenu && !MenuBar && !CommandPalette && !WorkspaceDivider && !MkitToggleGroup",
            Self::AlbumControls => "LaikaAlbum && !Dialog && !ContextMenu && !MenuBar && !CommandPalette",
            Self::Timeline => "LaikaTimeline && !TextField && !TextArea && !TagInput && !SearchField && !ScrubbableNumberField && !Dialog && !ContextMenu && !MenuBar && !CommandPalette && !TimelineCalendar",
            Self::OutsideDialogs => {
                "Laika && !Dialog && !ContextMenu && !MenuBar && !CommandPalette"
            }
            Self::PaletteToggle => "Laika && !Dialog && !ContextMenu && !MenuBar",
            Self::Workspace => "Laika && !TextField && !TextArea && !TagInput && !SearchField && !ScrubbableNumberField && !Dialog && !Sheet && !ContextMenu && !MenuBar && !CommandPalette && !MkitSelect && !TimelineCalendar",
            Self::Curve => "CurveEditor && !Dialog && !ContextMenu",
            Self::DevelopPhoto => "LaikaDevelop && !TextField && !TextArea && !TagInput && !SearchField && !ScrubbableNumberField && !Dialog && !ContextMenu && !MenuBar && !CommandPalette",
            Self::SurveyPhoto => "LaikaSurvey && !TextField && !TextArea && !TagInput && !SearchField && !ScrubbableNumberField && !Dialog && !ContextMenu && !MenuBar && !CommandPalette",
            Self::Cull => "LaikaCull",
            Self::OutsideCull => "Laika && !LaikaCull && !TextField && !TextArea && !TagInput && !SearchField && !ScrubbableNumberField && !Dialog && !ContextMenu && !MenuBar && !CommandPalette",
        }
    }
}

#[derive(Clone, Copy)]
struct Key {
    common: &'static str,
    mac: Option<&'static str>,
}

impl Key {
    fn binding(self, platform: Platform) -> String {
        let template = match platform {
            Platform::Mac => self.mac.unwrap_or(self.common),
            Platform::Pc => self.common,
        };
        platform.binding(template)
    }
}

macro_rules! commands {
    (
        laika { $( $action:ident => $group:ident, $title:literal, $scope:ident [ $( $key:literal $( / $mac:literal )? ),* ]; )+ }
        curve { $( $editor_action:ident => $editor_title:literal, [ $( $editor_key:literal ),+ ]; )+ }
    ) => {
        actions!(laika, [$($action),+]);

        #[allow(dead_code)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Command {
            $($action),+,
            $($editor_action),+,
        }

        impl Command {
            pub(crate) const ALL: &[Self] = &[$(Self::$action),+, $(Self::$editor_action),+];

            pub(crate) fn id(self) -> &'static str {
                match self {
                    $(Self::$action => stringify!($action)),+,
                    $(Self::$editor_action => stringify!($editor_action)),+,
                }
            }

            pub(crate) fn title(self) -> &'static str {
                match self {
                    $(Self::$action => $title),+,
                    $(Self::$editor_action => $editor_title),+,
                }
            }

            pub(crate) fn group(self) -> Group {
                match self {
                    $(Self::$action => Group::$group),+,
                    $(Self::$editor_action => Group::Curve),+,
                }
            }

            #[cfg(any(target_os = "macos", target_os = "linux"))]
            pub(crate) fn menu_action(self) -> Box<dyn gpui_pre::Action> {
                match self {
                    $(Self::$action => Box::new(MenuInvocation::<$action>::default())),+,
                    $(Self::$editor_action => Box::new(MenuInvocation::<$editor_action>::default())),+,
                }
            }

            #[cfg(any(target_os = "macos", target_os = "linux"))]
            pub(crate) fn listen_menu(
                self,
                root: &mut gpui_pre::Interactivity,
                cx: &mut gpui_pre::Context<crate::app::Laika>,
            ) {
                match self {
                    $(Self::$action => root.on_action(cx.listener(
                        move |app, _: &MenuInvocation<$action>, window, cx| self.invoke(app, window, cx)
                    ))),+,
                    $(Self::$editor_action => root.on_action(cx.listener(
                        move |app, _: &MenuInvocation<$editor_action>, window, cx| self.invoke(app, window, cx)
                    ))),+,
                }
            }

            #[cfg(any(target_os = "macos", target_os = "linux"))]
            pub(crate) fn invoke(
                self,
                app: &crate::app::Laika,
                window: &mut gpui_pre::Window,
                cx: &mut gpui_pre::Context<crate::app::Laika>,
            ) {
                match self {
                    $(Self::$action => window.dispatch_action(Box::new($action), cx)),+,
                    $(Self::$editor_action => {
                        cx.focus_view(&app.curve.editor, window);
                        window.dispatch_action(Box::new($editor_action), cx);
                    }),+,
                }
            }

            fn definition(self) -> (Scope, &'static [Key]) {
                match self {
                    $(Self::$action => (Scope::$scope, &[$(Key { common: $key, mac: commands!(@mac $($mac)?) }),*])),+,
                    $(Self::$editor_action => (Scope::Curve, &[$(Key { common: $editor_key, mac: None }),+])),+,
                }
            }
        }

        fn key_bindings(maps: &Keymaps) -> Vec<KeyBinding> {
            let mut bindings = Vec::new();
            $(
                if Command::$action.available() {
                    add_bindings(&mut bindings, Command::$action, $action, maps);
                    #[cfg(target_os = "macos")]
                    if Command::$action.native_key_equivalent_for(maps)
                        && let Some(key) = maps.bindings(Command::$action).first()
                    {
                        // AppKit uses the first shortcut for the menu's key equivalent.
                        bindings.push(KeyBinding::new(
                            &key.key(Platform::Mac),
                            MenuInvocation::<$action>::default(),
                            Some("NativeMenuEquivalent"),
                        ));
                    }
                }
            )+
            $(add_bindings(&mut bindings, Command::$editor_action, $editor_action, maps);)+
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            {
                for key in maps.bindings(Command::OpenPreferences) {
                    bindings.push(KeyBinding::new(&key.key(Platform::CURRENT), OpenPreferences, Some(crate::preferences::CONTEXT)));
                }
                for key in maps.bindings(Command::Quit) {
                    bindings.push(KeyBinding::new(&key.key(Platform::CURRENT), Quit, Some(crate::preferences::CONTEXT)));
                }
            }
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            bindings.push(KeyBinding::new("tab", OtherPane, Some(PLAIN)));
            bindings
        }
    };
    (@mac $name:literal) => { Some($name) };
    (@mac) => { None };
}

// Ctrl+Q belongs to Quit on Linux. Ctrl+H is left to the desktop and focused controls.
include!("shortcuts/catalog.rs");

/// A separate action type lets AppKit validate a menu item by menu availability
/// while the original action retains its existing keyboard and toolbar behaviour.
#[cfg(any(target_os = "macos", target_os = "linux"))]
struct MenuInvocation<A>(std::marker::PhantomData<A>);

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl<A> Default for MenuInvocation<A> {
    fn default() -> Self {
        Self(std::marker::PhantomData)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl<A: gpui_pre::Action> gpui_pre::Action for MenuInvocation<A> {
    fn boxed_clone(&self) -> Box<dyn gpui_pre::Action> {
        Box::new(Self::default())
    }
    fn partial_eq(&self, other: &dyn gpui_pre::Action) -> bool {
        other.as_any().is::<Self>()
    }
    fn name(&self) -> &'static str {
        A::name_for_type()
    }
    fn name_for_type() -> &'static str {
        A::name_for_type()
    }
    fn build(_: serde_json::Value) -> gpui_pre::Result<Box<dyn gpui_pre::Action>> {
        Ok(Box::new(Self::default()))
    }
}

impl Command {
    pub(crate) fn available(self) -> bool {
        match self {
            Self::ShowAlbum | Self::UnplaceAlbumPhotos | Self::RemoveFromAlbum | Self::AlbumSpanNarrower
            | Self::AlbumSpanWider | Self::AlbumSpanShorter | Self::AlbumSpanTaller
            | Self::PlaceAlbumPhotos | Self::MoveAlbumEarlier | Self::MoveAlbumLater | Self::ExportAlbum
            | Self::FocusNextAlbumControl | Self::FocusPreviousAlbumControl => crate::album::module::SUPPORTED,
            Self::RotateLeft | Self::RotateRight | Self::FlipHorizontal | Self::FlipVertical => {
                crate::imaging::orientation::SUPPORTED
            }
            Self::ToggleSpotRemoval | Self::ToggleRemove | Self::ToggleEyeCorrection | Self::VisualizeSpots => crate::retouch::SUPPORTED,
            Self::Enhance
            | Self::MergePhotos
            | Self::MergeHdr
            | Self::OpenFiles
            | Self::ImportCatalogPackage
            | Self::ExportCatalogPackage
            | Self::ImportLightroomCatalog
            | Self::ImportLightroomLibrary
            | Self::ReviewXmp
            | Self::CheckForUpdates
            | Self::RestoreFromBackup
            | Self::UpdateSettings
            | Self::OpenCommandPalette
            | Self::ShowShortcutSheet
            | Self::ManageActions
            | Self::ToggleWorkspaceSides
            | Self::ToggleWorkspaceAll
            | Self::ToggleWorkspaceTop
            | Self::ToggleWorkspaceFilmstrip
            | Self::ToggleWorkspaceLeft
            | Self::ToggleWorkspaceRight
            | Self::ToggleWorkspaceSolo
            | Self::ShowWorkspaceSections
            | Self::OpenPreferences => {
                cfg!(any(target_os = "macos", target_os = "linux"))
            }
            Self::ImportApplePhotos | Self::SyncApplePhotos => crate::host::PHOTOS_LIBRARY,
            Self::FocusMenus => cfg!(target_os = "linux"),
            Self::BackUpCatalog | Self::ShowInFiles | Self::LocateOriginal => crate::host::FILES,
            Self::CopyPhoto | Self::PastePhoto | Self::SaveCopy | Self::PrintPhotos
            | Self::PlaySlideshow => crate::host::FILES,
            Self::PublishSource | Self::OpenTether | Self::SecondWindow | Self::CullMode
            | Self::CullKeeper | Self::CullFocus => cfg!(any(target_os = "macos", target_os = "linux")),
            Self::ToggleAnnotate => crate::host::FILES,
            Self::RemoveBackground => crate::imaging::detect::supported(&crate::imaging::detect::Detect::CutoutSubject),
            Self::SaveDiagnostics => !cfg!(target_family = "wasm"),
            _ => true,
        }
    }

    pub(crate) fn by_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|command| command.id() == id)
    }

    pub(crate) fn label(self, cx: &App) -> String {
        self.label_for(active(cx))
    }

    pub(crate) fn label_for(self, maps: &Keymaps) -> String {
        maps.bindings(self).first().map(|key| key.label(Platform::CURRENT)).unwrap_or_default()
    }

    pub(crate) fn shortcut_for(self, maps: &Keymaps, platform: Platform) -> Option<String> {
        let keys = maps.bindings(self);
        (!keys.is_empty()).then(|| keys.iter().map(|key| key.label(platform)).collect::<Vec<_>>().join(" / "))
    }

    pub(crate) fn native_key_equivalent_for(self, maps: &Keymaps) -> bool {
        self.native_key_equivalent() && maps.bindings(self).first().is_some_and(|key| {
            gpui_pre::Keystroke::parse(&key.key(Platform::Mac))
                .is_ok_and(|key| key.modifiers.platform || key.modifiers.control)
        })
    }

    pub(crate) fn native_key_equivalent(self) -> bool {
        matches!(
            self.definition().0,
            Scope::Window | Scope::OutsideDialogs | Scope::PaletteToggle
        )
    }

    pub(crate) fn shortcut(self, platform: Platform) -> Option<String> {
        if self == Self::FocusMenus && platform == Platform::Mac {
            return None;
        }
        let keys = self.definition().1;
        (!keys.is_empty()).then(|| {
            keys.iter()
                .map(|key| format_key(&key.binding(platform), platform))
                .collect::<Vec<_>>()
                .join(" / ")
        })
    }
}

/// The manifest used by W05 before shortcut customization was introduced.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn legacy_portable_set() -> serde_json::Value {
    let commands: std::collections::BTreeMap<_, _> = Command::ALL.iter().filter_map(|command| {
        let (_, keys) = command.definition();
        (!keys.is_empty()).then(|| (command.id(), serde_json::json!({
            "macos": keys.iter().map(|key| key.binding(Platform::Mac)).collect::<Vec<_>>(),
            "linux": keys.iter().map(|key| key.binding(Platform::Pc)).collect::<Vec<_>>(),
        })))
    }).collect();
    serde_json::json!({ "name": "Laika", "commands": commands })
}

struct Runtime {
    maps: Keymaps,
    components: Vec<KeyBinding>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    editors: Vec<crate::external::EditorPreset>,
    revision: u64,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    actions: crate::actions::Library,
}

impl Global for Runtime {}

pub(crate) fn active(cx: &App) -> &Keymaps {
    cx.try_global::<Runtime>().map(|runtime| &runtime.maps).unwrap_or(&sets::DEFAULT)
}

impl crate::app::Laika {
    pub(crate) fn shortcut_label(&self, command: Command) -> String {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let maps = self.prefs.get(&crate::settings::SHORTCUTS);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let maps = &sets::DEFAULT;
        command.label_for(maps)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn revision(cx: &App) -> u64 {
    cx.try_global::<Runtime>().map_or(0, |runtime| runtime.revision)
}

pub(crate) fn init(cx: &mut App) {
    let maps = Keymaps::default();
    let components = cx.key_bindings().borrow().bindings().cloned().collect();
    cx.bind_keys(key_bindings(&maps));
    cx.set_global(Runtime {
        maps,
        components,
        revision: 0,
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        actions: Default::default(),
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        editors: Vec::new(),
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn install(prefs: &crate::settings::Prefs, cx: &mut App) {
    use crate::settings::{ACTIONS, EDITOR_PRESETS, SHORTCUTS};
    let maps = prefs.get(&SHORTCUTS);
    let editors = prefs.get(&EDITOR_PRESETS);
    let actions = prefs.get(&ACTIONS);
    let Some(runtime) = cx.try_global::<Runtime>() else { return };
    if &runtime.maps == maps && &runtime.editors == editors && &runtime.actions == actions {
        return;
    }
    let runtime = Runtime {
        maps: maps.clone(),
        editors: editors.clone(),
        actions: actions.clone(),
        components: runtime.components.clone(),
        revision: runtime.revision.wrapping_add(1),
    };
    let editor_bindings = editors.iter().filter_map(|preset| {
        let key = editor_binding(preset, maps)?.key(Platform::CURRENT);
        Some(KeyBinding::new(&key, crate::edit_in::EditUsingPreset { id: preset.id, from_menu: false }, Some(PLAIN)))
    });
    let action_bindings = actions.entries.iter().filter_map(|action| {
        let key = action_binding(action, maps, editors)?.key(Platform::CURRENT);
        Some(KeyBinding::new(&key, crate::actions::RunAction { id: action.id.clone() }, Some(PLAIN)))
    });
    cx.clear_key_bindings();
    cx.bind_keys(runtime.components.iter().cloned().chain(key_bindings(maps)).chain(editor_bindings).chain(action_bindings));
    cx.set_global(runtime);
    #[cfg(target_os = "macos")]
    cx.set_menus(crate::menus::native_menus(cx));
}

#[cfg(target_os = "macos")]
pub(crate) fn editor_presets(cx: &App) -> &[crate::external::EditorPreset] {
    cx.try_global::<Runtime>().map_or(&[], |runtime| &runtime.editors)
}

#[cfg(target_os = "macos")]
pub(crate) fn actions(cx: &App) -> &[crate::actions::Workflow] {
    cx.try_global::<Runtime>().map_or(&[], |runtime| &runtime.actions.entries)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn action_binding<'a>(action: &'a crate::actions::Workflow, maps: &Keymaps, editors: &[crate::external::EditorPreset]) -> Option<&'a Binding> {
    action.shortcut.as_ref().filter(|key| !reserved_action_key(key, maps, editors))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn reserved_action_key(key: &Binding, maps: &Keymaps, editors: &[crate::external::EditorPreset]) -> bool {
    maps.bindings(Command::ManageActions).iter().any(|binding| key.equivalent(binding))
        || maps.conflicts(Command::ManageActions, std::slice::from_ref(key)).into_iter().any(Command::available)
        || editors.iter().filter_map(|editor| editor_binding(editor, maps)).any(|binding| key.equivalent(binding))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn editor_binding<'a>(preset: &'a crate::external::EditorPreset, maps: &Keymaps) -> Option<&'a Binding> {
    preset.shortcut.as_ref().filter(|key| editor_conflict(maps, key).is_none())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn editor_conflict(maps: &Keymaps, key: &Binding) -> Option<Command> {
    let command = Command::EditIn;
    if maps.bindings(command).iter().any(|binding| key.equivalent(binding)) {
        return Some(command);
    }
    maps.conflicts(command, std::slice::from_ref(key)).into_iter().find(|command| command.available())
}

fn format_key(binding: &str, platform: Platform) -> String {
    let Some(chord) = mkit::key_hint::KeyChord::parse(binding) else {
        return binding.into();
    };
    let mac = platform == Platform::Mac;
    let mut parts = Vec::new();
    for (enabled, apple, pc) in [
        (chord.control, "⌃", "Ctrl"),
        (chord.alt, "⌥", "Alt"),
        (chord.shift, "⇧", "Shift"),
        (chord.command, "⌘", "Super"),
    ] {
        if enabled {
            parts.push(if mac { apple } else { pc });
        }
    }
    parts.push(&chord.key);
    parts.join(if mac { "" } else { "+" })
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn update_shortcut_guide(path: &std::path::Path, check: bool) -> Result<(), String> {
    let guide = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let generated = shortcut_guide(&guide)?;
    if guide == generated {
        return Ok(());
    }
    if check {
        return Err(
            "The shortcut table is out of date. Run cargo run --bin laika -- --write-shortcuts."
                .into(),
        );
    }
    std::fs::write(path, generated).map_err(|error| error.to_string())
}

#[cfg(any(test, not(target_family = "wasm")))]
fn shortcut_guide(guide: &str) -> Result<String, String> {
    const START: &str = "<!-- BEGIN GENERATED SHORTCUTS -->";
    const END: &str = "<!-- END GENERATED SHORTCUTS -->";
    let (before, generated) = guide
        .split_once(START)
        .ok_or("Missing shortcut table start")?;
    let (_, after) = generated
        .split_once(END)
        .ok_or("Missing shortcut table end")?;
    let mut table =
        String::from("\n| Menu | Command | macOS | Linux |\n| --- | --- | --- | --- |\n");
    use std::fmt::Write as _;
    for &group in Group::TOP_LEVEL {
        for sub in std::iter::once(group).chain(group.submenus().iter().copied()) {
            for command in Command::ALL.iter().filter(|command| command.group() == sub) {
                let mac = command.shortcut(Platform::Mac);
                let linux = command.shortcut(Platform::Pc);
                if mac.is_none() && linux.is_none() {
                    continue;
                }
                let title = command.title();
                let keys = |label: Option<String>| {
                    label.map_or_else(|| "—".into(), |keys| format!("`{keys}`"))
                };
                let group_name = match (group, sub) {
                    (Group::App, _) => "Laika / File".into(),
                    (group, sub) if group == sub => group.name().into(),
                    (group, sub) => format!("{} → {}", group.name(), sub.name()),
                };
                let _ = writeln!(
                    table,
                    "| {group_name} | {title} | {} | {} |",
                    keys(mac),
                    keys(linux)
                );
            }
        }
    }
    Ok(format!("{before}{START}{table}{END}{after}"))
}

fn add_bindings(
    bindings: &mut Vec<KeyBinding>,
    command: Command,
    action: impl gpui_pre::Action + Clone,
    maps: &Keymaps,
) {
    let (scope, _) = command.definition();
    for key in maps.bindings(command) {
        let binding = key.key(Platform::CURRENT);
        bindings.push(KeyBinding::new(
            &binding,
            action.clone(),
            Some(scope.predicate()),
        ));
    }
}

/// A chord or named modifier shown by a tooltip, menu or pointer hint.
pub(crate) fn key_label(key: &str) -> String {
    let mac = Platform::CURRENT == Platform::Mac;
    match key {
        "secondary" => if mac { "⌘" } else { "Ctrl" }.into(),
        "alt" => if mac { "⌥" } else { "Alt" }.into(),
        "shift" => if mac { "⇧" } else { "Shift" }.into(),
        _ => mkit::key_hint::shortcut_label(key),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_pre::{KeyContext, Keystroke};

    #[test]
    fn every_command_has_a_unique_binding_in_its_focus_context() {
        // GPUI walks the focus stack down to its ancestors. Evaluate each binding the
        // same way, keeping the full stack for predicates such as !TextField.
        let contexts = sets::CONTEXTS;
        for platform in [Platform::Mac, Platform::Pc] {
            let mut reachable = std::collections::HashSet::new();
            for path in contexts {
                let stack: Vec<_> = path
                    .iter()
                    .map(|part| KeyContext::parse(part).unwrap())
                    .collect();
                let mut active = Vec::new();
                for &command in Command::ALL {
                    let (scope, keys) = command.definition();
                    if keys.is_empty() {
                        continue;
                    }
                    if !sets::scope_matches(scope, &stack) {
                        continue;
                    }
                    reachable.insert(command as usize);
                    for key in keys {
                        let binding = key.binding(platform);
                        let key = Keystroke::parse(&binding).unwrap();
                        assert!(
                            !active.iter().any(|(other, _)| *other == key),
                            "{command:?} conflicts with {active:?} on {platform:?} in {path:?}",
                        );
                        active.push((key, command));
                    }
                }
            }
            let expected = Command::ALL
                .iter()
                .filter(|command| !command.definition().1.is_empty())
                .count();
            assert_eq!(reachable.len(), expected, "{platform:?}");
        }
    }

    #[test]
    fn command_uses_ctrl_on_pc_and_the_window_has_a_native_fullscreen_key() {
        let key = |command: Command, platform| command.definition().1[0].binding(platform);
        let pc = |command| key(command, Platform::Pc);
        assert_eq!(pc(Command::Find), "ctrl-f");
        assert_eq!(pc(Command::Quit), "ctrl-q");
        assert_eq!(pc(Command::ToggleFullScreen), "f11");
        assert_eq!(key(Command::ToggleFullScreen, Platform::Mac), "ctrl-cmd-f");
        assert_eq!(key(Command::Quit, Platform::Mac), "cmd-q");
        assert!(Command::ALL.iter().all(|command| {
            command
                .definition()
                .1
                .iter()
                .all(|key| key.binding(Platform::Pc) != "ctrl-h")
        }));

        let native = Keystroke::parse("secondary-s").unwrap();
        let bound = Keystroke::parse(&key(Command::SaveMetadata, Platform::CURRENT)).unwrap();
        assert_eq!(
            native, bound,
            "the table agrees with GPUI's secondary modifier"
        );
        assert_eq!(Keystroke::parse("cmd-s").unwrap().modifiers.platform, true);
        if cfg!(target_os = "linux") {
            assert_eq!(Command::SaveMetadata.label_for(&Keymaps::default()), "Ctrl+S");
            assert_eq!(key_label("secondary"), "Ctrl");
            assert!(
                Command::ALL
                    .iter()
                    .all(|command| !command.label_for(&Keymaps::default()).contains(['⌘', '⌥', '⇧', '⌃']))
            );
        }
    }

    #[test]
    fn user_guide_matches_the_registry() {
        let guide = include_str!("../docs/user-guide.md");
        assert_eq!(
            shortcut_guide(guide).unwrap(),
            guide,
            "run --write-shortcuts"
        );
    }
}
