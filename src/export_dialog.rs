//! The Export dialog (⌘⇧E) and the background export it starts (L12).
//!
//! Presets sit on the left, built-in ones first. Choosing one loads its settings into the
//! sections on the right; any of them can then be changed, saved as a new preset or written
//! over a user preset. **Export with Previous** (⌥⌘⇧E) runs the last export's settings on the
//! current selection without opening the dialog. Exports run in the background with progress
//! and Cancel in the header, so the app stays usable.
//!
//! Where there is no folder to write into (a browser page), each file is handed to whoever is
//! using the app, to save where they like. The dialog leaves out what can't apply there: where
//! the files go and what happens afterwards, TIFF and originals, metadata and watermarks.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_pre::{
    AppContext, Context, Entity, FontWeight, IntoElement, PathPromptOptions, Render, Subscription, Task, WeakEntity,
    Window, div, prelude::*, px,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::checkbox::{self, Checkbox};
use mkit::dialog::{Dialog, OpenChanged};
use mkit::form_layout::{FormLayout, FormRow};
use mkit::progress::Progress as ProgressBar;
use mkit::scrubbable_number_field::{self as number_field, ScrubbableNumberField};
use mkit::select::{self, OptionItem, Select};
use mkit::text_field::{self, TextField};
use mkit::tree::{self, Tree, TreeNode};

use crate::app::Laika;
use crate::export::{
    self, After, ExportSettings, Existing, FileType, Item, NotTaken, Presets, Report, TEMPLATES, Watermark, amount_from,
    amount_id, corner_from, corner_id, scope_from, scope_id, sharpen_for_from, sharpen_for_id,
};
use crate::host;
use crate::imaging::encode::MetadataScope;
use crate::imaging::output::{ColorSpace, Resize, SharpenAmount, SharpenFor};
use crate::ui::{self, palette, theme};

/// A running export, shown in the header.
pub struct ExportRun {
    pub progress: Arc<export::Progress>,
    _task: Task<()>,
}

const PRESET: &str = "preset:";

fn options(items: &[(&str, &str)]) -> Vec<OptionItem> {
    items.iter().map(|(id, label)| OptionItem::new(*id, *label)).collect()
}

fn select(label: &str, items: &[(&str, &str)], value: &str, cx: &mut Context<ExportPanel>) -> Entity<Select> {
    let items = options(items);
    let label = label.to_string();
    let value = value.to_string();
    cx.new(move |_| Select::new(label, items, Some(value)))
}

fn number(label: &str, value: f64, min: f64, max: f64, step: f64, cx: &mut Context<ExportPanel>) -> Entity<ScrubbableNumberField> {
    let label = label.to_string();
    cx.new(move |_| ScrubbableNumberField::new(value).bounds(Some(min), Some(max)).step(step).label(label))
}

fn text(placeholder: &str, value: &str, cx: &mut Context<ExportPanel>) -> Entity<TextField> {
    let (placeholder, value) = (placeholder.to_string(), value.to_string());
    cx.new(move |cx| {
        let mut field = TextField::new(cx).with_placeholder(placeholder);
        field.set_value(value, cx);
        field
    })
}

const FILE_TYPES: [(&str, &str); 4] = [("jpeg", "JPEG"), ("png", "PNG"), ("tiff", "TIFF"), ("original", "Original")];
const SPACES: [(&str, &str); 4] = [("srgb", "sRGB"), ("p3", "Display P3"), ("adobe-rgb", "Adobe RGB (1998)"), ("prophoto", "ProPhoto RGB")];
const DEPTHS: [(&str, &str); 2] = [("8", "8 bits/component"), ("16", "16 bits/component")];
const EXISTING: [(&str, &str); 3] = [("unique", "Choose a new name"), ("overwrite", "Overwrite without warning"), ("skip", "Skip")];
const RESIZE_MODES: [(&str, &str); 5] = [
    ("long", "Long edge"),
    ("short", "Short edge"),
    ("dimensions", "Width & height"),
    ("megapixels", "Megapixels"),
    ("percent", "Percentage"),
];
const SHARPEN_FOR: [(&str, &str); 3] = [("screen", "Screen"), ("matte", "Matte paper"), ("glossy", "Glossy paper")];
const AMOUNTS: [(&str, &str); 3] = [("low", "Low"), ("standard", "Standard"), ("high", "High")];
const SCOPES: [(&str, &str); 3] =
    [("all", "All metadata"), ("no-camera", "All except camera info"), ("copyright", "Copyright only")];
const WATERMARKS: [(&str, &str); 3] = [("none", "None"), ("text", "Text"), ("image", "Image")];
const CORNERS: [(&str, &str); 5] = [
    ("bottom-right", "Bottom right"),
    ("bottom-left", "Bottom left"),
    ("top-right", "Top right"),
    ("top-left", "Top left"),
    ("centre", "Centre"),
];
const AFTER: [(&str, &str); 3] = [("nothing", "Do nothing"), ("finder", "Show in Finder"), ("open", "Open in application…")];

