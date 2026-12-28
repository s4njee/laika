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

mod frame;
mod preview;
mod preflight;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_pre::{
    AppContext, Context, Div, Entity, FontWeight, IntoElement, PathPromptOptions, Render, Subscription, Task, WeakEntity,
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
const AFTER: [(&str, &str); 3] = [("nothing", "Do nothing"), ("finder", crate::file_manager::LABEL), ("open", "Open in application…")];

/// The dialog's content.
pub struct ExportPanel {
    app: WeakEntity<Laika>,
    count: usize,
    clips: usize,
    presets: Presets,
    tree: Entity<Tree>,
    _tree_subscription: Subscription,
    /// The preset last loaded, to show whether the settings still match it.
    chosen: Option<export::Preset>,
    watermark_image: Option<PathBuf>,
    open_app: Option<PathBuf>,
    problem: Option<String>,
    preview_task: Option<Task<()>>,
    preview_result: Option<(preview::Key, Result<preview::Preview, String>)>,
    folder: Entity<TextField>,
    subfolder: Entity<TextField>,
    existing: Entity<Select>,
    template: Entity<Select>,
    template_input: Entity<TextField>,
    custom_text: Entity<TextField>,
    start_number: Entity<ScrubbableNumberField>,
    file_type: Entity<Select>,
    video_preset: Entity<Select>,
    hdr_gain_map: Entity<Checkbox>,
    quality: Entity<ScrubbableNumberField>,
    lossless: Entity<Checkbox>,
    limit_on: Entity<Checkbox>,
    limit_kb: Entity<ScrubbableNumberField>,
    color_space: Entity<Select>,
    depth: Entity<Select>,
    resize_on: Entity<Checkbox>,
    resize_mode: Entity<Select>,
    resize_a: Entity<ScrubbableNumberField>,
    resize_b: Entity<ScrubbableNumberField>,
    dont_enlarge: Entity<Checkbox>,
    framing: frame::Controls,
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
    let offered = |p: &&export::Preset| p.settings.file_type.offered();
    vec![
        TreeNode::branch("builtin", "Laika presets", export::builtin_presets().iter().filter(offered).map(leaf).collect()),
        TreeNode::branch("user", "User presets", presets.user.iter().map(leaf).collect()),
    ]
}

impl ExportPanel {
    fn new(
        app: WeakEntity<Laika>,
        count: usize,
        clips: usize,
        presets: Presets,
        (chosen, s): (Option<export::Preset>, ExportSettings),
        cx: &mut Context<Self>,
    ) -> Self {
        let clips_only = count == clips && clips > 0;
        let file_types: Vec<_> = if clips_only {
            vec![("jpeg", "Rendered Clip"), ("original", "Original")]
        } else {
            FileType::ALL.into_iter().filter(|kind| kind.offered()).map(|kind| (kind.id(), kind.label())).collect()
        };
        let file_type = if clips_only && s.file_type != FileType::Original { FileType::Jpeg } else { s.file_type };
        let (tree, tree_subscription) = Self::make_tree(&presets, cx);
        let resize = s.resize.unwrap_or(Resize::LongEdge(2048));
        let (mode, a, b) = resize_parts(resize);
        let (sharpen_for, amount) = s.sharpen.unwrap_or((SharpenFor::Screen, SharpenAmount::Standard));
        let templates: Vec<(&str, &str)> = TEMPLATES.iter().map(|(label, t)| (*t, *label)).collect();
        let template = if TEMPLATES.iter().any(|(_, t)| *t == s.template) { s.template.as_str() } else { "" };
        let watermark_text = match &s.watermark {
            Watermark::Text(t) => t.clone(),
            _ => String::new(),
        };
        let panel = ExportPanel {
            app,
            count,
            clips,
            tree,
            _tree_subscription: tree_subscription,
            chosen,
            watermark_image: match &s.watermark {
                Watermark::Image(p) => Some(p.clone()),
                _ => None,
            },
            open_app: s.open_app.clone(),
            problem: None,
            preview_task: None,
            preview_result: None,
            folder: text("Folder", &s.folder.to_string_lossy(), cx),
            subfolder: text("No subfolder", &s.subfolder, cx),
            existing: select("Existing files", &EXISTING, s.existing.id(), cx),
            template: select("File naming", &templates, template, cx),
            template_input: text("Filename template", &s.template, cx),
            custom_text: text("Custom text", &s.custom_text, cx),
            start_number: number("Start number", s.start_number as f64, 1.0, 999_999.0, 1.0, cx),
            file_type: select(if clips_only { "Output format" } else { "Image format" }, &file_types, file_type.id(), cx),
            video_preset: select("Video preset", &crate::video::Preset::ALL.map(|preset| (preset.id(), preset.label())),
                s.video_preset.unwrap_or_default().id(), cx),
            hdr_gain_map: cx.new(|_| Checkbox::new("Include HDR gain map", s.gain_map())),
            quality: number("Quality", s.quality as f64, 0.0, 100.0, 1.0, cx),
            lossless: cx.new(|_| Checkbox::new("Lossless compression", s.lossless)),
            limit_on: cx.new(|_| Checkbox::new("Limit file size to", s.size_limit_kb.is_some())),
            limit_kb: number("File size limit in KB", s.size_limit_kb.unwrap_or(500) as f64, 10.0, 100_000.0, 10.0, cx),
            color_space: select(crate::strings::text(cx, "Colour space"), &SPACES, s.color_space.id(), cx),
            depth: select("Bit depth", &DEPTHS, if s.sixteen_bit { "16" } else { "8" }, cx),
            resize_on: cx.new(|_| Checkbox::new("Resize to fit", s.resize.is_some())),
            resize_mode: select("Resize to fit", &RESIZE_MODES, mode, cx),
            resize_a: number("Size", a, 0.1, 30_000.0, 1.0, cx),
            resize_b: number("Height", b, 1.0, 30_000.0, 1.0, cx),
            dont_enlarge: cx.new(|_| Checkbox::new("Don't enlarge", s.dont_enlarge)),
            framing: frame::Controls::new(s.framing, cx),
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

    fn preview(&mut self, settings: &ExportSettings, problem: Option<&str>, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let t = theme(cx);
        let active_photo = self.app.upgrade().and_then(|app| {
            let app = app.read(cx);
            app.catalog.contains(app.selected).then_some((app.generation, app.selected))
        });
        let mut image = None;
        let status = match (problem, active_photo) {
            (Some(problem), _) => problem.into(),
            (None, Some(photo)) => {
                let key = preview::Key::new(settings.clone(), photo);
                match self.preview_result.as_ref().filter(|(ready, _)| ready == &key) {
                    Some((_, Ok(preview))) => {
                        image = preview.image.clone();
                        let amount = crate::activity::file_size(preview.bytes);
                        let amount = if settings.file_type == FileType::Heic {
                            format!("About {amount}")
                        } else {
                            amount
                        };
                        let label = if image.is_some() { amount } else { format!("{amount} · Image preview unavailable") };
                        if preview.video_frame {
                            "First frame of the edited trim range".into()
                        } else {
                            preview.dimensions.map_or(label.clone(), |(w, h)| format!("{w} × {h} · {label}"))
                        }
                    }
                    Some((_, Err(error))) => format!("Preview unavailable. {error}"),
                    None => {
                        self.request_preview(cx);
                        "Updating preview…".into()
                    }
                }
            }
            (None, None) => "No active photo".into(),
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(t.spacing.xsmall))
            .child(div().text_size(px(t.typography.caption)).font_weight(FontWeight::SEMIBOLD)
                .child(if self.count == 1 { "Output Preview" } else if self.clips == 0 { "Active Photo Preview" } else { "Active Item Preview" }))
            .child(div()
                .h(px(138.0))
                .overflow_hidden()
                .rounded(px(t.radii.medium))
                .bg(p.elevated)
                .children(image.map(|image| gpui_pre::img(image).size_full().object_fit(gpui_pre::ObjectFit::Contain))))
            .child(div().debug_selector(|| "export-preview-size".into())
                .text_size(px(t.typography.caption)).text_color(p.text_muted).child(status))
    }

    fn request_preview(&mut self, cx: &mut Context<Self>) {
        // Keep at most one full-size render in flight. As controls change during a render,
        // the next request starts from their latest values and the old image stays hidden.
        if self.preview_task.is_some() {
            return;
        }
        self.preview_task = Some(cx.spawn(async move |panel, cx| {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let Ok(request) = panel.update(cx, |panel, cx| {
                let app = panel.app.upgrade()?;
                let app = app.read(cx);
                let id = app.selected;
                app.catalog.contains(id).then(|| {
                    let key = preview::Key::new(panel.collect(cx), (app.generation, id));
                    (key, Item::from_app(app, id))
                })
            }) else { return };
            let result = match request {
                Some((key, item)) => Some(cx.background_executor().spawn(async move {
                    let preview = preview::render(&item, &key.settings);
                    (key, preview)
                }).await),
                None => None,
            };
            panel.update(cx, |panel, cx| {
                panel.preview_result = result;
                panel.preview_task = None;
                cx.notify();
            }).ok();
        }));
    }

    fn subscribe_all(&mut self, cx: &mut Context<Self>) {
        let mut subs = Vec::new();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.clips > 0 && let Some(owner) = self.app.upgrade() {
            subs.push(cx.observe(&owner, |_, _, cx| cx.notify()));
        }
        for s in [
            &self.existing,
            &self.file_type,
            &self.video_preset,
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
            &self.hdr_gain_map,
            &self.lossless,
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
        subs.push(cx.subscribe(&self.template, |panel, select, e: &select::ValueChanged, cx| {
            select.update(cx, |select, cx| select.set_value(e.0.clone(), cx));
            if let Some(pattern) = &e.0 {
                panel.template_input.update(cx, |field, cx| field.set_value(pattern, cx));
            }
            panel.changed(cx);
        }));
        for t in [&self.folder, &self.subfolder, &self.template_input, &self.custom_text, &self.watermark_text, &self.preset_name] {
            subs.push(cx.subscribe(t, |panel, _, _: &text_field::InputChanged, cx| panel.changed(cx)));
        }
        self.framing.subscribe(&mut subs, cx);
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
        let file_type = FileType::from_id(&sel(&self.file_type));
        ExportSettings {
            folder,
            subfolder: txt(&self.subfolder),
            existing: Existing::from_id(&sel(&self.existing)),
            template: txt(&self.template_input),
            custom_text: txt(&self.custom_text),
            start_number: num(&self.start_number).round().max(1.0) as usize,
            file_type,
            video_preset: (self.clips > 0).then(|| crate::video::Preset::from_id(&sel(&self.video_preset))).flatten(),
            hdr_gain_map: ExportSettings::supports_gain_map(file_type) && on(&self.hdr_gain_map),
            quality: num(&self.quality).round().clamp(0.0, 100.0) as u8,
            lossless: on(&self.lossless),
            size_limit_kb: on(&self.limit_on).then(|| num(&self.limit_kb).round().max(10.0) as u32),
            color_space: ColorSpace::from_id(&sel(&self.color_space)),
            sixteen_bit: sel(&self.depth) == "16",
            resize: on(&self.resize_on).then_some(resize),
            dont_enlarge: on(&self.dont_enlarge),
            framing: self.framing.read(cx).0,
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
        let template = if TEMPLATES.iter().any(|(_, t)| *t == s.template) { s.template.as_str() } else { "" };
        set_sel(&self.template, template, cx);
        set_txt(&self.template_input, &s.template, cx);
        set_txt(&self.custom_text, &s.custom_text, cx);
        set_num(&self.start_number, s.start_number as f64, cx);
        let file_type = if self.clips == self.count && self.clips > 0 && s.file_type != FileType::Original {
            FileType::Jpeg
        } else {
            s.file_type
        };
        set_sel(&self.file_type, file_type.id(), cx);
        if let Some(preset) = s.video_preset {
            set_sel(&self.video_preset, preset.id(), cx);
        }
        set_on(&self.hdr_gain_map, s.gain_map(), cx);
        set_num(&self.quality, s.quality as f64, cx);
        set_on(&self.lossless, s.lossless, cx);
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
        self.framing.load(s.framing, cx);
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
        if !self.validate_framing(&settings, cx) {
            return;
        }
        self.presets = Presets::load(&export::presets_path());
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
        self.presets = Presets::load(&export::presets_path());
        self.presets.remove(&chosen.name);
        if let Err(e) = self.presets.save(&export::presets_path()) {
            self.problem = Some(format!("Couldn't save presets: {e}"));
        }
        self.preset_name.update(cx, |f, cx| f.set_value("", cx));
        self.rebuild_tree(cx);
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.collect(cx);
        if !self.validate_framing(&settings, cx) {
            return;
        }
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
        self.app.update(cx, |app, cx| {
            app.review_export(settings, cx);
            window.focus(&app.focus, cx);
        }).ok();
    }

    fn collect_watermark_kind(&self, cx: &gpui_pre::App) -> String {
        self.watermark.read(cx).value().unwrap_or("none").to_string()
    }

    fn validate_framing(&mut self, settings: &ExportSettings, cx: &mut Context<Self>) -> bool {
        if settings.file_type != FileType::Original && let Some(problem) = self.framing.read(cx).1 {
            self.problem = Some(problem.into());
            cx.notify();
            return false;
        }
        true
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
        let stills = self.clips < self.count;
        let render_stills = stills && !original;
        let framing_problem = render_stills.then(|| self.framing.read(cx).1).flatten();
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
                    div().debug_selector(|| "export-choose-folder".into()).child(
                        small_button("Choose…", "export-choose-folder").on_click(cx.listener(|panel, _, _, cx| panel.choose_folder(cx))),
                    ),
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
        let mut naming = form("export-form-naming").row(FormRow::new("Template", control(220.0, self.template.clone().into_any_element())
            .debug_selector(|| "export-filename-template".into())));
        naming = naming.row(FormRow::new("Edit template",
            crate::filename::editor(self.template_input.clone(), crate::filename::FILE_TOKENS, cx)));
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
                let item = Item::from_app(app, app.selected);
                let ext = item.extension(&s);
                format!("{}.{ext}", export::file_stem(&s.template, &s.custom_text, &item, s.start_number))
            })
            .unwrap_or_default();
        naming = naming.row(FormRow::new("Example", div().text_color(p.text_muted).child(div().debug_selector({ let example = example.clone(); move || format!("export-example-{example}") }).child(example))));

        let format_label = if stills { "Image format" } else { "Output format" };
        let mut file = form("export-form-file").row(FormRow::new(format_label, control(220.0, self.file_type.clone().into_any_element())));
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.clips > 0 && (!original || s.strip_location || self.app.upgrade().is_some_and(|app| {
            let app = app.read(cx);
            app.selected_photos().into_iter().any(|id| {
                let photo = app.catalog.photo(id);
                photo.exif.video.is_some() && crate::places::private_location(photo, &app.catalog.saved_places)
            })
        })) {
            use crate::video::{Tool, availability};
            if let Some(status) = availability::notice(self.app.clone(), &[Tool::Ffmpeg], false, cx) {
                file = file.row(FormRow::new("", status));
            }
        }

        if self.clips > 0 && (!original || s.strip_location) {
            file = file.row(FormRow::new("Video preset", div().debug_selector(|| "export-video-preset".into())
                .child(control(220.0, self.video_preset.clone().into_any_element()))));
        }
        if render_stills && self.app.upgrade().is_some_and(|app| {
            let app = app.read(cx);
            app.has_photos() && crate::imaging::cutout::active(&app.photo().settings)
                && app.photo().settings.cutout_background == crate::imaging::cutout::Background::Transparent
        }) {
            file = file.row(FormRow::new("", div().text_color(p.text_muted).child(
                if s.file_type.allows_alpha() {
                    "This cutout exports with transparency."
                } else {
                    "Choose PNG, TIFF, or JPEG XL to keep transparency. This format uses a white background."
                },
            )));
        }
        if render_stills && ExportSettings::supports_gain_map(s.file_type) {
            file = file.row(FormRow::new("", self.hdr_gain_map.clone())
                .description("Includes an SDR rendition for other displays."));
        }
        if render_stills && s.file_type == FileType::Jxl {
            file = file.row(FormRow::new("", self.lossless.clone()));
        }
        if render_stills && s.file_type.has_quality(s.lossless) {
            file = file.row(FormRow::new("Quality", control(110.0, self.quality.clone().into_any_element())));
        }
        if render_stills && s.file_type == FileType::Jpeg {
            file = file
                .row(FormRow::new(
                    "",
                    pair()
                        .child(self.limit_on.clone())
                        .child(control(110.0, self.limit_kb.clone().into_any_element()))
                        .child(div().text_color(p.text_muted).child("KB")),
                ));
        }
        if render_stills {
            file = if s.only_srgb() {
                file.row(FormRow::new(crate::strings::text(cx, "Colour space"), div().child("sRGB")))
            } else {
                file.row(FormRow::new(crate::strings::text(cx, "Colour space"), control(220.0, self.color_space.clone().into_any_element()))
                    .description("The profile is embedded in every file."))
            };
            if s.file_type.allows_16_bit() {
                file = file.row(FormRow::new("Bit depth", control(220.0, self.depth.clone().into_any_element())));
            }
        } else if original && !s.strip_location {
            file = file.row(FormRow::new("", div().text_color(p.text_muted).child("Export copies the original files.")));
        }
        if !stills && original {
            file = file.row(FormRow::new("", self.strip_location.clone()));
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
        if s.file_type == FileType::Avif {
            metadata = metadata.row(FormRow::new("", div().text_color(p.text_muted).child("AVIF keeps filtered EXIF metadata.")));
        }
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
        if render_stills {
            sections = sections
                .child(section("Image sizing", sizing))
                .child(section("Border and canvas", self.framing.form(s.framing, cx)))
                .child(section("Output sharpening", sharpening));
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
            .child(self.preview(&s, framing_problem, cx))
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
        let summary = if stills || original && !s.strip_location {
            s.summary()
        } else {
            s.video_preset.unwrap_or_default().label().into()
        };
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
                            .child(self.problem.clone().unwrap_or_else(|| format!("{preset_line} · {summary}"))),
                    )
                    .child(
                        Button::new("Cancel")
                            .id(ui::id("export-cancel"))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|panel, _, _, cx| panel.close(cx))),
                    )
                    .child(
                        div().debug_selector(|| "export-confirm".into()).child(
                            Button::new(if count == 1 { "Export".to_string() } else { format!("Export {count} {}", if self.clips > 0 { "items" } else { "photos" }) })
                                .id(ui::id("export-confirm"))
                                .variant(ButtonVariant::Default)
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|panel, _, window, cx| panel.confirm(window, cx))),
                        ),
                    ),
            )
    }
}