/// The dialog's content.
pub struct ExportPanel {
    app: WeakEntity<Laika>,
    count: usize,
    presets: Presets,
    tree: Entity<Tree>,
    _tree_subscription: Subscription,
    /// The preset last loaded, to show whether the settings still match it.
    chosen: Option<export::Preset>,
    watermark_image: Option<PathBuf>,
    open_app: Option<PathBuf>,
    problem: Option<String>,
    folder: Entity<TextField>,
    subfolder: Entity<TextField>,
    existing: Entity<Select>,
    template: Entity<Select>,
    custom_text: Entity<TextField>,
    start_number: Entity<ScrubbableNumberField>,
    file_type: Entity<Select>,
    quality: Entity<ScrubbableNumberField>,
    limit_on: Entity<Checkbox>,
    limit_kb: Entity<ScrubbableNumberField>,
    color_space: Entity<Select>,
    depth: Entity<Select>,
    resize_on: Entity<Checkbox>,
    resize_mode: Entity<Select>,
    resize_a: Entity<ScrubbableNumberField>,
    resize_b: Entity<ScrubbableNumberField>,
    dont_enlarge: Entity<Checkbox>,
    sharpen_on: Entity<Checkbox>,
    sharpen_for: Entity<Select>,
    sharpen_amount: Entity<Select>,
    metadata: Entity<Select>,
    strip_personal: Entity<Checkbox>,
    strip_location: Entity<Checkbox>,
    watermark: Entity<Select>,
    watermark_text: Entity<TextField>,
    watermark_size: Entity<ScrubbableNumberField>,
    watermark_opacity: Entity<ScrubbableNumberField>,
    watermark_corner: Entity<Select>,
    after: Entity<Select>,
    preset_name: Entity<TextField>,
    _subscriptions: Vec<Subscription>,
}

fn tree_nodes(presets: &Presets) -> Vec<TreeNode> {
    let leaf = |p: &export::Preset| TreeNode::leaf(format!("{PRESET}{}", p.name), p.name.clone());
    // A preset for a file type that can't be made here would export another under its name.
    let offered = |p: &&export::Preset| host::FILES || p.settings.file_type.handed_back();
    vec![
        TreeNode::branch("builtin", "Laika presets", export::builtin_presets().iter().filter(offered).map(leaf).collect()),
        TreeNode::branch("user", "User presets", presets.user.iter().map(leaf).collect()),
    ]
}

impl ExportPanel {
    fn new(app: WeakEntity<Laika>, count: usize, presets: Presets, cx: &mut Context<Self>) -> Self {
        // Start from the last export, as Lightroom does.
        let mut first = export::builtin_presets().remove(0);
        first.settings = first.settings.offered();
        let chosen = presets.previous.is_none().then(|| first.clone());
        let s = presets.previous.clone().map_or(first.settings, ExportSettings::offered);
        let file_types: Vec<(&str, &str)> =
            FILE_TYPES.into_iter().filter(|(id, _)| host::FILES || FileType::from_id(id).handed_back()).collect();
        let (tree, tree_subscription) = Self::make_tree(&presets, cx);
        let resize = s.resize.unwrap_or(Resize::LongEdge(2048));
        let (mode, a, b) = resize_parts(resize);
        let (sharpen_for, amount) = s.sharpen.unwrap_or((SharpenFor::Screen, SharpenAmount::Standard));
        let templates: Vec<(&str, &str)> = TEMPLATES.iter().map(|(label, t)| (*t, *label)).collect();
        let template = if TEMPLATES.iter().any(|(_, t)| *t == s.template) { s.template.as_str() } else { "{name}" };
        let watermark_text = match &s.watermark {
            Watermark::Text(t) => t.clone(),
            _ => String::new(),
        };
        let panel = ExportPanel {
            app,
            count,
            tree,
            _tree_subscription: tree_subscription,
            chosen,
            watermark_image: match &s.watermark {
                Watermark::Image(p) => Some(p.clone()),
                _ => None,
            },
            open_app: s.open_app.clone(),
            problem: None,
            folder: text("Folder", &s.folder.to_string_lossy(), cx),
            subfolder: text("No subfolder", &s.subfolder, cx),
            existing: select("Existing files", &EXISTING, s.existing.id(), cx),
            template: select("File naming", &templates, template, cx),
            custom_text: text("Custom text", &s.custom_text, cx),
            start_number: number("Start number", s.start_number as f64, 1.0, 999_999.0, 1.0, cx),
            file_type: select("Image format", &file_types, s.file_type.id(), cx),
            quality: number("Quality", s.quality as f64, 0.0, 100.0, 1.0, cx),
            limit_on: cx.new(|_| Checkbox::new("Limit file size to", s.size_limit_kb.is_some())),
            limit_kb: number("File size limit in KB", s.size_limit_kb.unwrap_or(500) as f64, 10.0, 100_000.0, 10.0, cx),
            color_space: select("Colour space", &SPACES, s.color_space.id(), cx),
            depth: select("Bit depth", &DEPTHS, if s.sixteen_bit { "16" } else { "8" }, cx),
            resize_on: cx.new(|_| Checkbox::new("Resize to fit", s.resize.is_some())),
            resize_mode: select("Resize to fit", &RESIZE_MODES, mode, cx),
            resize_a: number("Size", a, 0.1, 30_000.0, 1.0, cx),
            resize_b: number("Height", b, 1.0, 30_000.0, 1.0, cx),
            dont_enlarge: cx.new(|_| Checkbox::new("Don't enlarge", s.dont_enlarge)),
            sharpen_on: cx.new(|_| Checkbox::new("Sharpen for", s.sharpen.is_some())),
            sharpen_for: select("Sharpen for", &SHARPEN_FOR, sharpen_for_id(sharpen_for), cx),
            sharpen_amount: select("Amount", &AMOUNTS, amount_id(amount), cx),
            metadata: select("Include", &SCOPES, scope_id(s.metadata), cx),
            strip_personal: cx.new(|_| Checkbox::new("Remove person info", s.strip_personal)),
            strip_location: cx.new(|_| Checkbox::new("Remove location info", s.strip_location)),
            watermark: select(
                "Watermark",
                &WATERMARKS,
                match s.watermark {
                    Watermark::None => "none",
                    Watermark::Text(_) => "text",
                    Watermark::Image(_) => "image",
                },
                cx,
            ),
            watermark_text: text("© Your name", &watermark_text, cx),
            watermark_size: number("Watermark size", s.watermark_size as f64, 1.0, 100.0, 1.0, cx),
            watermark_opacity: number("Watermark opacity", (s.watermark_opacity * 100.0).round() as f64, 0.0, 100.0, 1.0, cx),
            watermark_corner: select("Position", &CORNERS, corner_id(s.watermark_corner), cx),
            // Both things to do afterwards start another program.
            after: select("After export", if host::PROGRAMS { &AFTER } else { &AFTER[..1] }, s.after.id(), cx),
            preset_name: text("Preset name", "", cx),
            presets,
            _subscriptions: Vec::new(),
        };
        panel
    }

    fn subscribe_all(&mut self, cx: &mut Context<Self>) {
        let mut subs = Vec::new();
        for s in [
            &self.existing,
            &self.template,
            &self.file_type,
            &self.color_space,
            &self.depth,
            &self.sharpen_for,
            &self.sharpen_amount,
            &self.metadata,
            &self.watermark,
            &self.watermark_corner,
            &self.after,
        ] {
            subs.push(cx.subscribe(s, |panel, _, _: &select::ValueChanged, cx| panel.changed(cx)));
        }
        subs.push(cx.subscribe(&self.resize_mode, |panel, _, e: &select::ValueChanged, cx| {
            // Each mode measures in its own unit: start it at a sensible size.
            let (a, b) = match e.0.as_deref() {
                Some("megapixels") => (12.0, 0.0),
                Some("percent") => (50.0, 0.0),
                Some("short") => (1365.0, 0.0),
                _ => (2048.0, 2048.0),
            };
            panel.resize_a.update(cx, |f, cx| f.set_value(a, cx));
            if b > 0.0 {
                panel.resize_b.update(cx, |f, cx| f.set_value(b, cx));
            }
            panel.changed(cx);
        }));
        subs.push(cx.subscribe(&self.after, |panel, _, e: &select::ValueChanged, cx| {
            if e.0.as_deref() == Some("open") && panel.open_app.is_none() {
                panel.choose_app(cx);
            }
        }));
        for c in [
            &self.limit_on,
            &self.resize_on,
            &self.dont_enlarge,
            &self.sharpen_on,
            &self.strip_personal,
            &self.strip_location,
        ] {
            subs.push(cx.subscribe(c, |panel, _, _: &checkbox::ChangeRequested, cx| panel.changed(cx)));
        }
        for n in [
            &self.start_number,
            &self.quality,
            &self.limit_kb,
            &self.resize_a,
            &self.resize_b,
            &self.watermark_size,
            &self.watermark_opacity,
        ] {
            subs.push(cx.subscribe(n, |panel, _, _: &number_field::ValueChanged, cx| panel.changed(cx)));
        }
        for t in [&self.folder, &self.subfolder, &self.custom_text, &self.watermark_text, &self.preset_name] {
            subs.push(cx.subscribe(t, |panel, _, _: &text_field::InputChanged, cx| panel.changed(cx)));
        }
        self._subscriptions = subs;
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.problem = None;
        cx.notify();
    }

    fn make_tree(presets: &Presets, cx: &mut Context<Self>) -> (Entity<Tree>, Subscription) {
        let nodes = tree_nodes(presets);
        let tree = cx.new(|cx| {
            let mut tree = Tree::new("Export presets", nodes);
            tree.set_expanded(HashSet::from(["builtin".to_string(), "user".to_string()]), cx);
            tree
        });
        let subscription = cx.subscribe(&tree, |panel, _, e: &tree::ActiveChanged, cx| {
            let Some(name) = e.0.as_deref().and_then(|id| id.strip_prefix(PRESET)) else { return };
            if let Some(mut preset) = panel.presets.all().into_iter().find(|p| p.name == name) {
                preset.settings = preset.settings.offered();
                panel.load(&preset.settings, cx);
                panel.preset_name.update(cx, |f, cx| f.set_value(if preset.builtin { String::new() } else { preset.name.clone() }, cx));
                panel.chosen = Some(preset);
                cx.notify();
            }
        });
        (tree, subscription)
    }

    fn rebuild_tree(&mut self, cx: &mut Context<Self>) {
        let (tree, subscription) = Self::make_tree(&self.presets, cx);
        self.tree = tree;
        self._tree_subscription = subscription;
    }