impl Laika {
    /// ⌘⇧E: the Export dialog for the selected photos.
    fn initial_export_settings(&self, presets: &Presets) -> (Option<export::Preset>, ExportSettings) {
        let first = export::builtin_presets().remove(0);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let configured = export::PresetPurpose::Export.selected(self, presets);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let configured: Option<export::Preset> = None;
        let chosen = configured.or_else(|| presets.previous.is_none().then(|| first.clone()));
        let mut settings = chosen.as_ref().map(|preset| preset.settings.clone())
            .or_else(|| presets.previous.clone()).unwrap_or(first.settings).offered();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            self.apply_export_defaults(&mut settings);
            settings.video_preset = Some(chosen.as_ref().and_then(|preset| preset.settings.video_preset)
                .unwrap_or_else(|| crate::video::default_preset(&self.prefs)));
        }
        if let Some(strip) = self.catalog_setting(&crate::settings::EXPORT_STRIP_LOCATION) {
            settings.strip_location = strip;
        }
        (chosen, settings)
    }

    pub fn export(&mut self, cx: &mut Context<Self>) {
        // An export writes files into a folder, or hands them back.
        if !export::OFFERED || self.export_dialog.is_some() || !self.has_photos() {
            return;
        }
        let ids = self.selected_photos();
        let count = ids.len();
        let clips = if cfg!(any(target_os = "macos", target_os = "linux")) {
            ids.iter().filter(|&&id| self.catalog.photo(id).exif.video.is_some()).count()
        } else { 0 };
        let presets = Presets::load(&export::presets_path());
        let initial = self.initial_export_settings(&presets);
        let app = cx.entity().downgrade();
        let panel = cx.new(|cx| {
            let mut panel = ExportPanel::new(app, count, clips, presets, initial, cx);
            panel.subscribe_all(cx);
            panel
        });
        let focus = self.focus.clone();
        let title = match (count, clips) {
            (1, 0) => "Export one photo".into(),
            (1, 1) => "Export one clip".into(),
            (_, 0) => format!("Export {count} photos"),
            (_, clips) if count == clips => format!("Export {clips} clips"),
            _ => format!("Export {count} items"),
        };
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
            Some(mut settings) => {
                if let Some(strip) = self.catalog_setting(&crate::settings::EXPORT_STRIP_LOCATION) {
                    settings.strip_location = strip;
                }
                self.review_export(settings, cx);
            }
            None => self.export(cx),
        }
    }

    fn review_export(&mut self, settings: ExportSettings, cx: &mut Context<Self>) {
        if self.export_run.is_some() {
            self.show_notice("An export is already running", cx);
            return;
        }
        if !host::FILES {
            self.close_export_dialog(cx);
            return self.export_selection(settings, cx);
        }
        self.close_export_dialog(cx);
        preflight::Review::begin(self, settings.offered(), self.selected_photos(), cx);
    }

    #[cfg(test)]
    pub fn start_export(&mut self, settings: ExportSettings, cx: &mut Context<Self>) {
        self.close_export_dialog(cx);
        self.export_selection(settings, cx);
    }

    fn export_selection(&mut self, settings: ExportSettings, cx: &mut Context<Self>) {
        let items = self.selected_photos().into_iter().map(|id| Item::from_app(self, id)).collect();
        self.export_items(settings, items, cx);
    }

    fn export_items(&mut self, settings: ExportSettings, items: Vec<Item>, cx: &mut Context<Self>) {
        if self.export_run.is_some() {
            self.show_notice("An export is already running", cx);
            return;
        }
        // Settings remembered or kept in a preset can name what isn't offered here.
        let mut settings = settings.offered();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        settings.video_preset.get_or_insert_with(|| crate::video::default_preset(&self.prefs));
        let path = export::presets_path();
        let mut presets = Presets::load(&path);
        presets.previous = Some(settings.clone());
        if let Err(e) = presets.save(&path) {
            self.show_notice(format!("Couldn't remember the export settings: {e}"), cx);
        }
        if items.is_empty() { return; }
        let count = items.len();
        let progress = Arc::new(export::Progress::default());
        progress.total.store(count, std::sync::atomic::Ordering::Relaxed);
        let activity = self.start_activity("Export", crate::activity::Meter::Files(progress.clone()), cx);
        let result: Arc<Mutex<Option<Report>>> = Arc::new(Mutex::new(None));
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let (action_source, action_generation) = (self.source.clone(), self.generation);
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
                        this.update(cx, |this, cx| {
                            #[cfg(any(target_os = "macos", target_os = "linux"))]
                            let ids = if !report.cancelled && action_generation == this.generation {
                                report.written_photos.clone()
                            } else {
                                Vec::new()
                            };
                            this.finish_export(&settings, report, activity, cx);
                            #[cfg(any(target_os = "macos", target_os = "linux"))]
                            this.trigger_action(crate::actions::Trigger::Export, ids, action_source, cx);
                        }).ok();
                        return;
                    }
                }
            }
        });
        self.export_run = Some(ExportRun { progress, _task: task });
        cx.notify();
    }

    fn finish_export(&mut self, settings: &ExportSettings, report: Report, activity: Option<crate::activity::Id>, cx: &mut Context<Self>) {
        self.export_run = None;
        let n = report.written.len();
        let photos = |n: usize| if n == 1 { "1 photo".to_string() } else { format!("{n} photos") };
        let written = match (n - report.written_clips, report.written_clips) {
            (_, 0) => photos(n),
            (0, 1) => "1 clip".into(),
            (0, clips) => format!("{clips} clips"),
            (stills, 1) => format!("{} and 1 clip", photos(stills)),
            (stills, clips) => format!("{} and {clips} clips", photos(stills)),
        };
        let mut text = match &report.stopped {
            _ if report.cancelled => format!("Export cancelled after {written}"),
            Some(NotTaken::Declined) => format!("Export stopped: {} saved, the next was declined", photos(n)),
            Some(NotTaken::Refused(why)) => format!("Export stopped after {}: {why}", photos(n)),
            // Handed back, each file went wherever it was saved: there is no folder to name.
            None if !host::FILES => format!("Exported {written}"),
            None => format!("Exported {written} to {}", settings.destination().display()),
        };
        if report.skipped > 0 {
            text.push_str(&format!("; skipped {} already there", report.skipped));
        }
        if report.private_locations_stripped > 0 {
            text.push_str(&format!(" · private location removed from {}", photos(report.private_locations_stripped)));
        }
        if report.from_smart_previews > 0 {
            // Their originals were offline, so they are no larger than a smart preview.
            text.push_str(&format!(
                "; {} from smart previews (at most {} px)",
                report.from_smart_previews,
                crate::smart_preview::EDGE
            ));
        }
        if activity.is_some() {
            let output = (host::FILES && n > 0).then(|| settings.destination());
            self.finish_activity(activity, text, report.failed, output, cx);
        } else {
            match report.failed.as_slice() {
                [] => {}
                [failure, rest @ ..] => {
                    text.push_str(&format!(" · {} failed: {}", failure.subject, failure.reason));
                    if !rest.is_empty() { text.push_str(&format!(" · {} more failed", rest.len())); }
                }
            }
            self.show_notice(text, cx);
        }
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

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod defaults_tests {
    use super::*;
    use crate::{album::output, export::PresetPurpose, settings::*};
    use gpui_pre::{AppContext, TestAppContext};

    #[gpui::test]
    fn settings_export_defaults_reach_the_dialog_copy_recipes_and_new_albums(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Export destination");
        let watermark = dir.path().join("watermark.png");
        image::RgbaImage::from_pixel(4, 2, image::Rgba([255, 255, 255, 255])).save(&watermark).unwrap();
        let mut catalog = crate::catalog::Catalog::sample();
        let existing = catalog.create_album("Existing album", None, &[0]);
        cx.update(crate::init);
        let (app, visual) = cx.add_window_view(|window, cx| {
            Laika::with_test_catalog(catalog, dir.path().join("studio.sqlite"), window, cx)
        });
        app.update(visual, |app, cx| {
            assert!(app.change_preferences(cx, |prefs| {
                prefs.set(&EXPORT_PRESET, Some("Email".into()));
                prefs.set(&EXPORT_COLOR_SPACE, Some(ColorSpace::DisplayP3));
                prefs.set(&EXPORT_FOLDER, Some(folder.clone()));
                prefs.set(&EXPORT_AFTER, Some("open".into()));
                prefs.set(&EXPORT_AFTER_APP, Some(PathBuf::from("/usr/bin/true")));
                prefs.set(&EXPORT_WATERMARK, Some("image".into()));
                prefs.set(&EXPORT_WATERMARK_IMAGE, Some(watermark.clone()));
                prefs.set(&EXPORT_STRIP_LOCATION, Some(false));
                prefs.set(&SAVE_COPY_PRESET, Some("Print TIFF (16-bit)".into()));
                prefs.set(&CLIPBOARD_PRESET, Some("Web 2048".into()));
                prefs.set(&ALBUM_ENCODING_PRESET, Some("Small and fast".into()));
            }));
        });
        let presets = Presets {
            previous: Some(ExportSettings { file_type: FileType::Png, ..Default::default() }),
            ..Default::default()
        };
        let panel = visual.update(|_, cx| {
            let initial = app.read(cx).initial_export_settings(&presets);
            cx.new(|cx| ExportPanel::new(app.downgrade(), 1, 0, presets.clone(), initial, cx))
        });
        visual.update(|_, cx| {
            let panel = panel.read(cx);
            assert_eq!(panel.chosen.as_ref().unwrap().name, "Email");
            let settings = panel.collect(cx);
            assert_eq!(settings.file_type, FileType::Jpeg);
            assert_eq!(settings.color_space, ColorSpace::DisplayP3);
            assert_eq!(settings.folder, folder);
            assert_eq!(settings.after, After::OpenIn);
            assert_eq!(settings.open_app.as_deref(), Some(std::path::Path::new("/usr/bin/true")));
            assert_eq!(settings.watermark, Watermark::Image(watermark.clone()));
            assert!(!settings.strip_location);
            let app = app.read(cx);
            let save = app.copy_render_settings(PresetPurpose::SaveCopy, &presets);
            assert_eq!(save.file_type, FileType::Tiff);
            assert!(save.sixteen_bit);
            let clipboard = app.copy_render_settings(PresetPurpose::Clipboard, &presets);
            assert_eq!(clipboard.resize, Some(Resize::LongEdge(2048)));
        });
        let select_preset = |name: &str, visual: &mut gpui_pre::VisualTestContext| {
            visual.update(|_, cx| {
                let tree = panel.read(cx).tree.clone();
                tree.update(cx, |_, cx| cx.emit(tree::ActiveChanged(Some(format!("{PRESET}{name}")))));
            });
        };
        select_preset("Instagram Stories", visual);
        visual.update(|_, cx| {
            let settings = panel.read(cx).collect(cx);
            assert_eq!(settings.resize, Some(Resize::Dimensions(1080, 1920)));
            assert_eq!(settings.framing.ratio, crate::imaging::annotation::frame::Ratio::Story);
        });
        select_preset("Email", visual);
        visual.update(|_, cx| assert_eq!(panel.read(cx).collect(cx).framing, Default::default()));
        app.update(visual, |app, cx| {
            app.new_empty_album(cx);
            app.finish_collection_name("New album", cx);
            assert_eq!(app.catalog.albums.get(&existing).unwrap().output, output::Settings::default());
            let new = app.catalog.collections.iter().find(|collection| collection.name == "New album").unwrap();
            assert_eq!(app.catalog.albums.get(&new.id).unwrap().output, output::builtin_presets()[1].settings);
        });
    }
}