    /// The settings as the dialog shows them.
    pub fn collect(&self, cx: &gpui_pre::App) -> ExportSettings {
        let sel = |s: &Entity<Select>| s.read(cx).value().unwrap_or_default().to_string();
        let num = |n: &Entity<ScrubbableNumberField>| n.read(cx).value();
        let on = |c: &Entity<Checkbox>| c.read(cx).is_checked();
        let txt = |t: &Entity<TextField>| t.read(cx).text().to_string();
        let (a, b) = (num(&self.resize_a), num(&self.resize_b));
        let resize = match sel(&self.resize_mode).as_str() {
            "short" => Resize::ShortEdge(a.round().max(1.0) as u32),
            "dimensions" => Resize::Dimensions(a.round().max(1.0) as u32, b.round().max(1.0) as u32),
            "megapixels" => Resize::Megapixels(a as f32),
            "percent" => Resize::Percent(a as f32),
            _ => Resize::LongEdge(a.round().max(1.0) as u32),
        };
        let folder = txt(&self.folder);
        let folder = folder.trim();
        let folder = match folder.strip_prefix("~/") {
            Some(rest) => std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(rest),
            None => PathBuf::from(folder),
        };
        ExportSettings {
            folder,
            subfolder: txt(&self.subfolder),
            existing: Existing::from_id(&sel(&self.existing)),
            template: sel(&self.template),
            custom_text: txt(&self.custom_text),
            start_number: num(&self.start_number).round().max(1.0) as usize,
            file_type: FileType::from_id(&sel(&self.file_type)),
            quality: num(&self.quality).round().clamp(0.0, 100.0) as u8,
            size_limit_kb: on(&self.limit_on).then(|| num(&self.limit_kb).round().max(10.0) as u32),
            color_space: ColorSpace::from_id(&sel(&self.color_space)),
            sixteen_bit: sel(&self.depth) == "16",
            resize: on(&self.resize_on).then_some(resize),
            dont_enlarge: on(&self.dont_enlarge),
            sharpen: on(&self.sharpen_on).then(|| (sharpen_for_from(&sel(&self.sharpen_for)), amount_from(&sel(&self.sharpen_amount)))),
            metadata: scope_from(&sel(&self.metadata)),
            strip_location: on(&self.strip_location),
            strip_personal: on(&self.strip_personal),
            watermark: match sel(&self.watermark).as_str() {
                "text" => Watermark::Text(txt(&self.watermark_text)),
                "image" => self.watermark_image.clone().map_or(Watermark::None, Watermark::Image),
                _ => Watermark::None,
            },
            watermark_size: num(&self.watermark_size) as f32,
            watermark_opacity: (num(&self.watermark_opacity) / 100.0) as f32,
            watermark_corner: corner_from(&sel(&self.watermark_corner)),
            after: After::from_id(&sel(&self.after)),
            open_app: self.open_app.clone(),
        }
    }

    /// Show `s` in every control.
    fn load(&mut self, s: &ExportSettings, cx: &mut Context<Self>) {
        fn set_sel(s: &Entity<Select>, v: &str, cx: &mut Context<ExportPanel>) {
            let v = v.to_string();
            s.update(cx, |s, cx| s.set_value(Some(v), cx));
        }
        fn set_num(n: &Entity<ScrubbableNumberField>, v: f64, cx: &mut Context<ExportPanel>) {
            n.update(cx, |n, cx| n.set_value(v, cx));
        }
        fn set_on(c: &Entity<Checkbox>, v: bool, cx: &mut Context<ExportPanel>) {
            c.update(cx, |c, cx| c.set_checked(v, cx));
        }
        fn set_txt(t: &Entity<TextField>, v: &str, cx: &mut Context<ExportPanel>) {
            let v = v.to_string();
            t.update(cx, |t, cx| t.set_value(v, cx));
        }
        set_txt(&self.folder, &s.folder.to_string_lossy(), cx);
        set_txt(&self.subfolder, &s.subfolder, cx);
        set_sel(&self.existing, s.existing.id(), cx);
        let template = if TEMPLATES.iter().any(|(_, t)| *t == s.template) { s.template.as_str() } else { "{name}" };
        set_sel(&self.template, template, cx);
        set_txt(&self.custom_text, &s.custom_text, cx);
        set_num(&self.start_number, s.start_number as f64, cx);
        set_sel(&self.file_type, s.file_type.id(), cx);
        set_num(&self.quality, s.quality as f64, cx);
        set_on(&self.limit_on, s.size_limit_kb.is_some(), cx);
        if let Some(kb) = s.size_limit_kb {
            set_num(&self.limit_kb, kb as f64, cx);
        }
        set_sel(&self.color_space, s.color_space.id(), cx);
        set_sel(&self.depth, if s.sixteen_bit { "16" } else { "8" }, cx);
        set_on(&self.resize_on, s.resize.is_some(), cx);
        if let Some(resize) = s.resize {
            let (mode, a, b) = resize_parts(resize);
            set_sel(&self.resize_mode, mode, cx);
            set_num(&self.resize_a, a, cx);
            set_num(&self.resize_b, b, cx);
        }
        set_on(&self.dont_enlarge, s.dont_enlarge, cx);
        set_on(&self.sharpen_on, s.sharpen.is_some(), cx);
        if let Some((target, amount)) = s.sharpen {
            set_sel(&self.sharpen_for, sharpen_for_id(target), cx);
            set_sel(&self.sharpen_amount, amount_id(amount), cx);
        }
        set_sel(&self.metadata, scope_id(s.metadata), cx);
        set_on(&self.strip_personal, s.strip_personal, cx);
        set_on(&self.strip_location, s.strip_location, cx);
        match &s.watermark {
            Watermark::None => set_sel(&self.watermark, "none", cx),
            Watermark::Text(t) => {
                set_sel(&self.watermark, "text", cx);
                set_txt(&self.watermark_text, t, cx);
            }
            Watermark::Image(path) => {
                set_sel(&self.watermark, "image", cx);
                self.watermark_image = Some(path.clone());
            }
        }
        set_num(&self.watermark_size, s.watermark_size as f64, cx);
        set_num(&self.watermark_opacity, (s.watermark_opacity * 100.0).round() as f64, cx);
        set_sel(&self.watermark_corner, corner_id(s.watermark_corner), cx);
        set_sel(&self.after, s.after.id(), cx);
        self.open_app = s.open_app.clone();
        self.problem = None;
    }

    fn pick_path(&mut self, directories: bool, prompt: &str, cx: &mut Context<Self>, then: fn(&mut Self, PathBuf, &mut Context<Self>)) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: !directories,
            directories,
            multiple: false,
            prompt: Some(prompt.to_string().into()),
        });
        cx.spawn(async move |panel, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            panel.update(cx, |panel, cx| then(panel, path, cx)).ok();
        })
        .detach();
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        self.pick_path(true, "Choose", cx, |panel, path, cx| {
            panel.folder.update(cx, |f, cx| f.set_value(path.to_string_lossy().into_owned(), cx));
            panel.changed(cx);
        });
    }

    fn choose_watermark(&mut self, cx: &mut Context<Self>) {
        self.pick_path(false, "Use as watermark", cx, |panel, path, cx| {
            panel.watermark_image = Some(path);
            panel.changed(cx);
        });
    }

    fn choose_app(&mut self, cx: &mut Context<Self>) {
        self.pick_path(false, "Open exports with", cx, |panel, path, cx| {
            panel.open_app = Some(path);
            panel.changed(cx);
        });
    }

    fn save_preset(&mut self, cx: &mut Context<Self>) {
        let name = self.preset_name.read(cx).text().to_string();
        let settings = self.collect(cx);
        let name = self.presets.put(&name, settings.clone());
        if let Err(e) = self.presets.save(&export::presets_path()) {
            self.problem = Some(format!("Couldn't save the preset: {e}"));
        }
        self.chosen = Some(export::Preset { name: name.clone(), builtin: false, settings });
        self.preset_name.update(cx, |f, cx| f.set_value(name, cx));
        self.rebuild_tree(cx);
        cx.notify();
    }

    fn remove_preset(&mut self, cx: &mut Context<Self>) {
        let Some(chosen) = self.chosen.take().filter(|p| !p.builtin) else { return };
        self.presets.remove(&chosen.name);
        if let Err(e) = self.presets.save(&export::presets_path()) {
            self.problem = Some(format!("Couldn't save presets: {e}"));
        }
        self.preset_name.update(cx, |f, cx| f.set_value("", cx));
        self.rebuild_tree(cx);
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let settings = self.collect(cx);
        // Only an export into a folder has one to choose.
        if host::FILES && !settings.folder.is_absolute() {
            self.problem = Some("Choose the folder to export to.".into());
            cx.notify();
            return;
        }
        if settings.after == After::OpenIn && settings.open_app.is_none() {
            self.problem = Some("Choose the application to open the exports in.".into());
            cx.notify();
            return;
        }
        if matches!(settings.watermark, Watermark::None) && self.collect_watermark_kind(cx) == "image" {
            self.problem = Some("Choose the image to watermark with.".into());
            cx.notify();
            return;
        }
        self.app.update(cx, |app, cx| app.start_export(settings, cx)).ok();
    }

    fn collect_watermark_kind(&self, cx: &gpui_pre::App) -> String {
        self.watermark.read(cx).value().unwrap_or("none").to_string()
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| app.close_export_dialog(cx)).ok();
    }
}

/// Offer a finished file to whoever is using the app, where that is how an export leaves
/// ([`host::HANDS_BACK_FILES`]).
async fn hand_over(name: &str, bytes: &[u8]) -> Result<(), NotTaken> {
    #[cfg(target_family = "wasm")]
    return crate::page::save(name, bytes).await.map_err(|not| match not {
        crate::page::NotSaved::Declined => NotTaken::Declined,
        crate::page::NotSaved::Refused(why) => NotTaken::Refused(why),
    });
    #[cfg(not(target_family = "wasm"))]
    {
        let _ = (name, bytes);
        Err(NotTaken::Refused("Files can't be handed back on this system.".into()))
    }
}

/// The end of `text`, at most `chars` long: long paths keep the folder names that matter.
fn tail(text: &str, chars: usize) -> String {
    let count = text.chars().count();
    if count <= chars {
        return text.to_string();
    }
    let rest: String = text.chars().skip(count - chars + 1).collect();
    format!("…{rest}")
}

/// A resize as the dialog's mode and two numbers.
fn resize_parts(resize: Resize) -> (&'static str, f64, f64) {
    match resize {
        Resize::LongEdge(px) => ("long", px as f64, 2048.0),
        Resize::ShortEdge(px) => ("short", px as f64, 2048.0),
        Resize::Dimensions(w, h) => ("dimensions", w as f64, h as f64),
        Resize::Megapixels(mp) => ("megapixels", mp as f64, 2048.0),
        Resize::Percent(p) => ("percent", p as f64, 2048.0),
    }
}

impl Render for ExportPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let t = theme(cx);
        let s = self.collect(cx);
        let original = s.file_type == FileType::Original;
        let user_chosen = self.chosen.as_ref().is_some_and(|c| !c.builtin);
        let preset_line = match &self.chosen {
            Some(c) if c.settings == s => format!("Preset: {}", c.name),
            Some(c) => format!("Preset: {} (edited)", c.name),
            None => "Settings from your last export".into(),
        };
        let control = |w: f32, e: gpui_pre::AnyElement| div().w(px(w)).flex_none().child(e);
        let pair = || div().flex().items_center().gap(px(t.spacing.small));
        let section = |title: &str, form: FormLayout| {
            div()
                .flex()
                .flex_col()
                .gap(px(t.spacing.small))
                .pb(px(t.spacing.medium))
                .border_b_1()
                .border_color(p.border)
                .child(
                    div()
                        .text_size(px(t.typography.caption))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_muted)
                        .child(title.to_uppercase()),
                )
                .child(form)
        };
        let form = |id: &str| FormLayout::new().id(ui::id(id)).compact(true).label_width(120.0);
        let small_button = |label: &str, id: &str| {
            Button::new(label.to_string()).id(ui::id(id)).variant(ButtonVariant::Outline).size(ButtonSize::Small)
        };

        let location = form("export-form-location")
            .row(FormRow::new(
                "Export to",
                pair().child(control(300.0, self.folder.clone().into_any_element())).child(
                    small_button("Choose…", "export-choose-folder").on_click(cx.listener(|panel, _, _, cx| panel.choose_folder(cx))),
                ),
            ))
            .row(FormRow::new("Subfolder", control(220.0, self.subfolder.clone().into_any_element())))
            .row(FormRow::new(
                "",
                div()
                    .text_size(px(t.typography.caption))
                    .text_color(p.text_muted)
                    .child(format!("Files go to {}", tail(&s.destination().to_string_lossy(), 56))),
            ))
            .row(FormRow::new("Existing files", control(220.0, self.existing.clone().into_any_element())));

        let template = s.template.clone();
        let mut naming = form("export-form-naming").row(FormRow::new("Template", control(220.0, self.template.clone().into_any_element())));
        if template.contains("{text}") {
            naming = naming.row(FormRow::new("Custom text", control(220.0, self.custom_text.clone().into_any_element())));
        }
        if template.contains("{seq}") {
            naming = naming.row(FormRow::new("Start number", control(110.0, self.start_number.clone().into_any_element())));
        }
        let example = self
            .app
            .upgrade()
            .map(|app| {
                let app = app.read(cx);
                let item = Item::of(app.photo());
                let ext = match s.file_type {
                    FileType::Jpeg => "jpg".to_string(),
                    FileType::Png => "png".into(),
                    FileType::Tiff => "tif".into(),
                    FileType::Original => item.name.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_lowercase()),
                };
                format!("{}.{ext}", export::file_stem(&s.template, &s.custom_text, &item, s.start_number))
            })
            .unwrap_or_default();
        naming = naming.row(FormRow::new("Example", div().text_color(p.text_muted).child(example)));

        let mut file = form("export-form-file").row(FormRow::new("Image format", control(220.0, self.file_type.clone().into_any_element())));
        if s.file_type == FileType::Jpeg {
            file = file
                .row(FormRow::new("Quality", control(110.0, self.quality.clone().into_any_element())))
                .row(FormRow::new(
                    "",
                    pair()
                        .child(self.limit_on.clone())
                        .child(control(110.0, self.limit_kb.clone().into_any_element()))
                        .child(div().text_color(p.text_muted).child("KB")),
                ));
        }
        if !original {
            file = file.row(
                FormRow::new("Colour space", control(220.0, self.color_space.clone().into_any_element()))
                    .description("The profile is embedded in every file."),
            );
            if matches!(s.file_type, FileType::Png | FileType::Tiff) {
                file = file.row(FormRow::new("Bit depth", control(220.0, self.depth.clone().into_any_element())));
            }
        } else {
            file = file.row(FormRow::new("", div().text_color(p.text_muted).child("The original files are copied as they are; the settings below don't apply.")));
        }

        let mut sizing = form("export-form-size").row(FormRow::new(
            "",
            pair().child(self.resize_on.clone()).child(control(170.0, self.resize_mode.clone().into_any_element())),
        ));
        if s.resize.is_some() {
            let unit = match s.resize {
                Some(Resize::Megapixels(_)) => "megapixels",
                Some(Resize::Percent(_)) => "%",
                _ => "pixels",
            };
            let mut values = pair().child(control(110.0, self.resize_a.clone().into_any_element()));
            if matches!(s.resize, Some(Resize::Dimensions(..))) {
                values = values.child("×").child(control(110.0, self.resize_b.clone().into_any_element()));
            }
            sizing = sizing
                .row(FormRow::new("Size", values.child(div().text_color(p.text_muted).child(unit))))
                .row(FormRow::new("", self.dont_enlarge.clone()));
        }

        let mut sharpening = form("export-form-sharpen").row(FormRow::new(
            "",
            pair().child(self.sharpen_on.clone()).child(control(170.0, self.sharpen_for.clone().into_any_element())),
        ));
        if s.sharpen.is_some() {
            sharpening = sharpening.row(FormRow::new("Amount", control(170.0, self.sharpen_amount.clone().into_any_element())));
        }

        let mut metadata = form("export-form-metadata").row(FormRow::new("Include", control(220.0, self.metadata.clone().into_any_element())));
        if s.metadata != MetadataScope::CopyrightOnly {
            metadata = metadata.row(FormRow::new("", self.strip_personal.clone())).row(FormRow::new("", self.strip_location.clone()));
        }

        let kind = self.collect_watermark_kind(cx);
        let mut watermark = form("export-form-watermark").row(FormRow::new("Watermark", control(170.0, self.watermark.clone().into_any_element())));
        if kind == "text" {
            watermark = watermark.row(FormRow::new("Text", control(260.0, self.watermark_text.clone().into_any_element())));
        }
        if kind == "image" {
            let name = self.watermark_image.as_ref().and_then(|p| p.file_name()).map_or("No image chosen".into(), |n| n.to_string_lossy().into_owned());
            watermark = watermark.row(FormRow::new(
                "Image",
                pair().child(div().text_color(p.text_muted).child(name)).child(
                    small_button("Choose…", "export-choose-watermark").on_click(cx.listener(|panel, _, _, cx| panel.choose_watermark(cx))),
                ),
            ));
        }
        if kind != "none" {
            watermark = watermark
                .row(FormRow::new(
                    "Size",
                    pair()
                        .child(control(110.0, self.watermark_size.clone().into_any_element()))
                        .child(div().text_color(p.text_muted).child("% of width")),
                ))
                .row(FormRow::new(
                    "Opacity",
                    pair().child(control(110.0, self.watermark_opacity.clone().into_any_element())).child(div().text_color(p.text_muted).child("%")),
                ))
                .row(FormRow::new("Position", control(170.0, self.watermark_corner.clone().into_any_element())));
        }

        let mut after = form("export-form-after").row(FormRow::new("After export", control(220.0, self.after.clone().into_any_element())));
        if s.after == After::OpenIn {
            let name = self.open_app.as_ref().and_then(|p| p.file_stem()).map_or("No application chosen".into(), |n| n.to_string_lossy().into_owned());
            after = after.row(FormRow::new(
                "Application",
                pair().child(div().text_color(p.text_muted).child(name)).child(
                    small_button("Choose…", "export-choose-app").on_click(cx.listener(|panel, _, _, cx| panel.choose_app(cx))),
                ),
            ));
        }

        let mut sections = div()
            .id("export-sections")
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .overflow_y_scroll()
            .pr(px(t.spacing.medium))
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            // Handed back, a file goes wherever whoever takes it saves it: there is no folder
            // to choose, and nothing to do with the files afterwards.
            .children(host::FILES.then(|| section("Export location", location)))
            .child(section("File naming", naming))
            .child(section("File settings", file));
        if !original {
            sections = sections.child(section("Image sizing", sizing)).child(section("Output sharpening", sharpening));
            // Without files, the encoder writes no metadata, and there is neither text to
            // draw a watermark with nor a file to read one from.
            if host::FILES {
                sections = sections.child(section("Metadata", metadata)).child(section("Watermarking", watermark));
            }
        }
        sections = sections.children(host::FILES.then(|| section("Post-processing", after)));

        let presets = div()
            .w(px(220.0))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .child(
                div()
                    .id("export-presets")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .p(px(t.spacing.xsmall))
                    .rounded(px(t.radii.medium))
                    .border_1()
                    .border_color(p.border)
                    .child(self.tree.clone()),
            )
            .child(self.preset_name.clone())
            .child(
                div()
                    .flex()
                    .gap(px(t.spacing.small))
                    .child(
                        small_button(if user_chosen { "Update" } else { "Add preset" }, "export-save-preset")
                            .on_click(cx.listener(|panel, _, _, cx| panel.save_preset(cx))),
                    )
                    .child(
                        small_button("Remove", "export-remove-preset")
                            .variant(ButtonVariant::Ghost)
                            .disabled(!user_chosen)
                            .on_click(cx.listener(|panel, _, _, cx| panel.remove_preset(cx))),
                    ),
            );

        let count = self.count;
        // As large as it is on the Mac, where the window is never too small for it, and no
        // larger than a narrow window (a page in a side pane) has room for.
        let room = window.viewport_size();
        div()
            .w(px(880.0).min(room.width - px(64.0)))
            .h(px(600.0).min(room.height - px(96.0)))
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            .text_color(p.text)
            .text_size(px(t.typography.body))
            .child(div().flex_1().min_h(px(0.0)).flex().gap(px(t.spacing.large)).child(presets).child(sections))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.small))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(t.typography.caption))
                            .text_color(if self.problem.is_some() { t.colors.danger } else { p.text_muted })
                            .child(self.problem.clone().unwrap_or_else(|| format!("{preset_line} · {}", s.summary()))),
                    )
                    .child(
                        Button::new("Cancel")
                            .id(ui::id("export-cancel"))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|panel, _, _, cx| panel.close(cx))),
                    )
                    .child(
                        Button::new(if count == 1 { "Export".to_string() } else { format!("Export {count} photos") })
                            .id(ui::id("export-confirm"))
                            .variant(ButtonVariant::Default)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|panel, _, _, cx| panel.confirm(cx))),
                    ),
            )
    }
}

impl Laika {
    /// ⌘⇧E: the Export dialog for the selected photos.
    pub fn export(&mut self, cx: &mut Context<Self>) {
        // An export writes files into a folder, or hands them back.
        if !export::OFFERED || self.export_dialog.is_some() || !self.has_photos() {
            return;
        }
        let count = self.selected_photos().len();
        let presets = Presets::load(&export::presets_path());
        let app = cx.entity().downgrade();
        let panel = cx.new(|cx| {
            let mut panel = ExportPanel::new(app, count, presets, cx);
            panel.subscribe_all(cx);
            panel
        });
        let focus = self.focus.clone();
        let title = if count == 1 { "Export one photo".to_string() } else { format!("Export {count} photos") };
        let dialog = cx.new(|_| Dialog::with_content(title, move || panel.clone()).return_focus_to(&focus));
        let subscription = cx.subscribe(&dialog, |this, _, e: &OpenChanged, cx| {
            if !e.0 {
                this.export_dialog = None;
                cx.notify();
            }
        });
        self.export_dialog = Some((dialog, subscription));
        cx.notify();
    }

    pub fn close_export_dialog(&mut self, cx: &mut Context<Self>) {
        self.export_dialog = None;
        cx.notify();
    }

    /// ⌥⌘⇧E: export the selection with the last export's settings, no dialog.
    pub fn export_with_previous(&mut self, cx: &mut Context<Self>) {
        if !export::OFFERED || !self.has_photos() {
            return;
        }
        match Presets::load(&export::presets_path()).previous {
            Some(settings) => self.start_export(settings, cx),
            None => self.export(cx),
        }
    }

    /// Export the selected photos in the background with `settings`, remembering them for
    /// Export with Previous.
    pub fn start_export(&mut self, settings: ExportSettings, cx: &mut Context<Self>) {
        self.close_export_dialog(cx);
        if self.export_run.is_some() {
            self.show_notice("An export is already running", cx);
            return;
        }
        // Settings remembered or kept in a preset can name what isn't offered here.
        let settings = settings.offered();
        let path = export::presets_path();
        let mut presets = Presets::load(&path);
        presets.previous = Some(settings.clone());
        if let Err(e) = presets.save(&path) {
            self.show_notice(format!("Couldn't remember the export settings: {e}"), cx);
        }
        let items: Vec<Item> = self.selected_photos().into_iter().map(|id| Item::of(self.catalog.photo(id))).collect();
        let count = items.len();
        let progress = Arc::new(export::Progress::default());
        progress.total.store(count, std::sync::atomic::Ordering::Relaxed);
        let result: Arc<Mutex<Option<Report>>> = Arc::new(Mutex::new(None));
        let job = if host::FILES {
            cx.background_executor().spawn({
                let (progress, result, settings) = (progress.clone(), result.clone(), settings.clone());
                async move {
                    let report = export::run(&settings, &items, &progress);
                    *result.lock().unwrap_or_else(|e| e.into_inner()) = Some(report);
                }
            })
        } else {
            // Offering a file is the page's own work, so the run stays on this thread. Each
            // photo is still made by the background executor, which gives the interface a
            // turn between one and the next.
            let (progress, result, settings) = (progress.clone(), result.clone(), settings.clone());
            let executor = cx.background_executor().clone();
            cx.foreground_executor().spawn(async move {
                let report = export::hand_back(&settings, &items, &progress, &executor, hand_over).await;
                *result.lock().unwrap_or_else(|e| e.into_inner()) = Some(report);
            })
        };
        let task = cx.spawn(async move |this, cx| {
            // Repaint the header's progress until the job reports back.
            loop {
                cx.background_executor().timer(Duration::from_millis(150)).await;
                let done = result.lock().unwrap_or_else(|e| e.into_inner()).take();
                match done {
                    None => {
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            return;
                        }
                    }
                    Some(report) => {
                        job.await;
                        export::after_export(&settings, &report.written);
                        this.update(cx, |this, cx| this.finish_export(&settings, report, cx)).ok();
                        return;
                    }
                }
            }
        });
        self.export_run = Some(ExportRun { progress, _task: task });
        cx.notify();
    }

    fn finish_export(&mut self, settings: &ExportSettings, report: Report, cx: &mut Context<Self>) {
        self.export_run = None;
        let n = report.written.len();
        let photos = |n: usize| if n == 1 { "1 photo".to_string() } else { format!("{n} photos") };
        let mut text = match &report.stopped {
            _ if report.cancelled => format!("Export cancelled after {}", photos(n)),
            Some(NotTaken::Declined) => format!("Export stopped: {} saved, the next was declined", photos(n)),
            Some(NotTaken::Refused(why)) => format!("Export stopped after {}: {why}", photos(n)),
            // Handed back, each file went wherever it was saved: there is no folder to name.
            None if !host::FILES => format!("Exported {}", photos(n)),
            None => format!("Exported {} to {}", photos(n), settings.destination().display()),
        };
        if report.skipped > 0 {
            text.push_str(&format!("; skipped {} already there", report.skipped));
        }
        if report.from_smart_previews > 0 {
            // Their originals were offline, so they are no larger than a smart preview.
            text.push_str(&format!(
                "; {} from smart previews (at most {} px)",
                report.from_smart_previews,
                crate::smart_preview::EDGE
            ));
        }
        match report.failed.as_slice() {
            [] => {}
            [(name, error)] => text.push_str(&format!("; {name} failed: {error}")),
            [(name, error), rest @ ..] => text.push_str(&format!("; {name} failed ({error}), and {} more", rest.len())),
        }
        self.show_notice(text, cx);
        cx.notify();
    }

    pub fn cancel_export(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = &self.export_run {
            run.progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            cx.notify();
        }
    }

    /// The header's export progress: a bar, a count and Cancel.
    pub fn render_export_progress(&mut self, cx: &mut Context<Self>) -> Option<gpui_pre::AnyElement> {
        let run = self.export_run.as_ref()?;
        let p = palette(cx);
        let t = theme(cx);
        let total = run.progress.total.load(std::sync::atomic::Ordering::Relaxed);
        let done = run.progress.done.load(std::sync::atomic::Ordering::Relaxed);
        let cancelling = run.progress.cancelled();
        let label = if cancelling { "Cancelling export…".to_string() } else { format!("Exporting {done} of {total}") };
        Some(
            div()
                .id("export-progress")
                .flex()
                .items_center()
                .gap(px(t.spacing.small))
                .text_size(px(t.typography.caption))
                .text_color(p.text_muted)
                .child(label)
                .child(div().w(px(110.0)).child(ProgressBar::new("Export progress", run.progress.fraction() * 100.0)))
                .child(
                    Button::new("Cancel")
                        .id(ui::id("export-progress-cancel"))
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .disabled(cancelling)
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_export(cx))),
                )
                .into_any_element(),
        )
    }
}
