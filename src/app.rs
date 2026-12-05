//! The Laika window: catalog state, background develop jobs, and the mkit controls that edit
//! them. The Library and Develop layouts live in `library.rs` and `develop.rs`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_pre::{
    App, AppContext, Bounds, Context, Entity, FocusHandle, FontWeight, IntoElement, KeyBinding,
    ListAlignment, ListState, Modifiers, Pixels, Render, RenderImage, ScrollStrategy, SharedString,
    Subscription, Task, UniformListScrollHandle, Window, actions, div, fill, point, prelude::*, px,
    size,
};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::dialog::Dialog;
use mkit::tooltip::Tooltip;
use mkit::precision_slider::{self, PrecisionSlider};
use mkit::search_field::{SearchChanged, SearchField};
use mkit::segmented_control::{self, Item as Segment, SegmentedControl};
use mkit::select::{self, OptionItem, Select};
use mkit::slider::{self, Slider};
use mkit::tag_input::{Tag, TagInput, TagsChanged};
use mkit::text_field::{InputChanged, TextField};
use mkit::viewport::{PointerInput, TransformChanged, ViewTransform, Viewport};

use crate::assets::Icon;
use crate::catalog::{Catalog, Flag, Photo, PhotoId, Source, WHITE_BALANCE, load_source};
use crate::catalogs::CatalogPanel;
use crate::prefs::{self, Prefs};
use serde_json::{Value, json};
use crate::db::{self, Db};
use crate::review::Review;
use crate::save::{BackupSchedule, Store};
use crate::selection::{Click, Selection};
use mkit::inline_alert::InlineAlert;
use mkit::toast::Toast;
use crate::gallery::{GalleryLayout, MAX_ROW_HEIGHT, MIN_ROW_HEIGHT};
use crate::host;
use crate::timeline::{ScrubBounds, TimelineModel};
use crate::imaging::{ClipOverlay, Developed, Histogram, Param, Prepared, Settings, Show, auto_tone, develop, develop_to, mark_clipping};
use crate::importer::ImportView;
use crate::thumbs::Thumb;
use crate::ui::{self, MONO, icon, layout, palette, theme};

/// Long edge of the develop preview, in source pixels.
const DEVELOP_EDGE: u32 = 1800;

pub const KEY_CONTEXT: &str = "Laika";

actions!(
    laika,
    [
        ShowLibrary,
        ShowGallery,
        ShowTimeline,
        ShowLoupe,
        ToggleCropTool,
        CycleCropGuides,
        ShowCompare,
        ShowSurvey,
        ToggleZoom,
        CycleInfo,
        CycleLights,
        FullScreenPreview,
        OtherPane,
        RemoveFromSurvey,
        ExitGallery,
        OpenSelected,
        LargerPhotos,
        SmallerPhotos,
        ToggleFullScreen,
        ShowDevelop,
        ToggleBefore,
        Rate0,
        Rate1,
        Rate2,
        Rate3,
        Rate4,
        Rate5,
        TogglePick,
        Unpick,
        Reject,
        LabelRed,
        LabelYellow,
        LabelGreen,
        LabelBlue,
        DeleteRejected,
        ToggleQuickCollection,
        NextPhoto,
        PreviousPhoto,
        PhotoAbove,
        PhotoBelow,
        Undo,
        Redo,
        CopySettings,
        PasteSettings,
        SyncSettings,
        PasteFromPrevious,
        ToggleAutoSync,
        MatchExposures,
        ResetSettings,
        AutoTone,
        AutoWhiteBalance,
        ToggleWhitePicker,
        ToggleReferenceView,
        ToggleSoftProofing,
        ToggleGamutWarning,
        ToggleMasking,
        Find,
        ToggleFilters,
        OpenCatalogs,
        StartImport,
        CancelImport,
        Quit,
        Import,
        Export,
        EditIn,
        ExportWithPrevious,
        NewSnapshot,
        NewPreset,
        CreateVirtualCopy,
        ToggleClipping,
        ToggleCurveTarget,
        SaveMetadata,
        ReadMetadata,
        SelectAll,
        Deselect,
        ExtendNext,
        ExtendPrevious,
        RemoveFromCollection,
    ]
);

pub fn key_bindings() -> Vec<KeyBinding> {
    // Single keys only fire when no text input has focus.
    let plain = "Laika && !TextField && !TagInput && !SearchField && !ScrubbableNumberField && !Dialog && !ContextMenu";
    let all = Some(KEY_CONTEXT);
    vec![
        KeyBinding::new("g", ShowLibrary, Some(plain)),
        KeyBinding::new("j", ToggleClipping, Some(plain)),
        KeyBinding::new("shift-g", ShowGallery, Some(plain)),
        KeyBinding::new("t", ShowTimeline, Some(plain)),
        KeyBinding::new("escape", ExitGallery, Some(plain)),
        KeyBinding::new("enter", OpenSelected, Some(plain)),
        KeyBinding::new("=", LargerPhotos, Some(plain)),
        KeyBinding::new("-", SmallerPhotos, Some(plain)),
        KeyBinding::new("f", FullScreenPreview, Some(plain)),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, all),
        KeyBinding::new("d", ShowDevelop, Some(plain)),
        KeyBinding::new("e", ShowLoupe, Some(plain)),
        KeyBinding::new("r", ToggleCropTool, Some(plain)),
        KeyBinding::new("w", ToggleWhitePicker, Some(plain)),
        KeyBinding::new("shift-r", ToggleReferenceView, Some(plain)),
        KeyBinding::new("s", ToggleSoftProofing, Some(plain)),
        KeyBinding::new("shift-s", ToggleGamutWarning, Some(plain)),
        KeyBinding::new("shift-w", ToggleMasking, Some(plain)),
        KeyBinding::new("cmd-f", Find, all),
        KeyBinding::new("cmd-l", ToggleFilters, all),
        KeyBinding::new("o", CycleCropGuides, Some(plain)),
        KeyBinding::new("c", ShowCompare, Some(plain)),
        KeyBinding::new("n", ShowSurvey, Some(plain)),
        KeyBinding::new("z", ToggleZoom, Some(plain)),
        KeyBinding::new("space", ToggleZoom, Some(plain)),
        KeyBinding::new("i", CycleInfo, Some(plain)),
        KeyBinding::new("l", CycleLights, Some(plain)),
        KeyBinding::new("tab", OtherPane, Some(plain)),
        KeyBinding::new("/", RemoveFromSurvey, Some(plain)),
        KeyBinding::new("\\", ToggleBefore, Some(plain)),
        KeyBinding::new("0", Rate0, Some(plain)),
        KeyBinding::new("1", Rate1, Some(plain)),
        KeyBinding::new("2", Rate2, Some(plain)),
        KeyBinding::new("3", Rate3, Some(plain)),
        KeyBinding::new("4", Rate4, Some(plain)),
        KeyBinding::new("5", Rate5, Some(plain)),
        KeyBinding::new("p", TogglePick, Some(plain)),
        KeyBinding::new("u", Unpick, Some(plain)),
        KeyBinding::new("x", Reject, Some(plain)),
        KeyBinding::new("6", LabelRed, Some(plain)),
        KeyBinding::new("7", LabelYellow, Some(plain)),
        KeyBinding::new("8", LabelGreen, Some(plain)),
        KeyBinding::new("9", LabelBlue, Some(plain)),
        KeyBinding::new("cmd-backspace", DeleteRejected, Some(plain)),
        KeyBinding::new("b", ToggleQuickCollection, Some(plain)),
        KeyBinding::new("right", NextPhoto, Some(plain)),
        KeyBinding::new("left", PreviousPhoto, Some(plain)),
        KeyBinding::new("up", PhotoAbove, Some(plain)),
        KeyBinding::new("down", PhotoBelow, Some(plain)),
        KeyBinding::new("shift-right", ExtendNext, Some(plain)),
        KeyBinding::new("shift-left", ExtendPrevious, Some(plain)),
        KeyBinding::new("cmd-a", SelectAll, Some(plain)),
        KeyBinding::new("cmd-d", Deselect, Some(plain)),
        KeyBinding::new("backspace", RemoveFromCollection, Some(plain)),
        KeyBinding::new("cmd-z", Undo, Some(plain)),
        KeyBinding::new("cmd-shift-z", Redo, Some(plain)),
        KeyBinding::new("cmd-shift-c", CopySettings, all),
        KeyBinding::new("cmd-shift-v", PasteSettings, all),
        KeyBinding::new("cmd-shift-s", SyncSettings, all),
        KeyBinding::new("alt-cmd-v", PasteFromPrevious, all),
        KeyBinding::new("alt-cmd-shift-a", ToggleAutoSync, all),
        KeyBinding::new("alt-shift-cmd-m", MatchExposures, all),
        KeyBinding::new("cmd-shift-r", ResetSettings, all),
        // Lightroom's own: ⌘U is Auto tone and ⇧⌘U Auto white balance.
        KeyBinding::new("cmd-u", AutoTone, all),
        KeyBinding::new("cmd-shift-u", AutoWhiteBalance, all),
        KeyBinding::new("cmd-shift-i", Import, all),
        KeyBinding::new("cmd-shift-o", OpenCatalogs, all),
        KeyBinding::new("cmd-q", Quit, all),
        KeyBinding::new("cmd-enter", StartImport, all),
        KeyBinding::new("cmd-.", CancelImport, all),
        KeyBinding::new("cmd-shift-e", Export, all),
        KeyBinding::new("cmd-e", EditIn, all),
        KeyBinding::new("cmd-alt-shift-e", ExportWithPrevious, all),
        KeyBinding::new("cmd-n", NewSnapshot, all),
        KeyBinding::new("cmd-shift-n", NewPreset, all),
        KeyBinding::new("cmd-'", CreateVirtualCopy, all),
        KeyBinding::new("cmd-s", SaveMetadata, all),
        KeyBinding::new("cmd-alt-r", ReadMetadata, all),
        KeyBinding::new("alt-shift-cmd-t", ToggleCurveTarget, all),
    ]
    .into_iter()
    .chain(curve_key_bindings())
    .collect()
}

/// The curve editor's keys for a selected point. Its own defaults also take Tab, L and S, which
/// are Laika's.
fn curve_key_bindings() -> Vec<KeyBinding> {
    use mkit::curve_editor::{
        DeletePoint, FineDown, FineLeft, FineRight, FineUp, KEY_CONTEXT, NudgeDown, NudgeLeft, NudgeRight, NudgeUp,
    };
    let context = Some(KEY_CONTEXT);
    vec![
        KeyBinding::new("left", NudgeLeft, context),
        KeyBinding::new("right", NudgeRight, context),
        KeyBinding::new("up", NudgeUp, context),
        KeyBinding::new("down", NudgeDown, context),
        KeyBinding::new("shift-left", FineLeft, context),
        KeyBinding::new("shift-right", FineRight, context),
        KeyBinding::new("shift-up", FineUp, context),
        KeyBinding::new("shift-down", FineDown, context),
        KeyBinding::new("delete", DeletePoint, context),
        KeyBinding::new("backspace", DeletePoint, context),
    ]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Module {
    Library,
    Develop,
}

/// How the Library shows photos.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LibraryView {
    Grid,
    /// Chromeless, edge to edge.
    Gallery,
    /// Grouped by day, with a date scrubber on the right.
    Timeline,
    /// The active photo, large.
    Loupe,
    /// A select and a candidate side by side, zoomed together.
    Compare,
    /// The selected photos, tiled.
    Survey,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    CaptureTime,
    FileName,
    Rating,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Zoom {
    Fit,
    Fill,
    /// A fixed ratio of image pixels to screen pixels, e.g. 1:1.
    Ratio(u8),
    Free,
}

impl Zoom {
    pub fn label(self) -> &'static str {
        match self {
            Zoom::Fit => "Fit",
            Zoom::Fill => "Fill",
            Zoom::Ratio(1) => "1:1",
            Zoom::Ratio(_) => "3:1",
            Zoom::Free => "Zoom",
        }
    }
}

/// What the loupe painter needs. It is shared with the mkit `Viewport` painter closure, which
/// runs during paint without access to the app.
#[derive(Default)]
pub struct Loupe {
    pub image: RefCell<Option<Arc<RenderImage>>>,
    pub before: RefCell<Option<Arc<RenderImage>>>,
    pub show_before: Cell<bool>,
    pub content: Cell<(f32, f32)>,
    pub zoom: Cell<Option<Zoom>>,
    pub bounds: Cell<Option<Bounds<Pixels>>>,
    pub scale_factor: Cell<f32>,
    /// Full-resolution tiles over the preview when zoomed in.
    pub layer: RefCell<crate::zoom::TileLayer>,
    /// The Navigator's thumbnail, for clicks on it.
    pub nav_bounds: Cell<Option<Bounds<Pixels>>>,
    /// What is under the white balance picker, painted beside the pointer.
    pub picker: RefCell<Option<crate::white_picker::Readout>>,
    /// The paper a soft proof sits on: painted behind the photo in place of the dark surround.
    pub paper: Cell<Option<gpui_pre::Hsla>>,
    /// The masking tool's handles and brush outline, painted over the photo.
    pub marks: RefCell<Option<crate::masks_panel::Marks>>,
}

impl Loupe {
    /// The transform Fit and Fill imply for a viewport of `size`.
    pub fn live_transform(&self, size: gpui_pre::Size<Pixels>) -> Option<ViewTransform> {
        let (cw, ch) = self.content.get();
        let (vw, vh) = (f32::from(size.width), f32::from(size.height));
        let content = point(cw, ch);
        match self.zoom.get()? {
            Zoom::Fit => ViewTransform::fitted(content, point(vw, vh), 24.0),
            Zoom::Fill => {
                let scale = (vw / cw).max(vh / ch);
                Some(ViewTransform {
                    scale,
                    offset_x: (vw - cw * scale) / 2.0,
                    offset_y: (vh - ch * scale) / 2.0,
                })
            }
            _ => None,
        }
    }

    fn paint(&self, bounds: Bounds<Pixels>, transform: ViewTransform, window: &mut Window) {
        if self.bounds.replace(Some(bounds)).map(|b| b.size) != Some(bounds.size) {
            // A resize changes what Fit means; render again so the owner syncs the viewport.
            // A refresh asked for while painting is lost; ask for one after this frame.
            window.on_next_frame(|window, _| window.refresh());
        }
        self.scale_factor.set(window.scale_factor());
        let t = self.live_transform(bounds.size).unwrap_or(transform);
        if let Some(paper) = self.paper.get() {
            window.paint_quad(fill(bounds, paper));
        }
        let image = if self.show_before.get() { self.before.borrow().clone() } else { None }
            .or_else(|| self.image.borrow().clone());
        let Some(image) = image else { return };
        let (cw, ch) = self.content.get();
        let origin = t.world_to_screen(point(0.0, 0.0));
        let rect = Bounds::new(
            point(bounds.origin.x + px(origin.x), bounds.origin.y + px(origin.y)),
            size(px(cw * t.scale), px(ch * t.scale)),
        );
        // A soft drop shadow, as the design's large shadow token. (Not on paper: a print has none.)
        let shadows: &[(f32, f32)] = if self.paper.get().is_some() { &[] } else { &[(14.0, 0.06), (8.0, 0.1), (4.0, 0.16), (1.5, 0.22)] };
        for &(spread, alpha) in shadows {
            let shadow = Bounds::new(
                point(rect.origin.x - px(spread), rect.origin.y - px(spread) + px(4.0)),
                size(rect.size.width + px(spread * 2.0), rect.size.height + px(spread * 2.0)),
            );
            window.paint_quad(
                fill(shadow.intersect(&bounds), gpui_pre::black().opacity(alpha))
                    .corner_radii(px(spread)),
            );
        }
        let _ = window.paint_image(bounds, rect, Default::default(), image, 0, false);
        if !self.show_before.get() {
            self.layer.borrow().paint(bounds, t, window);
        }
    }
}

/// The develop preview of the selected photo.
#[derive(Default)]
pub struct Preview {
    pub photo: Option<PhotoId>,
    pub prepared: Option<Arc<Prepared>>,
    /// The loupe image's pixels (BGRA) without clipping marks, kept while marks are shown.
    pub clean: Option<Arc<Vec<u8>>>,
    /// The photo without the mixer, in colour, while the mixer's targeted adjustment tool is on.
    pub mixer_reference: Option<crate::color_mixer::MixerReference>,
    pub histogram: Histogram,
    /// The colour space the loupe's image was developed into: the display's, or a proof's.
    pub space: crate::imaging::space::Target,
    pub before_ready: bool,
    /// The photo's file was saved by another app: its source is read again, not reused.
    pub reload: bool,
    dirty: bool,
    running: bool,
    task: Option<Task<()>>,
}

struct DevelopResult {
    generation: u64,
    id: PhotoId,
    settings: Settings,
    /// What the loupe was developed with (the crop tool shows the photo uncropped).
    view: Settings,
    /// The clipping marks painted on it.
    clip: ClipOverlay,
    /// The photo, or the sharpening mask in its place.
    show: Show,
    /// The soft proof it was put through.
    pass: Option<crate::soft_proof::Pass>,
    /// The colour space it was developed into.
    space: crate::imaging::space::Target,
    outcome: Result<DevelopOutput, String>,
}

struct DevelopOutput {
    /// The camera's As-shot white, when the decoder read one (RAW).
    as_shot: Option<(f32, f32)>,
    prepared: Arc<Prepared>,
    main: Developed,
    /// The main image's pixels before clipping marks were painted on it, when they were.
    clean: Option<Vec<u8>>,
    /// The mixer tool's reference, with the settings it was developed with.
    reference: Option<(Settings, Developed)>,
    before: Option<Developed>,
    thumb: Option<Developed>,
}

pub struct Laika {
    pub catalog: Catalog,
    pub module: Module,
    pub library_view: LibraryView,
    pub gallery: Option<GalleryLayout>,
    pub gallery_row_height: f32,
    pub gallery_scroll: UniformListScrollHandle,
    pub gallery_hint: bool,
    gallery_hint_task: Option<Task<()>>,
    pub timeline: Option<TimelineModel>,
    pub timeline_list: ListState,
    pub scrub_bounds: ScrubBounds,
    pub scrub_hover: Option<f32>,
    pub scrubbing: bool,
    /// Scroll to the selection once the current view has laid out (its layout is built lazily).
    pub reveal_pending: bool,
    /// The active ("most selected") photo: the one the inspector, Develop and the loupe show.
    pub selected: PhotoId,
    /// Every selected photo; always includes `selected`.
    pub selection: Selection,
    pub previous_selection: Option<PhotoId>,
    pub source: Source,
    /// The Library filter: what the filter bar's modes let through.
    pub filter: crate::filter::LibraryFilter,
    /// The filter bar's controls, saved presets and lock.
    pub filter_bar: crate::filter_bar::FilterBar,
    pub sort: Sort,
    pub columns: usize,
    pub before: bool,
    pub basic_open: bool,
    pub effects_open: bool,
    pub open_panels: Vec<&'static str>,
    pub zoom: Zoom,
    /// Copied settings and the groups chosen to paste.
    pub clipboard: Option<(crate::sync_settings::Copied, Vec<crate::sync_settings::Group>)>,
    /// The Copy / Sync Settings dialog.
    pub sync_dialog: Option<(Entity<Dialog>, Subscription)>,
    /// The Export dialog.
    pub export_dialog: Option<(Entity<Dialog>, Subscription)>,
    /// The snapshot-name and clear-history dialogs.
    pub history_dialog: Option<(Entity<Dialog>, Subscription)>,
    /// The smart collection editor: its dialog and the rules being built in it.
    pub smart_editor: Option<(Entity<Dialog>, Entity<crate::smart_editor::SmartEditor>, Subscription)>,
    /// The right-click menu on a history step or snapshot.
    pub context_menu: Option<crate::history::MenuState>,
    /// The Navigator's preview of the step or snapshot under the pointer.
    pub hover: crate::history::HoverPreview,
    pub history_scroll: UniformListScrollHandle,
    /// The export running in the background, if any.
    pub export_run: Option<crate::export_dialog::ExportRun>,
    /// Auto Sync: edits to the active photo go to every selected photo.
    pub auto_sync: bool,
    /// The active photo's settings when Auto Sync last looked.
    pub auto_sync_base: Option<(PhotoId, Settings)>,
    /// The catalog database; `None` when it couldn't be opened (the reason is in `save_error`).
    pub db: Option<Store>,
    pub catalog_path: PathBuf,
    pub prefs: Prefs,
    /// False when `LAIKA_CATALOG` chose the catalog, so test runs leave preferences alone.
    pub prefs_enabled: bool,
    /// Bumped when another catalog opens; background jobs from an older generation are dropped.
    pub generation: u64,
    /// The selection and view last written to the catalog.
    pub saved_ui: Option<Value>,
    pub catalog_dialog: Option<(Entity<Dialog>, Entity<CatalogPanel>, Subscription)>,
    /// The Delete Rejected Photos confirmation.
    pub reject_dialog: Option<(Entity<Dialog>, Subscription)>,
    /// The Loupe, Compare and Survey views.
    pub review: Review,
    /// The crop tool, while it's open.
    pub crop_tool: Option<crate::crop::CropTool>,
    /// Renders full-resolution tiles for Develop's loupe.
    pub tile_workers: Option<crate::zoom::TileWorkers>,
    /// The ratio a click or Z returns to from Fit.
    pub last_ratio: u8,
    /// Where a press on Develop's loupe started, to tell a click from a drag.
    pub loupe_press: Option<gpui_pre::Point<Pixels>>,
    /// Develop's histogram, with its draggable tone regions and clipping toggles.
    pub histogram_view: Entity<mkit::histogram::InteractiveHistogram>,
    /// The region being dragged in the histogram, and its slider's value when the drag began.
    pub histogram_drag: Option<(Param, f32)>,
    /// Which clipped pixels the loupe paints (J, or the histogram's indicators).
    pub clip_overlay: ClipOverlay,
    /// The developed RGB under the pointer in the loupe.
    pub pixel_readout: Option<[u8; 3]>,
    /// The Tone curve panel: its graph and controls.
    pub curve: crate::tone_curve::ToneCurvePanel,
    /// The Color mixer (and B&W mix) panel.
    pub mixer: crate::color_mixer::MixerPanel,
    /// The Color grading panel.
    pub grading: crate::color_grading::GradingPanel,
    /// The Detail panel: its switch, its 1:1 preview and the mask preview.
    pub detail: crate::detail_panel::DetailPanel,
    /// ⌥ is held: moving Masking shows the sharpening mask.
    pub alt_down: bool,
    /// The Lens corrections and Transform panels, and Guided Upright's tool.
    pub lens_panel: crate::lens_panel::LensPanel,
    /// The lens profile database has been read (in the background, after launch).
    pub lens_database_ready: bool,
    /// The profile browser, and the Effects and Calibration panels' controls.
    pub look: crate::look_panels::LookPanel,
    /// The white balance picker and its options.
    pub picker: crate::white_picker::WhitePicker,
    /// Reference view: the photo pinned beside the loupe.
    pub reference: crate::reference::ReferenceView,
    /// Soft proofing: the output profile the loupe is showing the photo through.
    pub proof: crate::soft_proof::SoftProof,
    /// Edit In: the external editors, the dialog, and the files out with an editor.
    pub edit_in: crate::edit_in::EditIn,
    /// The masking tool: what is selected, the brush, the overlay and the panel's controls.
    pub masking: crate::masking::Masking,
    /// What found masks (subject, sky, people…) are waiting for, and the searches under way.
    pub finder: crate::mask_finder::Finder,
    /// The display the window is on, whose profile photos are painted for (L29).
    pub display: crate::display::Shown,
    /// The Folders panel: its tree, the disks, and what was last found missing.
    pub folders_panel: crate::folders_panel::FoldersPanel,
    /// The Collections panel: which sets are folded, and what its dialog is asking.
    pub collections_panel: crate::collections::CollectionsPanel,
    /// The targeted adjustment tool that's on, if any: drags on the photo go to its panel.
    pub target: Option<crate::target::TargetTool>,
    /// Smart previews: what the active photo is edited from, and builds under way.
    pub smart: crate::smart_preview::SmartPreviews,
    /// Photos changed since the last write, and whether catalog-level state changed.
    pub dirty: HashSet<PhotoId>,
    pub catalog_dirty: bool,
    pub save_error: Option<String>,
    /// A background write is running.
    pub writing: bool,
    /// View state waiting to be written.
    pub pending_ui: Option<Value>,
    pub last_saved: Option<chrono::DateTime<chrono::Local>>,
    pub retry_task: Option<Task<()>>,
    pub failure_alert: Option<(String, Entity<InlineAlert>, Subscription)>,
    pub toasts: Vec<(Entity<Toast>, Subscription)>,
    pub backup_schedule: BackupSchedule,
    /// The catalog setting "Automatically write changes into XMP".
    pub auto_write_xmp: bool,
    /// Photos whose metadata is being written to their files, and ones to write again after.
    pub xmp_writing: HashSet<PhotoId>,
    pub xmp_rewrite: HashSet<PhotoId>,
    /// A check of every file for outside changes is running.
    pub xmp_checking: bool,
    /// Quit work already ran (it can be reached from both ⌘Q and closing the window).
    pub quit_done: bool,
    pub thumbs: HashMap<PhotoId, Thumb>,
    pub thumb_queue: VecDeque<PhotoId>,
    pub thumb_pending: HashSet<PhotoId>,
    pub thumb_failed: HashMap<PhotoId, String>,
    /// Thumbnails being made from a file that has since been saved over.
    pub thumb_stale: HashSet<PhotoId>,
    /// The frame each thumbnail was last shown in, for eviction and for skipping stale requests.
    pub thumb_seen: HashMap<PhotoId, u64>,
    pub thumb_workers: usize,
    pub frame: u64,
    pub grid_scroll: UniformListScrollHandle,
    pub import_dialog: Option<(Entity<mkit::sheet::Sheet>, Entity<ImportView>, Subscription)>,
    pub importing: bool,
    /// Following the catalog's Photos library, when it has one to follow.
    pub photos_sync: crate::photos_sync::PhotosSync,
    pub preview_error: Option<String>,
    pub preview: Preview,
    pub loupe: Rc<Loupe>,
    pub focus: FocusHandle,

    pub module_nav: Entity<SegmentedControl>,
    pub treatment: Entity<SegmentedControl>,
    pub sliders: Vec<(Param, Entity<PrecisionSlider>)>,
    pub white_balance: Entity<Select>,
    /// Whether the White balance menu currently lists the RAW presets.
    white_balance_raw: bool,
    white_balance_subscription: Option<Subscription>,
    pub viewport: Entity<Viewport>,
    pub search: Entity<SearchField>,
    pub sort_select: Entity<Select>,
    pub thumb_size: Entity<Slider>,
    pub quick_preset: Entity<Select>,
    /// Replaces the first subscription when the preset list changes and the Select is rebuilt.
    pub quick_preset_subscription: Option<Subscription>,
    /// The person's develop presets, groups and favourites.
    pub presets: crate::presets::PresetStore,
    /// How strongly the preset behind the current history step is applied.
    pub preset_amount: Entity<PrecisionSlider>,
    /// The New / Rename preset and group dialogs.
    pub preset_dialog: Option<(Entity<Dialog>, Subscription)>,
    pub keywords: Entity<TagInput>,
    pub title_field: Entity<TextField>,
    pub caption_field: Entity<TextField>,

    viewport_subscription: Option<[Subscription; 2]>,
    flush_task: Option<Task<()>>,
    pub(crate) tasks: Vec<Task<()>>,
    pub(crate) _subscriptions: Vec<Subscription>,
}

impl Laika {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (prefs, prefs_enabled) = match crate::app_paths::catalog_override() {
            Some(_) => (Prefs::default(), false),
            None => (Prefs::load(&prefs::default_path()), true),
        };
        let (db, catalog, catalog_path, save_error) = open_catalog(&prefs);
        let edit_in = crate::edit_in::EditIn::new(&prefs);
        let selected = catalog.photos().first().map_or(0, |p| p.id);
        let ui = db.as_ref().and_then(Db::load_ui);
        let backup_schedule =
            BackupSchedule::from_id(&db.as_ref().and_then(|db| db.meta("backup_schedule")).unwrap_or_default());
        let db: Option<Store> = db.map(|db| Arc::new(Mutex::new(db)));
        let settings = catalog.photos().first().map(|p| p.settings).unwrap_or_default();
        let loupe = Rc::new(Loupe::default());
        loupe.zoom.set(Some(Zoom::Fit));
        loupe.content.set((DEVELOP_EDGE as f32, (DEVELOP_EDGE * 2 / 3) as f32));
        loupe.scale_factor.set(window.scale_factor());

        let module_nav = cx.new(|_| {
            SegmentedControl::controlled(
                "Modules",
                vec![
                    Segment::new("library", "Library").tooltip("Library  G"),
                    Segment::new("develop", "Develop").tooltip("Develop  D"),
                ],
                Some("develop".into()),
            )
        });
        let treatment = cx.new(|_| {
            SegmentedControl::controlled(
                "Treatment",
                vec![Segment::new("color", "Color"), Segment::new("bw", "Black & white")],
                Some(if settings.bw { "bw" } else { "color" }.into()),
            )
        });
        // Start the GPU pipeline now (half a second of compiling), so the first photo doesn't wait for it.
        cx.background_executor()
            .spawn(async {
                let found = crate::imaging::gpu::open().await;
                // (In a browser this is the one place it is said: there is no log file there.)
                log::info!("develops run on {}", if found { "the GPU" } else { "the CPU: no GPU was given" });
            })
            .detach();
        let (histogram_view, histogram_subscriptions) = crate::histogram::new_view(cx);
        let (curve, curve_subscriptions) = crate::tone_curve::new_panel(cx);
        let (mixer, mixer_subscriptions) = crate::color_mixer::new_panel(cx);
        let (grading, grading_subscriptions) = crate::color_grading::new_panel(cx);
        let (detail, detail_subscriptions) = crate::detail_panel::new_panel(cx);
        let (lens_panel, lens_subscriptions) = crate::lens_panel::new_panel(cx);
        let (look, look_subscriptions) = crate::look_panels::new_panel(cx);
        let (picker, picker_subscriptions) = crate::white_picker::new_picker(cx);
        let (proof, proof_subscriptions) = crate::soft_proof::new_proof(cx);
        let (mask_controls, mask_subscriptions) = crate::masks_panel::new_controls(cx);
        let sliders = Param::ALL
            .iter()
            .map(|&param| {
                let (min, max, step) = param.range();
                let value = settings.get(param) as f64;
                let slider = cx.new(|_| {
                    // A mixer slider is named in full ("Blue luminance"): its label is only the colour.
                    let name = if matches!(param, Param::Mix(..)) { param.history_label() } else { param.label() };
                    let name = if matches!(param, Param::Grade(..)) { param.history_label() } else { name };
                    let slider = PrecisionSlider::controlled(name, value, min, max, step)
                        .reset_value(param.default_value() as f64)
                        .bipolar(param.bipolar());
                    // The scale the slider runs along, where it has one.
                    match param {
                        Param::Temp => slider.track_gradient(gpui_pre::rgb(0x4f7fd6), gpui_pre::rgb(0xd9c34a)),
                        Param::Tint => slider.track_gradient(gpui_pre::rgb(0x5fb85f), gpui_pre::rgb(0xc95fc0)),
                        Param::Mix(mix, band) => {
                            let (from, to) = crate::color_mixer::track(mix, band);
                            slider.track_gradient(from, to)
                        }
                        Param::Grade(_, crate::imaging::grading::Part::Luminance) => {
                            slider.track_gradient(gpui_pre::hsla(0.0, 0.0, 0.15, 1.0), gpui_pre::hsla(0.0, 0.0, 0.85, 1.0))
                        }
                        _ => slider,
                    }
                });
                (param, slider)
            })
            .collect::<Vec<_>>();
        let first_raw = catalog.photos().first().is_some_and(|p| p.as_shot.is_some());
        let white_balance = white_balance_select(first_raw, cx);
        let viewport = Self::make_viewport(&loupe, cx);
        let (filter_bar, filter_subscriptions) = crate::filter_bar::new_bar(cx);
        let folders_panel = crate::folders_panel::new_panel(window, cx);
        let search = cx.new(|_| {
            SearchField::new("Search photos")
                .placeholder("Search by keyword or file name")
                .debounce(Duration::from_millis(120))
        });
        let sort_select = cx.new(|_| {
            Select::controlled(
                "Sort",
                vec![
                    OptionItem::new("capture", "Capture time"),
                    OptionItem::new("name", "File name"),
                    OptionItem::new("rating", "Rating"),
                ],
                Some("capture".into()),
            )
        });
        let thumb_size = cx.new(|_| Slider::controlled("Thumbnails", vec![4.0], 1.0, 8.0, 1.0));
        let presets = crate::presets::PresetStore::load(&crate::presets::presets_path());
        let mut preset_options = vec![OptionItem::new("default", "Default settings")];
        preset_options.extend(presets.all().into_iter().map(|p| OptionItem::new(p.id, p.name)));
        let preset_amount = cx.new(|_| PrecisionSlider::controlled("Preset amount", 100.0, 0.0, 200.0, 1.0).reset_value(100.0));
        let quick_preset = cx.new(|_| Select::controlled("Preset", preset_options, Some("default".into())));
        let keywords = cx.new(|_| {
            TagInput::new("Keywords").placeholder("Add keyword").validator(|value| {
                (value.len() > 40).then(|| "Keywords are at most 40 characters".to_string())
            })
        });
        let title_field = cx.new(|cx| TextField::new(cx).with_placeholder("Add a title"));
        let caption_field = cx.new(|cx| TextField::new(cx).with_placeholder("Add a caption"));

        let mut subscriptions = vec![
            cx.subscribe(&module_nav, |this, _, e: &segmented_control::ValueChanged, cx| {
                let module = if e.0.as_deref() == Some("library") { Module::Library } else { Module::Develop };
                this.set_module(module, cx);
            }),
            cx.subscribe(&treatment, |this, _, e: &segmented_control::ValueChanged, cx| {
                let bw = e.0.as_deref() == Some("bw");
                this.edit(cx, |photo| {
                    if photo.settings.bw != bw {
                        photo.settings.bw = bw;
                        photo.record("treatment", "Treatment", if bw { "B&W" } else { "Color" });
                    }
                });
            }),

            cx.subscribe(&search, |this, _, e: &SearchChanged, cx| {
                this.filter_text_typed(&e.query, cx);
            }),
            cx.subscribe(&sort_select, |this, select, e: &select::ValueChanged, cx| {
                this.sort = match e.0.as_deref() {
                    Some("name") => Sort::FileName,
                    Some("rating") => Sort::Rating,
                    _ => Sort::CaptureTime,
                };
                select.update(cx, |s, cx| s.set_value(e.0.clone(), cx));
                cx.notify();
            }),
            cx.subscribe(&thumb_size, |this, slider, e: &slider::ChangeRequested, cx| {
                let v = e.0.first().copied().unwrap_or(5.0);
                // Bigger thumbnails, fewer columns.
                this.columns = (10.0 - v).round().clamp(2.0, 9.0) as usize;
                slider.update(cx, |s, cx| s.set_value(vec![v], cx));
                cx.notify();
            }),
            cx.subscribe(&preset_amount, |this, slider, e: &precision_slider::ChangeRequested, cx| {
                slider.update(cx, |s, cx| s.set_value(e.0, cx));
                this.set_preset_amount(e.0 as f32 / 100.0, cx);
            }),
            cx.subscribe(&quick_preset, |this, select, e: &select::ValueChanged, cx| {
                let id = e.0.clone().unwrap_or_default();
                this.apply_preset(&id, cx);
                select.update(cx, |s, cx| s.set_value(Some(id), cx));
            }),
            cx.subscribe(&keywords, |this, _, e: &TagsChanged, cx| {
                let tags: Vec<String> = e.tags.iter().map(|t| t.value.clone()).collect();
                this.set_keywords(tags, cx);
            }),
            cx.subscribe(&title_field, |this, _, e: &InputChanged, cx| {
                this.photo_mut().title = e.0.clone();
                this.save_now(cx);
                cx.notify();
            }),
            cx.subscribe(&caption_field, |this, _, e: &InputChanged, cx| {
                this.photo_mut().caption = e.0.clone();
                this.save_now(cx);
                cx.notify();
            }),
            // Write pending changes before the app exits.
            cx.on_app_quit(|this, _| {
                this.save_ui_state();
                this.quit_tasks();
                async {}
            }),
        ];
        subscriptions.extend(histogram_subscriptions);
        subscriptions.extend(curve_subscriptions);
        subscriptions.extend(mixer_subscriptions);
        subscriptions.extend(grading_subscriptions);
        subscriptions.extend(detail_subscriptions);
        subscriptions.extend(lens_subscriptions);
        subscriptions.extend(look_subscriptions);
        subscriptions.extend(picker_subscriptions);
        subscriptions.extend(proof_subscriptions);
        subscriptions.extend(mask_subscriptions);
        subscriptions.extend(filter_subscriptions);
        for (param, slider) in &sliders {
            let param = *param;
            subscriptions.push(cx.subscribe(
                slider,
                move |this, slider, e: &precision_slider::ChangeRequested, cx| {
                    let value = e.0 as f32;
                    slider.update(cx, |s, cx| s.set_value(e.0, cx));
                    // A lens correction or the transform reshapes the canvas a constrained crop sits on.
                    let geometry = (Param::LENS.contains(&param) || Param::TRANSFORM.contains(&param)).then(|| this.crop_warp());
                    this.photo_mut().set_param(param, value);
                    if let Some(before) = geometry {
                        this.refit_crop(&before);
                    }
                    // Moving Masking with ⌥ held shows what it masks.
                    if param == Param::SharpenMasking && this.alt_down {
                        this.detail.mask_preview = true;
                    }
                    if Param::WHITE_BALANCE.contains(&param) {
                        this.sync_white_balance(cx);
                    }
                    this.request_develop(cx);
                    cx.notify();
                },
            ));
        }

        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // Closing the window releases this view before the app quits, so run the quit work
        // (final write, scheduled backup) here as well as on ⌘Q.
        let closing = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            closing.update(cx, |this, _| this.quit_tasks()).ok();
            true
        });
        let timeline_list = ListState::new(0, ListAlignment::Top, px(600.0));
        // Repaint the scrubber's position marker as the timeline scrolls.
        let view = cx.entity().downgrade();
        timeline_list.set_scroll_handler(move |_, _, cx| {
            view.update(cx, |_, cx| cx.notify()).ok();
        });

        let review = Review::new(cx);
        let mut this = Self {
            catalog,
            module: Module::Develop,
            library_view: LibraryView::Grid,
            gallery: None,
            gallery_row_height: 220.0,
            gallery_scroll: UniformListScrollHandle::new(),
            gallery_hint: false,
            gallery_hint_task: None,
            timeline: None,
            timeline_list,
            scrub_bounds: Default::default(),
            scrub_hover: None,
            scrubbing: false,
            reveal_pending: false,
            selected,
            selection: Selection::single(selected),
            previous_selection: None,
            source: Source::All,
            filter: Default::default(),
            filter_bar,
            sort: Sort::CaptureTime,
            columns: 6,
            before: false,
            basic_open: true,
            effects_open: false,
            open_panels: Vec::new(),
            zoom: Zoom::Fit,
            clipboard: None,
            sync_dialog: None,
            export_dialog: None,
            history_dialog: None,
            smart_editor: None,
            context_menu: None,
            hover: Default::default(),
            history_scroll: UniformListScrollHandle::new(),
            export_run: None,
            auto_sync: false,
            auto_sync_base: None,
            db,
            catalog_path,
            prefs,
            prefs_enabled,
            generation: 0,
            saved_ui: None,
            catalog_dialog: None,
            reject_dialog: None,
            review,
            crop_tool: None,
            tile_workers: None,
            last_ratio: 1,
            loupe_press: None,
            histogram_view,
            histogram_drag: None,
            curve,
            mixer,
            grading,
            detail,
            alt_down: false,
            lens_panel,
            lens_database_ready: false,
            look,
            picker,
            reference: Default::default(),
            proof,
            edit_in,
            masking: crate::masking::Masking::new(mask_controls),
            finder: Default::default(),
            display: Default::default(),
            collections_panel: Default::default(),
            folders_panel,
            target: None,
            smart: Default::default(),
            clip_overlay: ClipOverlay::default(),
            pixel_readout: None,
            dirty: HashSet::new(),
            catalog_dirty: false,
            save_error,
            writing: false,
            pending_ui: None,
            last_saved: None,
            retry_task: None,
            failure_alert: None,
            toasts: Vec::new(),
            backup_schedule,
            auto_write_xmp: false,
            xmp_writing: HashSet::new(),
            xmp_rewrite: HashSet::new(),
            xmp_checking: false,
            quit_done: false,
            thumbs: HashMap::new(),
            thumb_queue: VecDeque::new(),
            thumb_pending: HashSet::new(),
            thumb_failed: HashMap::new(),
            thumb_stale: HashSet::new(),
            thumb_seen: HashMap::new(),
            thumb_workers: 0,
            frame: 0,
            grid_scroll: UniformListScrollHandle::new(),
            import_dialog: None,
            importing: false,
            photos_sync: Default::default(),
            preview_error: None,
            preview: Preview::default(),
            loupe,
            focus,
            module_nav,
            treatment,
            sliders,
            white_balance,
            white_balance_raw: first_raw,
            white_balance_subscription: None,
            viewport,
            search,
            sort_select,
            thumb_size,
            quick_preset,
            quick_preset_subscription: None,
            presets,
            preset_amount,
            preset_dialog: None,
            keywords,
            title_field,
            caption_field,
            viewport_subscription: None,
            flush_task: None,
            tasks: Vec::new(),
            _subscriptions: subscriptions,
        };
        this.open_smart_previews();
        // Where no catalog is kept from one visit to the next, an empty one is all there would
        // ever be to open: the sample shoot is there from the start instead.
        if !crate::host::CATALOG_FILES && this.catalog.photos().is_empty() {
            this.add_sample_shoot(cx);
        }
        #[cfg(target_family = "wasm")]
        {
            this.listen_for_handed(cx);
            this.keep_between_visits(cx);
        }
        // Which files and folders are where the catalog has them, and how much room the disks have.
        this.check_folders(cx);
        // What the Photos library this catalog follows has gained and lost since.
        this.watch_photos_library(cx);
        this.subscribe_viewport(cx);
        this.subscribe_white_balance(cx);
        this.load_metadata_settings();
        this.tile_workers = Some(crate::zoom::TileWorkers::start(cx));
        // Read the lens profiles off the main thread; the panel lists them once they're in.
        let lenses = cx.background_executor().spawn(async { crate::imaging::lens::database().is_some() });
        cx.spawn(async move |this, cx| {
            lenses.await;
            this.update(cx, |this, cx| {
                this.lens_database_ready = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
        // Other apps may have changed files while Laika was in the background.
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.check_files(None, cx);
                // Back from an editor, perhaps: look at what was handed to it straight away.
                this.check_external_edits(cx);
            } else {
                // ⌥ let go while another app is in front is never heard of.
                this.set_alt_down(false, cx);
            }
        });
        this._subscriptions.push(activation);
        if this.prefs_enabled && this.db.is_some() {
            let path = this.catalog_path.clone();
            this.prefs.opened(&path);
            if let Err(e) = this.prefs.save(&prefs::default_path()) {
                this.show_notice(format!("Couldn't save preferences: {e}"), cx);
            }
        }
        this.apply_ui_state(ui.as_ref(), cx);
        this.sync_controls(cx);
        this.sync_metadata(cx);
        this.sync_failure_alert(cx);
        this.request_develop(cx);
        this.check_files(None, cx);
        this
    }

    /// Whether there is a selected photo, i.e. the catalog isn't empty.
    pub fn has_photos(&self) -> bool {
        self.catalog.contains(self.selected)
    }

    /// The selection and view, stored in the catalog so a relaunch returns to them.
    fn ui_state(&self) -> Value {
        let source = match &self.source {
            Source::All => json!({ "kind": "all" }),
            Source::QuickCollection => json!({ "kind": "quick" }),
            Source::PreviousImport => json!({ "kind": "previous-import" }),
            Source::Folder(name) => json!({ "kind": "folder", "name": name }),
            Source::Collection(id) => json!({ "kind": "collection", "id": id }),
            Source::Missing => json!({ "kind": "missing" }),
        };
        json!({
            "selected": self.selected,
            "module": if self.module == Module::Library { "library" } else { "develop" },
            "view": match self.library_view {
                LibraryView::Grid => "grid",
                LibraryView::Gallery => "gallery",
                LibraryView::Timeline => "timeline",
                LibraryView::Loupe => "loupe",
                LibraryView::Compare => "compare",
                LibraryView::Survey => "survey",
            },
            "source": source,
            "filter": self.filter.to_json(),
            "filter_lock": self.filter_bar.lock,
            "folded_sets": self.collections_panel.collapsed.iter().filter(|id| self.catalog.collection(id).is_some()).collect::<std::collections::BTreeSet<_>>(),
            "sort": sort_id(self.sort),
            "columns": self.columns,
            "white_picker": { "size": self.picker.size, "auto_dismiss": self.picker.auto_dismiss },
            "reference": self.reference.to_json(),
            "proof": self.proof.to_json(),
            "edit_watches": self.edit_in.watches.to_json(),
        })
    }

    /// Write the selection and view when they change.
    pub fn save_ui_state(&mut self) {
        if self.db.is_none() {
            return;
        }
        let ui = self.ui_state();
        if self.saved_ui.as_ref() != Some(&ui) && self.pending_ui.as_ref() != Some(&ui) {
            self.pending_ui = Some(ui);
        }
    }

    /// Restore a stored selection and view. Anything that no longer applies (a removed photo or
    /// collection) falls back to the default.
    pub fn apply_ui_state(&mut self, ui: Option<&Value>, cx: &mut Context<Self>) {
        let ui = ui.cloned().unwrap_or(Value::Null);
        let text = |key: &str| ui.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        if let Some(id) = ui.get("selected").and_then(Value::as_u64).map(|id| id as PhotoId)
            && self.catalog.contains(id)
        {
            self.selected = id;
        }
        self.selection = Selection::single(self.selected);
        self.module = if text("module") == "library" { Module::Library } else { Module::Develop };
        self.library_view = match text("view").as_str() {
            "gallery" => LibraryView::Gallery,
            "timeline" => LibraryView::Timeline,
            "loupe" => LibraryView::Loupe,
            "survey" => LibraryView::Survey,
            _ => LibraryView::Grid,
        };
        let field = |key: &str| ui.get("source").and_then(|s| s.get(key)).and_then(Value::as_str).map(str::to_string);
        self.source = match field("kind").as_deref() {
            Some("quick") => Source::QuickCollection,
            Some("previous-import") => Source::PreviousImport,
            // A folder that no longer has photos (it was renamed, or stored by its bare name
            // before folders were paths) goes back to everything.
            Some("folder") => field("name").map(Source::Folder).filter(|source| self.catalog.count(source) > 0).unwrap_or(Source::All),
            Some("collection") => field("id")
                .filter(|id| self.catalog.collections.iter().any(|c| c.id == *id))
                .map_or(Source::All, Source::Collection),
            _ => Source::All,
        };
        // A catalog last opened before the filter bar stored one of the old control's five names.
        let filter = match ui.get("filter") {
            Some(Value::String(old)) => crate::filter::LibraryFilter::from_legacy(old),
            Some(stored) => crate::filter::LibraryFilter::from_json(stored),
            None => Default::default(),
        };
        self.filter_bar.lock = ui.get("filter_lock").and_then(Value::as_bool).unwrap_or(false);
        self.collections_panel.collapsed =
            ui.get("folded_sets").and_then(Value::as_array).map(|ids| ids.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
        self.filter = filter;
        let typed = self.filter.text.clone();
        self.search.update(cx, |search, cx| search.set_query(typed, cx));
        self.sort = [Sort::CaptureTime, Sort::FileName, Sort::Rating]
            .into_iter()
            .find(|s| sort_id(*s) == text("sort"))
            .unwrap_or(Sort::CaptureTime);
        if let Some(columns) = ui.get("columns").and_then(Value::as_u64) {
            self.columns = (columns as usize).clamp(2, 9);
        }
        if let Some(picker) = ui.get("white_picker") {
            if let Some(size) = picker.get("size").and_then(Value::as_u64).filter(|n| [3, 5].contains(n)) {
                self.picker.size = size as usize;
            }
            if let Some(dismiss) = picker.get("auto_dismiss").and_then(Value::as_bool) {
                self.picker.auto_dismiss = dismiss;
            }
        }
        self.reference.restore(ui.get("reference"));
        self.proof.restore(ui.get("proof"));
        self.restore_watches(ui.get("edit_watches"), cx);
        // Bring the controlled mkit controls in line with the restored state.
        let (sort, size) = (sort_id(self.sort), 10.0 - self.columns as f64);
        let module = if self.module == Module::Library { "library" } else { "develop" };
        self.sort_select.update(cx, |c, cx| c.set_value(Some(sort.into()), cx));
        self.thumb_size.update(cx, |c, cx| c.set_value(vec![size], cx));
        self.module_nav.update(cx, |c, cx| c.set_value(Some(module.into()), cx));
        self.saved_ui = Some(self.ui_state());
        self.reveal_pending = true;
    }

    fn make_viewport(loupe: &Rc<Loupe>, cx: &mut Context<Self>) -> Entity<Viewport> {
        // Until the new viewport paints, nothing may treat it as laid out (or ask for its focus
        // handle, which only exists after its first render).
        loupe.bounds.set(None);
        let (w, h) = loupe.content.get();
        let (painter, over) = (loupe.clone(), loupe.clone());
        cx.new(|_| {
            Viewport::new("Photo", point(w, h), move |bounds, transform, window| {
                painter.paint(bounds, transform, window)
            })
            // The Navigator and the toolbar readout give zoom in true image pixels instead.
            .show_toolbar(false)
            .controlled(ViewTransform::default())
            // The white balance picker's loupe, beside the pointer while the tool is on.
            .overlay(move |frame, window, cx| {
                if let Some(readout) = over.picker.borrow().as_ref() {
                    crate::white_picker::paint_readout(readout, frame, window, cx);
                }
                if let Some(marks) = over.marks.borrow().as_ref() {
                    crate::masks_panel::paint_marks(marks, frame, window, cx);
                }
            })
        })
    }

    fn subscribe_viewport(&mut self, cx: &mut Context<Self>) {
        self.viewport_subscription = Some([
            cx.subscribe(&self.viewport, |this, viewport, e: &TransformChanged, cx| {
                this.set_zoom(Zoom::Free, cx);
                viewport.update(cx, |v, cx| v.set_transform(e.0, cx));
                // The pointer is over another part of the photo now.
                this.read_picker(cx);
            }),
            // The pointer on the photo, while the white balance picker is on.
            cx.subscribe(&self.viewport, |this, _, e: &PointerInput, cx| {
                this.picker_pointer(e, cx);
                this.mask_pointer(e, cx);
            }),
        ]);
    }

    pub fn photo(&self) -> &Photo {
        self.catalog.photo(self.selected)
    }

    /// The selected photo, marked for saving.
    pub fn photo_mut(&mut self) -> &mut Photo {
        self.dirty.insert(self.selected);
        self.catalog.photo_mut(self.selected)
    }

    // ---------------------------------------------------------------- navigation and selection

    pub fn set_module(&mut self, module: Module, cx: &mut Context<Self>) {
        if module != Module::Develop {
            self.close_crop_tool(true, cx);
        }
        self.module = module;
        self.save_now(cx);
        let value = if module == Module::Library { "library" } else { "develop" };
        self.module_nav.update(cx, |nav, cx| nav.set_value(Some(value.into()), cx));
        // In Develop a photo of the followed library is worked on from its original.
        #[cfg(target_family = "wasm")]
        if module == Module::Develop {
            self.request_develop(cx);
        }
        cx.notify();
    }

    pub fn set_library_view(&mut self, view: LibraryView, cx: &mut Context<Self>) {
        self.library_view = view;
        self.set_module(Module::Library, cx);
        self.enter_library_view(view, cx);
        if view == LibraryView::Gallery {
            self.gallery_hint = true;
            self.gallery_hint_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(2500)).await;
                this.update(cx, |this, cx| {
                    this.gallery_hint = false;
                    cx.notify();
                })
                .ok();
            }));
        }
        self.reveal_pending = true;
        cx.notify();
    }

    /// Scroll the current Library view so the selected photo is on screen.
    pub fn reveal_selection(&mut self) {
        let id = self.selected;
        match self.library_view {
            LibraryView::Grid => {
                if let Some(index) = self.visible_photos().iter().position(|&p| p == id) {
                    self.grid_scroll.scroll_to_item(index / self.columns.max(1), ScrollStrategy::Nearest);
                }
            }
            LibraryView::Gallery => {
                if let Some(&row) = self.gallery.as_ref().and_then(|g| g.row_of.get(&id)) {
                    self.gallery_scroll.scroll_to_item(row, ScrollStrategy::Nearest);
                }
            }
            LibraryView::Timeline => {
                if let Some(&ix) = self.timeline.as_ref().and_then(|t| t.item_of.get(&id)) {
                    self.timeline_list.scroll_to_reveal_item(ix);
                }
            }
            LibraryView::Loupe | LibraryView::Compare | LibraryView::Survey => {}
        }
    }

    /// How many photos up or down moves in the current view.
    fn vertical_step(&self) -> isize {
        match (self.module, self.library_view) {
            (Module::Develop, _) => 1,
            (Module::Library, LibraryView::Loupe | LibraryView::Compare | LibraryView::Survey) => 1,
            (Module::Library, LibraryView::Grid) => self.columns as isize,
            (Module::Library, LibraryView::Timeline) => self.timeline_columns() as isize,
            (Module::Library, LibraryView::Gallery) => self
                .gallery
                .as_ref()
                .and_then(|g| g.row_of.get(&self.selected).map(|&r| g.rows[r].len()))
                .unwrap_or(1) as isize,
        }
    }

    /// Select just `id`.
    pub fn select(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        self.selection = Selection::single(id);
        self.activate(id, cx);
    }

    /// A click on a photo in the grid, gallery, timeline or filmstrip: ⌘ adds or removes it, ⇧
    /// selects the run from the active photo, and a plain click selects it alone.
    pub fn click_photo(&mut self, id: PhotoId, modifiers: Modifiers, cx: &mut Context<Self>) {
        let click = if modifiers.platform {
            Click::Toggle
        } else if modifiers.shift {
            Click::Range
        } else {
            Click::Plain
        };
        let visible = self.visible_photos();
        let mut active = self.selected;
        self.selection.click(&mut active, id, click, &visible);
        self.activate(active, cx);
    }

    /// ⌘A: select every photo shown.
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        let visible = self.visible_photos();
        self.selection.select_all(&visible);
        cx.notify();
    }

    /// ⌘D: back to just the active photo. (Lightroom deselects everything; Laika's panels
    /// always describe a photo, so one stays.)
    pub fn deselect(&mut self, cx: &mut Context<Self>) {
        self.selection = Selection::single(self.selected);
        cx.notify();
    }

    /// ⇧←/⇧→: grow the selection by one photo.
    fn extend_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let visible = self.visible_photos();
        let Some(index) = visible.iter().position(|&id| id == self.selected) else { return };
        let next = (index as isize + delta).clamp(0, visible.len() as isize - 1) as usize;
        let mut active = self.selected;
        self.selection.click(&mut active, visible[next], Click::Range, &visible);
        self.activate(active, cx);
    }

    /// After the filter or search changed: photos no longer shown leave a multi-selection.
    pub(crate) fn prune_selection(&mut self, cx: &mut Context<Self>) {
        if self.selection.len() < 2 {
            return;
        }
        let visible = self.visible_photos();
        let mut active = self.selected;
        self.selection.retain_visible(&mut active, &visible);
        if self.catalog.contains(active) {
            self.activate(active, cx);
        }
    }

    pub fn is_selected(&self, id: PhotoId) -> bool {
        id == self.selected || self.selection.contains(id)
    }

    /// Every selected photo, in the order shown.
    pub fn selected_photos(&self) -> Vec<PhotoId> {
        if self.selection.len() < 2 {
            return vec![self.selected];
        }
        let mut ids = self.selection.ordered(&self.visible_photos());
        if !ids.contains(&self.selected) {
            ids.push(self.selected);
        }
        ids
    }

    /// The photos an action applies to: the whole selection in the Library, as in Lightroom's
    /// grid, and only the active photo in Develop.
    pub fn targets(&self) -> Vec<PhotoId> {
        // In Loupe, Compare and Survey a key acts on the photo being looked at.
        if self.module == Module::Library && !self.library_view.is_review() {
            self.selected_photos()
        } else {
            vec![self.selected]
        }
    }

    /// Make `id` the active photo, leaving the rest of the selection as it is.
    /// The settings the loupe shows: with the crop tool open, the whole straightened photo.
    pub fn view_settings(&self, settings: Settings) -> Settings {
        // A profile pointed at in the browser is shown on the photo while the pointer is there.
        let mut view = crate::look_panels::with_hovered_profile(settings, self.look.hover);
        if self.crop_tool.is_some() {
            view.crop = settings.crop.uncropped();
        }
        view
    }

    pub(crate) fn activate(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        // The crop tool works on one photo; moving on keeps its crop.
        if id != self.selected && self.crop_tool.is_some() {
            self.close_crop_tool(true, cx);
        }
        // A photo that was never developed (e.g. the first in a just-filled catalog) still needs
        // its controls and preview brought up.
        if id != self.selected || self.preview.photo != Some(id) {
            // Write the photo being left (e.g. a drag still inside its debounce).
            self.save_now(cx);
            self.previous_selection = Some(self.selected);
            self.selected = id;
            self.sync_controls(cx);
            self.sync_metadata(cx);
            self.set_zoom(Zoom::Fit, cx);
            self.request_develop(cx);
            self.check_files(Some(id), cx);
        }
        self.reveal_selection();
        cx.notify();
    }

    /// The photos the current source, filter, search and sort show, in order.
    pub fn visible_photos(&self) -> Vec<PhotoId> {
        let in_source = self.catalog.matcher(&self.source);
        let label_names = &self.catalog.label_names;
        let mut photos: Vec<&Photo> = self
            .catalog
            .photos()
            .iter()
            .filter(|p| in_source(p))
            .filter(|p| self.filter.matches(p, label_names))
            .collect();
        // The versions of a file stay together, master first, where its first version sorts
        // (so Set Copy as Master doesn't move them).
        let families = self.catalog.families();
        let family = |p: &Photo| (families.get(&p.master_id()).copied().unwrap_or(p.id), p.is_virtual_copy(), p.id);
        match self.sort {
            Sort::CaptureTime => photos.sort_by_key(|p| (p.captured_at, family(p))),
            Sort::FileName => photos.sort_by(|a, b| a.name.cmp(&b.name).then(family(a).cmp(&family(b)))),
            Sort::Rating => photos.sort_by(|a, b| b.rating.cmp(&a.rating).then(a.id.cmp(&b.id))),
        }
        // The timeline always reads newest first.
        if self.module == Module::Library && self.library_view == LibraryView::Timeline {
            photos.sort_by_key(|p| std::cmp::Reverse((p.captured_at, p.id)));
        }
        photos.into_iter().map(|p| p.id).collect()
    }

    pub(crate) fn step_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        // Compare moves its candidate and Survey moves within its tiles.
        if self.review.preview.is_none() && self.review_step(delta, cx) {
            return;
        }
        // An arrow key alone goes back to one photo.
        let visible = self.visible_photos();
        if visible.is_empty() {
            return;
        }
        let index = visible.iter().position(|&id| id == self.selected).map_or(0, |i| i as isize);
        let next = (index + delta).clamp(0, visible.len() as isize - 1) as usize;
        self.select(visible[next], cx);
    }

    pub fn set_source(&mut self, source: Source, cx: &mut Context<Self>) {
        // Unless the filter is locked, it stays behind with the source being left.
        let from = self.source.clone();
        self.filter_for_source(&from, &source, cx);
        self.source = source;
        let visible = self.visible_photos();
        if !visible.contains(&self.selected) && let Some(&first) = visible.first() {
            self.select(first, cx);
        }
        self.prune_selection(cx);
        cx.notify();
    }

    // ---------------------------------------------------------------- editing

    /// Change the selected photo, then bring every control and the preview up to date.
    pub fn edit(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Photo)) {
        f(self.photo_mut());
        // Discrete edits are written now; only slider drags wait for the debounce.
        self.save_now(cx);
        self.sync_controls(cx);
        self.request_develop(cx);
        cx.notify();
    }

    /// Change every photo an action applies to (see [`Self::targets`]), each from its own
    /// current state, then bring the controls and the preview up to date.
    pub fn edit_all(&mut self, cx: &mut Context<Self>, f: impl Fn(&mut Photo)) -> usize {
        let targets = self.targets();
        for &id in &targets {
            self.dirty.insert(id);
            f(self.catalog.photo_mut(id));
        }
        self.save_now(cx);
        self.sync_controls(cx);
        self.request_develop(cx);
        cx.notify();
        targets.len()
    }

    /// Say what a batch action did, when it touched more than the photo on screen.
    pub(crate) fn notice_batch(&mut self, count: usize, what: impl FnOnce(usize) -> String, cx: &mut Context<Self>) {
        if count > 1 {
            self.show_notice(what(count), cx);
        }
    }

    pub fn auto_tone(&mut self, cx: &mut Context<Self>) {
        let prepared = match &self.preview {
            Preview { photo: Some(id), prepared: Some(p), .. } if *id == self.selected => p.clone(),
            _ => match self.thumbs.get(&self.selected) {
                Some(thumb) => Arc::new(Prepared::new(thumb.source.clone())),
                None => return,
            },
        };
        self.edit(cx, |photo| {
            photo.settings = auto_tone(&prepared, &photo.settings);
            let key = format!("auto-{}", photo.history.len());
            photo.record(key, "Auto tone", "");
        });
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        let count = self.edit_all(cx, |photo| {
            photo.settings = Settings::default();
            let key = format!("reset-{}", photo.history.len());
            photo.record(key, "Reset", "");
        });
        self.notice_batch(count, |n| format!("Reset {n} photos"), cx);
    }

    pub fn apply_previous(&mut self, cx: &mut Context<Self>) {
        let Some(previous) = self.previous_selection else { return };
        let settings = self.catalog.photo(previous).settings;
        self.edit(cx, |photo| {
            photo.settings = settings;
            let key = format!("previous-{}", photo.history.len());
            photo.record(key, "Previous settings", "");
        });
    }

    pub fn revert_history(&mut self, index: usize, cx: &mut Context<Self>) {
        self.edit(cx, |photo| photo.revert_to(index));
    }

    /// Quick develop: a relative step, taken from each photo's own value.
    pub fn adjust(&mut self, param: Param, delta: f32, cx: &mut Context<Self>) {
        let count = self.edit_all(cx, |photo| {
            let v = photo.settings.get(param) + delta;
            photo.set_param(param, v);
        });
        let amount = if param == Param::Exposure { format!("{delta:+.2} EV") } else { format!("{delta:+.0}") };
        self.notice_batch(count, |n| format!("{} {amount} on {n} photos", param.label()), cx);
    }

    /// Run a culling key's action, then auto-advance if Caps Lock is on.
    fn cull(&mut self, window: &Window, cx: &mut Context<Self>, action: impl FnOnce(&mut Self, &mut Context<Self>)) {
        action(self, cx);
        self.auto_advance(window, cx);
    }

    /// Change the rating, flag or other catalog field of every targeted photo.
    pub(crate) fn mark_all(&mut self, cx: &mut Context<Self>, f: impl Fn(&mut Photo)) -> usize {
        let targets = self.targets();
        for &id in &targets {
            self.dirty.insert(id);
            f(self.catalog.photo_mut(id));
        }
        self.save_now(cx);
        cx.notify();
        targets.len()
    }

    pub fn set_rating(&mut self, rating: u8, toggle: bool, cx: &mut Context<Self>) {
        let rating = if toggle && self.photo().rating == rating { 0 } else { rating };
        let count = self.mark_all(cx, |photo| photo.rating = rating);
        self.notice_batch(
            count,
            |n| if rating == 0 { format!("Removed the rating from {n} photos") } else { format!("Rated {n} photos {}", "★".repeat(rating as usize)) },
            cx,
        );
    }

    /// B: put the targeted photos in the quick collection, or take them out if the active one
    /// is already in it.
    pub fn toggle_quick_collection(&mut self, cx: &mut Context<Self>) {
        let added = !self.photo().quick_collection;
        let name = self.photo().name.clone();
        let count = self.mark_all(cx, |photo| photo.quick_collection = added);
        let (verb, preposition) = if added { ("Added", "to") } else { ("Removed", "from") };
        let what = if count > 1 { format!("{count} photos") } else { name };
        self.show_notice(format!("{verb} {what} {preposition} the quick collection"), cx);
    }

    /// The keyword field changed. It shows the active photo's keywords, so what was added or
    /// removed there is added to or removed from every targeted photo.
    fn set_keywords(&mut self, tags: Vec<String>, cx: &mut Context<Self>) {
        let before = self.photo().keywords.clone();
        let added: Vec<String> = tags.iter().filter(|t| !before.contains(t)).cloned().collect();
        let removed: Vec<String> = before.iter().filter(|t| !tags.contains(t)).cloned().collect();
        let active = self.selected;
        let count = self.mark_all(cx, |photo| {
            if photo.id == active {
                photo.keywords = tags.clone();
                return;
            }
            photo.keywords.retain(|k| !removed.contains(k));
            photo.keywords.extend(added.iter().filter(|k| !photo.keywords.contains(k)).cloned().collect::<Vec<_>>());
        });
        let what = match (added.as_slice(), removed.as_slice()) {
            ([one], []) => format!("Added “{one}” to"),
            ([], [one]) => format!("Removed “{one}” from"),
            _ => "Changed the keywords of".to_string(),
        };
        self.notice_batch(count, |n| format!("{what} {n} photos"), cx);
    }

    /// Add the selected photos to a collection.
    pub fn add_selection_to_collection(&mut self, collection: &str, cx: &mut Context<Self>) {
        let ids = self.selected_photos();
        self.add_photos_to_collection(collection, &ids, cx);
    }

    /// Backspace while a collection is showing: take the selected photos out of it.
    pub fn remove_selection_from_collection(&mut self, cx: &mut Context<Self>) {
        let Source::Collection(collection) = self.source.clone() else { return };
        let ids = self.selected_photos();
        let Some(target) = self.catalog.collections.iter_mut().find(|c| c.id == collection && c.takes_photos()) else {
            return;
        };
        let before = target.members.len();
        target.members.retain(|id| !ids.contains(id));
        let (removed, name) = (before - target.members.len(), target.name.clone());
        if removed == 0 {
            return;
        }
        self.catalog_dirty = true;
        self.save_now(cx);
        self.show_notice(format!("Removed {removed} photo{} from {name}", if removed == 1 { "" } else { "s" }), cx);
        let visible = self.visible_photos();
        if !visible.is_empty() {
            let mut active = self.selected;
            self.selection.retain_visible(&mut active, &visible);
            self.activate(active, cx);
        }
        self.gallery = None;
        self.timeline = None;
        cx.notify();
    }

    pub fn toggle_before(&mut self, cx: &mut Context<Self>) {
        self.before = !self.before;
        self.loupe.show_before.set(self.before);
        if self.before && !self.preview.before_ready {
            self.request_develop(cx);
        }
        self.viewport.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    pub fn set_zoom(&mut self, zoom: Zoom, cx: &mut Context<Self>) {
        self.set_zoom_at(zoom, None, cx);
    }

    /// Zoom about `at` (a point in the loupe), or about the centre of what's on screen.
    pub fn set_zoom_at(&mut self, zoom: Zoom, at: Option<gpui_pre::Point<f32>>, cx: &mut Context<Self>) {
        let ratio = match zoom {
            Zoom::Ratio(r) => Some(r),
            _ => None,
        };
        // What's on screen before the change, Fit included.
        let before = self
            .loupe
            .bounds
            .get()
            .and_then(|b| self.loupe.live_transform(b.size))
            .unwrap_or_else(|| self.viewport.read(cx).transform());
        self.zoom = zoom;
        self.loupe.zoom.set(matches!(zoom, Zoom::Fit | Zoom::Fill).then_some(zoom));
        if let Some(r) = ratio {
            self.last_ratio = r;
        }
        if let (Some(r), Some(bounds)) = (ratio, self.loupe.bounds.get()) {
            // Zoom about the point asked for, keeping it where it is on screen.
            let current = before;
            let centre = at.unwrap_or(point(f32::from(bounds.size.width) / 2.0, f32::from(bounds.size.height) / 2.0));
            let world = current.screen_to_world(centre);
            // One image pixel per device pixel (at 1:1) once the original's size is known.
            let scale = self.ratio_scale(r);
            let t = ViewTransform {
                scale,
                offset_x: centre.x - world.x * scale,
                offset_y: centre.y - world.y * scale,
            };
            self.viewport.update(cx, |v, cx| v.set_transform(t, cx));
        }
        self.sync_viewport(cx);
        self.viewport.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// Keep the viewport's own transform in step with Fit and Fill, so wheel zoom and its readout
    /// start from what is on screen.
    pub fn sync_viewport(&mut self, cx: &mut Context<Self>) {
        let Some(bounds) = self.loupe.bounds.get() else { return };
        if let Some(t) = self.loupe.live_transform(bounds.size)
            && self.viewport.read(cx).transform() != t
        {
            self.viewport.update(cx, |v, cx| v.set_transform(t, cx));
        }
    }

    // ---------------------------------------------------------------- syncing controls

    /// Push the selected photo's develop settings into the controlled mkit controls.
    pub fn sync_controls(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        let settings = self.photo().settings;
        for (param, slider) in &self.sliders {
            let value = settings.get(*param) as f64;
            slider.update(cx, |s, cx| {
                if s.value() != value {
                    s.set_value(value, cx)
                }
            });
        }
        let treatment = if settings.bw { "bw" } else { "color" };
        self.treatment.update(cx, |t, cx| t.set_value(Some(treatment.into()), cx));
        self.sync_white_balance(cx);
        self.sync_preset_amount(cx);
    }

    fn sync_white_balance(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        // RAW photos get the Lightroom presets (absolute Kelvin); others only As shot.
        let raw = self.photo().as_shot.is_some();
        if raw != self.white_balance_raw {
            self.white_balance_raw = raw;
            self.white_balance = white_balance_select(raw, cx);
            self.subscribe_white_balance(cx);
        }
        let id = self.photo().white_balance_id();
        self.white_balance.update(cx, |s, cx| s.set_value(Some(id.into()), cx));
    }

    fn subscribe_white_balance(&mut self, cx: &mut Context<Self>) {
        self.white_balance_subscription = Some(cx.subscribe(&self.white_balance, |this, _, e: &select::ValueChanged, cx| {
            let id = e.0.clone().unwrap_or_default();
            if id == "auto" {
                return this.auto_white_balance(cx);
            }
            this.edit(cx, |photo| {
                if let Some(label) = photo.apply_white_balance(&id) {
                    photo.record("white-balance", "White balance", label);
                }
            });
        }));
    }

    /// Show the selected photo's keywords, title and caption in the Library fields.
    pub fn sync_metadata(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        let photo = self.catalog.photo(self.selected);
        let tags = photo.keywords.iter().map(Tag::new).collect();
        let (title, caption) = (photo.title.clone(), photo.caption.clone());
        self.keywords.update(cx, |k, cx| k.set_tags(tags, cx));
        self.title_field.update(cx, |f, cx| f.set_value(title, cx));
        self.caption_field.update(cx, |f, cx| f.set_value(caption, cx));
    }

    // ---------------------------------------------------------------- background develop

    /// Develop the selected photo in the background. Edits made while a job runs coalesce into
    /// one follow-up job, so dragging a slider never queues up stale work.
    pub fn request_develop(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        self.preview.dirty = true;
        if !self.preview.running {
            self.start_develop(cx);
        }
    }

    fn start_develop(&mut self, cx: &mut Context<Self>) {
        // A photo the page has to fetch first is developed once it is here.
        #[cfg(target_family = "wasm")]
        if self.fetch_before_develop(cx) {
            return;
        }
        self.preview.dirty = false;
        self.preview.running = true;
        let id = self.selected;
        let photo = self.catalog.photo(id);
        let settings = photo.settings;
        let white = photo.white();
        let origin = photo.origin.clone();
        let view = self.view_settings(settings);
        let same_photo = self.preview.photo == Some(id);
        let reload = std::mem::take(&mut self.preview.reload);
        let prepared = if same_photo && !reload { self.preview.prepared.clone() } else { None };
        let need_before = self.before && !(same_photo && self.preview.before_ready);
        let clip = self.clip_overlay;
        let show = self.show_mode();
        // The sharpening mask is not a photo to proof.
        let pass = self.proof_pass().filter(|_| show == Show::Photo);
        let proofing = pass.clone();
        // Into the display's own colour space, or the one the proof takes it on from.
        let space = crate::display::loupe_space(pass.as_ref());
        let (into, shown) = (space.clone(), crate::imaging::space::display());
        // The mixer's tool reads colours from a develop without the mixer; a new one is only
        // needed when something other than the mixer has changed.
        let reference = crate::color_mixer::reference_settings(view);
        let need_reference = matches!(self.target, Some(crate::target::TargetTool::Mixer(_)))
            && !(same_photo && self.preview.mixer_reference.as_ref().is_some_and(|r| r.settings == reference));
        let thumb_source = self.thumbs.get(&id).map(|t| t.source.clone());
        let generation = self.generation;
        let job = cx.background_executor().spawn(async move {
            let prepared = match prepared {
                Some(prepared) => prepared,
                None => Arc::new(Prepared::new(Arc::new(load_source(&origin, Some(DEVELOP_EDGE))?))),
            };
            let as_shot = prepared.source.as_shot;
            // A RAW's first develop is when its As-shot white becomes known.
            let white = as_shot.unwrap_or(white);
            // On the GPU when there is one; the sharpening mask is the CPU's alone.
            let started = web_time::Instant::now();
            let on_gpu = if show == Show::Photo { crate::imaging::gpu::develop_to_async(&prepared, &view, white, &into).await } else { None };
            let by_gpu = on_gpu.is_some();
            let mut main = on_gpu.unwrap_or_else(|| develop_to(&prepared, &view, white, show, &into));
            let main_took = started.elapsed();
            let clean = match &proofing {
                Some(pass) => pass.finish(&mut main, clip, || develop_to(&prepared, &view, white, show, &pass.gamut())),
                None => {
                    let clean = clip.any().then(|| main.bgra.clone());
                    mark_clipping(&mut main, clip);
                    clean
                }
            };
            let reference = need_reference.then(|| (reference, develop(&prepared, &reference, white)));
            let before = if need_before {
                let settings = Settings::default();
                let on_gpu = crate::imaging::gpu::develop_to_async(&prepared, &settings, white, &shown).await;
                Some(on_gpu.unwrap_or_else(|| develop_to(&prepared, &settings, white, Show::Photo, &shown)))
            } else {
                None
            };
            // The filmstrip's thumbnail follows the edit. It is developed once for each step,
            // so its blurs are only worked out when the settings use them.
            let thumb = thumb_source.map(|source| develop(&Prepared::for_one_develop(source), &settings, white));
            note_timing(|| {
                format!(
                    "develop {} {}x{} photo {:.2} ms, whole job {:.2} ms",
                    if by_gpu { "gpu" } else { "cpu" },
                    main.width,
                    main.height,
                    main_took.as_secs_f64() * 1e3,
                    started.elapsed().as_secs_f64() * 1e3
                )
            });
            Ok(DevelopOutput { as_shot, prepared, main, clean, reference, before, thumb })
        });
        self.preview.task = Some(cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let result = DevelopResult { generation, id, settings, view, clip, show, pass, space, outcome };
            this.update(cx, |this, cx| this.finish_develop(result, cx)).ok();
        }));
    }

    fn finish_develop(&mut self, result: DevelopResult, cx: &mut Context<Self>) {
        if result.generation != self.generation {
            return; // From a catalog that has since been closed.
        }
        self.preview.running = false;
        note_timing(|| "shown".into());
        self.refresh_source_status(cx); // The file may have come or gone since it was last asked about.
        let DevelopResult { id, settings, view, clip, show, pass, space, outcome, .. } = result;
        if self.preview.photo != Some(id) {
            self.preview.before_ready = false;
            self.preview.prepared = None;
            self.preview.mixer_reference = None;
            self.pixel_readout = None;
            if let Some(old) = self.loupe.before.borrow_mut().take() {
                cx.drop_image(old, None);
            }
        }
        self.preview.photo = Some(id);
        match outcome {
            Err(message) => {
                self.preview_error = Some(message);
                self.preview.histogram = Histogram::default();
                if let Some(old) = self.loupe.image.borrow_mut().take() {
                    cx.drop_image(old, None);
                }
                if self.selected != id {
                    self.start_develop(cx);
                }
            }
            Ok(DevelopOutput { as_shot, prepared, main, clean, reference, before, thumb }) => {
                self.preview.clean = clean.map(Arc::new);
                if let Some((settings, developed)) = reference {
                    self.preview.mixer_reference = Some(crate::color_mixer::MixerReference {
                        settings,
                        width: developed.width as usize,
                        bgra: Arc::new(developed.bgra),
                    });
                } else if self.target.is_none() {
                    self.preview.mixer_reference = None;
                }
                self.preview_error = None;
                // Record a RAW's As-shot white the first time it's decoded (photos imported from
                // Apple Photos, or before schema 3), then show Kelvin readouts and RAW presets.
                if let Some(white) = as_shot
                    && self.catalog.contains(id)
                    && self.catalog.photo(id).as_shot.is_none()
                {
                    self.catalog.photo_mut(id).as_shot = Some(white);
                    self.dirty.insert(id);
                    if id == self.selected {
                        self.sync_controls(cx);
                    }
                }
                // The loupe's world is what was developed: cropped, or the whole straightened
                // canvas while cropping.
                let content = (main.width as f32, main.height as f32);
                self.preview.prepared = Some(prepared);
                self.preview.histogram = main.histogram.clone();
                self.preview.space = space.clone();
                let image = render_shown(main);
                if let Some(old) = self.loupe.image.borrow_mut().replace(image) {
                    cx.drop_image(old, None);
                }
                // The picker's loupe shows the photo as it now is.
                self.read_picker(cx);
                if let Some(before) = before {
                    if let Some(old) = self.loupe.before.borrow_mut().replace(render_shown(before)) {
                        cx.drop_image(old, None);
                    }
                    self.preview.before_ready = true;
                }
                if let Some(developed) = thumb {
                    self.replace_thumb_image(id, developed, settings, cx);
                }
                if self.loupe.content.get() != content {
                    // The viewport's world size is fixed at construction; a photo of another shape
                    // gets a fresh one.
                    self.loupe.content.set(content);
                    self.viewport = Self::make_viewport(&self.loupe, cx);
                    self.subscribe_viewport(cx);
                }
                let current = self.catalog.photo(self.selected).settings;
                // While cropping, moving the crop doesn't change the (uncropped) view.
                let stale = self.view_settings(current) != view
                    || (self.crop_tool.is_none() && current != settings)
                    || self.selected != id
                    || self.clip_overlay != clip
                    || self.show_mode() != show
                    || self.proof_pass().filter(|_| show == Show::Photo) != pass
                    || crate::display::loupe_space(pass.as_ref()) != space;
                if self.preview.dirty || stale || (self.before && !self.preview.before_ready) {
                    self.start_develop(cx);
                }
            }
        }
        self.sync_viewport(cx);
        self.viewport.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    // ---------------------------------------------------------------- saving

    /// Batch slider drags: write shortly after the last change. After a failure the retry timer
    /// takes over instead.
    fn schedule_flush(&mut self, cx: &mut Context<Self>) {
        if self.flush_task.is_some() || self.writing || self.save_error.is_some() || !self.has_unsaved() {
            return;
        }
        self.flush_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            this.update(cx, |this, cx| {
                this.flush_task = None;
                this.save_now(cx);
            })
            .ok();
        }));
    }

    // ---------------------------------------------------------------- header

    fn render_header(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let save_status = self.render_save_status(cx);
        let export_progress = self.render_export_progress(cx);
        div()
            .h(px(layout::HEADER))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px(px(t.spacing.large))
            .bg(p.surface)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.medium))
                    .min_w(px(0.0))
                    .flex_1()
                    .child(icon(Icon::Aperture, 18.0, p.text))
                    .child(
                        div()
                            .text_size(px(t.typography.heading_small))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Laika"),
                    )
                    .child(ui::vertical_rule(cx))
                    .child(if host::CATALOG_FILES {
                        Tooltip::new(
                            "Catalogs  ⌘⇧O",
                            div()
                                .id("catalog-switcher")
                                .flex()
                                .items_center()
                                .gap(px(t.spacing.xsmall))
                                .h(px(t.controls.xsmall))
                                .px(px(t.spacing.small))
                                .rounded(px(t.radii.medium))
                                .cursor_pointer()
                                .text_color(p.text_muted)
                                .hover(move |s| s.bg(p.muted).text_color(p.text))
                                .child(self.catalog.name.clone())
                                .child(icon(Icon::ChevronDown, layout::ICON_SMALL, p.text_muted))
                                .on_click(cx.listener(|this, _, _, cx| this.open_catalogs(cx))),
                        )
                        .id(ui::id("catalog-switcher-tip"))
                        .into_any_element()
                    } else {
                        // A catalog that isn't a file has no dialog to open: only its name shows.
                        div()
                            .flex()
                            .items_center()
                            .h(px(t.controls.xsmall))
                            .px(px(t.spacing.small))
                            .text_color(p.text_muted)
                            .child(self.catalog.name.clone())
                            .into_any_element()
                    })
                    .child(save_status)
                    .children(export_progress),
            )
            .child(div().w(px(176.0)).flex_none().child(self.module_nav.clone()))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_end()
                    .gap(px(t.spacing.small))
                    // Each of these needs something a browser page doesn't have: another
                    // program to hand photos to, or files to read and write.
                    .children(host::PROGRAMS.then(|| {
                        mkit::tooltip::Tooltip::new(
                            "Edit in another app  ⌘E",
                            Button::new("Edit in…")
                                .id(ui::id("header-edit-in"))
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::Small)
                                .disabled(!self.has_photos())
                                .on_click(cx.listener(|this, _, _, cx| this.edit_in(cx))),
                        )
                        .id(ui::id("header-edit-in-tip"))
                    }))
                    .children(host::HANDS_FILES.then(|| {
                        mkit::tooltip::Tooltip::new(
                            "Add JPEG, PNG, TIFF or camera RAW files, or drop them on the page",
                            Button::new("Add photos…")
                                .id(ui::id("header-add-photos"))
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Small)
                                .leading(icon(Icon::Upload, layout::ICON, p.text))
                                .on_click(cx.listener(|this, _, _, _| this.ask_for_photos())),
                        )
                        .id(ui::id("header-add-photos-tip"))
                    }))
                    .children(self.photos_library_button(cx))
                    .children(host::FILES.then(|| {
                        Button::new("Import")
                            .id(ui::id("header-import"))
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Small)
                            .leading(icon(Icon::Upload, layout::ICON, p.text))
                            .on_click(cx.listener(|this, _, window, cx| this.open_import(window, cx)))
                    }))
                    // An export leaves a page too, each file handed back.
                    .children(crate::export::OFFERED.then(|| {
                        Button::new("Export")
                            .id(ui::id("header-export"))
                            .size(ButtonSize::Small)
                            .disabled(!self.has_photos())
                            .leading(icon(Icon::Download, layout::ICON, p.accent_text))
                            .on_click(cx.listener(|this, _, _, cx| this.export(cx)))
                    })),
            )
    }
}

impl Render for Laika {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let t = theme(cx);
        self.frame += 1;
        self.focus_search_when_drawn(window, cx);
        self.loupe.scale_factor.set(window.scale_factor());
        self.sync_display(window, cx);
        self.sync_viewport(cx);
        self.request_tiles(window, cx);
        self.run_auto_sync(cx);
        self.sync_histogram(cx);
        self.sync_curve(cx);
        self.sync_mixer(cx);
        self.sync_grading(cx);
        self.sync_detail(window, cx);
        self.sync_lens(cx);
        self.sync_look(cx);
        self.sync_picker(cx);
        self.sync_proof(cx);
        self.sync_masking(cx);
        self.sync_finder(cx);
        self.sync_filter_bar(cx);
        self.sync_folders(cx);
        self.request_profile_thumbs(cx);
        self.request_detail_pane(cx);
        self.sync_source_status(cx);
        self.schedule_flush(cx);
        self.save_ui_state();
        let has_photos = self.has_photos();
        let chromeless =
            has_photos && self.module == Module::Library && self.library_view == LibraryView::Gallery;
        let lights = if self.module == Module::Library { self.review.lights.chrome_opacity() } else { 1.0 };
        let header = (!chromeless).then(|| div().flex_none().opacity(lights).child(self.render_header(cx)));
        let preview = self.render_preview_overlay(cx);
        self.review.release_focus(&self.focus, window, cx);
        // Develop's loupe too: its own arrow keys would pan instead of changing photo.
        if self.loupe.bounds.get().is_some() && gpui_pre::Focusable::focus_handle(self.viewport.read(cx), cx).is_focused(window) {
            window.focus(&self.focus, cx);
        }
        let body = match self.module {
            _ if !has_photos => self.render_empty_catalog(cx).into_any_element(),
            Module::Develop => self.render_develop(window, cx).into_any_element(),
            Module::Library => self.render_library(window, cx).into_any_element(),
        };
        div()
            .id("laika")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(p.background)
            .text_color(p.text)
            .text_size(px(t.typography.body))
            .on_modifiers_changed(cx.listener(|this, e: &gpui_pre::ModifiersChangedEvent, _, cx| {
                if this.alt_down != e.modifiers.alt {
                    this.set_alt_down(e.modifiers.alt, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowLibrary, _, cx| this.set_library_view(LibraryView::Grid, cx)))
            .on_action(cx.listener(|this, _: &ShowGallery, _, cx| this.set_library_view(LibraryView::Gallery, cx)))
            .on_action(cx.listener(|this, _: &ShowTimeline, _, cx| this.set_library_view(LibraryView::Timeline, cx)))
            .when(has_photos, |root| {
                root.on_action(cx.listener(|this, _: &ShowLoupe, _, cx| this.set_library_view(LibraryView::Loupe, cx)))
                    .on_action(cx.listener(|this, _: &ShowCompare, _, cx| this.set_library_view(LibraryView::Compare, cx)))
                    .on_action(cx.listener(|this, _: &ShowSurvey, _, cx| this.set_library_view(LibraryView::Survey, cx)))
                    .on_action(cx.listener(|this, _: &CycleInfo, _, cx| this.cycle_info(cx)))
                    .on_action(cx.listener(|this, _: &CycleLights, _, cx| this.cycle_lights(cx)))
                    .on_action(cx.listener(|this, _: &FullScreenPreview, window, cx| this.toggle_preview(window, cx)))
                    .on_action(cx.listener(|this, _: &ToggleZoom, _, cx| {
                        let reviewing = this.module == Module::Library && this.library_view.is_review();
                        if this.module == Module::Develop && this.review.preview.is_none() {
                            this.toggle_develop_zoom(None, cx);
                        } else if this.review.preview.is_some() || (reviewing && this.library_view != LibraryView::Survey) {
                            let pane = usize::from(this.review.preview.is_none() && this.review.candidate_focused);
                            this.toggle_review_zoom(pane, None, cx);
                        } else {
                            cx.propagate();
                        }
                    }))
                    .on_action(cx.listener(|this, _: &OtherPane, _, cx| {
                        if this.module == Module::Library && this.library_view == LibraryView::Compare {
                            this.compare_focus_other(cx);
                        } else {
                            cx.propagate();
                        }
                    }))
                    .on_action(cx.listener(|this, _: &RemoveFromSurvey, _, cx| {
                        if this.module == Module::Library && this.library_view == LibraryView::Survey {
                            this.survey_remove(this.selected, cx);
                        } else {
                            cx.propagate();
                        }
                    }))
            })
            .on_action(cx.listener(|this, _: &ExitGallery, window, cx| {
                // Escape with the import sheet open closes it; mid-import, that cancels the import.
                if let Some((_, view, _)) = &this.import_dialog {
                    let view = view.clone();
                    cx.defer(move |cx| view.update(cx, |view, cx| view.escape(cx)));
                } else if this.picker.on {
                    // Esc puts the white balance picker away: nothing is edited.
                    this.close_white_picker(cx);
                } else if this.masking.on {
                    // Esc drops a gradient waiting to be drawn, then puts the masking tool away.
                    if this.masking.pending.take().is_none() {
                        this.close_masking(cx);
                    }
                    cx.notify();
                } else if this.crop_tool.is_some() {
                    // Esc leaves the crop tool, putting back the crop it opened with.
                    this.close_crop_tool(false, cx);
                } else if this.review.preview.is_some() {
                    this.toggle_preview(window, cx);
                } else if this.review.lights != crate::review::Lights::On {
                    this.review.lights = crate::review::Lights::On;
                    cx.notify();
                } else if this.module == Module::Library && this.review.view.is_some() && this.library_view.is_review() {
                    this.review.view = None;
                    cx.notify();
                } else if this.module == Module::Library && this.library_view != LibraryView::Grid {
                    this.set_library_view(LibraryView::Grid, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|_, _: &ToggleFullScreen, window, _| window.toggle_fullscreen()))
            .on_action(cx.listener(|this, _: &OpenSelected, _, cx| {
                // Enter opens the photo large, as a double-click does; D goes to Develop. In the
                // crop tool it keeps the crop.
                if this.crop_tool.is_some() {
                    this.close_crop_tool(true, cx);
                } else if this.module == Module::Library && this.has_photos() && !this.library_view.is_review() {
                    this.set_library_view(LibraryView::Loupe, cx);
                } else if this.module == Module::Library && this.has_photos() {
                    this.set_library_view(LibraryView::Grid, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &LargerPhotos, _, cx| {
                this.gallery_row_height = (this.gallery_row_height + 40.0).min(MAX_ROW_HEIGHT);
                this.columns = this.columns.saturating_sub(1).max(2);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SmallerPhotos, _, cx| {
                this.gallery_row_height = (this.gallery_row_height - 40.0).max(MIN_ROW_HEIGHT);
                this.columns = (this.columns + 1).min(9);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ShowDevelop, _, cx| this.set_module(Module::Develop, cx)))
            // Actions on the selected photo exist only once the catalog has one.
            .when(has_photos, |root| {
                root.on_action(cx.listener(|this, _: &ToggleBefore, _, cx| this.toggle_before(cx)))
                // Culling keys. With Caps Lock on, each moves to the next photo afterwards.
                .on_action(cx.listener(|this, _: &Rate0, window, cx| this.cull(window, cx, |this, cx| this.set_rating(0, false, cx))))
                .on_action(cx.listener(|this, _: &Rate1, window, cx| this.cull(window, cx, |this, cx| this.set_rating(1, false, cx))))
                .on_action(cx.listener(|this, _: &Rate2, window, cx| this.cull(window, cx, |this, cx| this.set_rating(2, false, cx))))
                .on_action(cx.listener(|this, _: &Rate3, window, cx| this.cull(window, cx, |this, cx| this.set_rating(3, false, cx))))
                .on_action(cx.listener(|this, _: &Rate4, window, cx| this.cull(window, cx, |this, cx| this.set_rating(4, false, cx))))
                .on_action(cx.listener(|this, _: &Rate5, window, cx| this.cull(window, cx, |this, cx| this.set_rating(5, false, cx))))
                .on_action(cx.listener(|this, _: &TogglePick, window, cx| this.cull(window, cx, |this, cx| this.set_flag(Flag::Picked, cx))))
                .on_action(cx.listener(|this, _: &Unpick, window, cx| this.cull(window, cx, |this, cx| this.set_flag(Flag::Unflagged, cx))))
                .on_action(cx.listener(|this, _: &Reject, window, cx| {
                    // In the crop tool X turns the crop on its side, as in Lightroom.
                    if this.crop_tool.is_some() {
                        return this.swap_crop(cx);
                    }
                    this.cull(window, cx, |this, cx| this.set_flag(Flag::Rejected, cx))
                }))
                .on_action(cx.listener(|this, _: &ToggleCropTool, _, cx| this.toggle_crop_tool(cx)))
                .on_action(cx.listener(|this, _: &CycleCropGuides, _, cx| {
                    if this.crop_tool.is_some() {
                        this.cycle_crop_guides(cx);
                    } else if this.masking.on {
                        // O with the masking tool shows or hides where the mask applies.
                        this.toggle_mask_overlay(cx);
                    } else {
                        cx.propagate();
                    }
                }))
                .on_action(cx.listener(|this, _: &LabelRed, window, cx| this.cull(window, cx, |this, cx| this.set_label(0, cx))))
                .on_action(cx.listener(|this, _: &LabelYellow, window, cx| this.cull(window, cx, |this, cx| this.set_label(1, cx))))
                .on_action(cx.listener(|this, _: &LabelGreen, window, cx| this.cull(window, cx, |this, cx| this.set_label(2, cx))))
                .on_action(cx.listener(|this, _: &LabelBlue, window, cx| this.cull(window, cx, |this, cx| this.set_label(3, cx))))
                .on_action(cx.listener(|this, _: &DeleteRejected, _, cx| this.delete_rejected(cx)))
                // B works on the target collection: the Quick collection unless another is set.
                .on_action(cx.listener(|this, _: &ToggleQuickCollection, _, cx| this.toggle_in_target(cx)))
                .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select_all(cx)))
                .on_action(cx.listener(|this, _: &Deselect, _, cx| this.deselect(cx)))
                .on_action(cx.listener(|this, _: &ExtendNext, _, cx| this.extend_selection(1, cx)))
                .on_action(cx.listener(|this, _: &ExtendPrevious, _, cx| this.extend_selection(-1, cx)))
                .on_action(cx.listener(|this, _: &RemoveFromCollection, _, cx| this.remove_selection_from_collection(cx)))
                .on_action(cx.listener(|this, _: &NextPhoto, _, cx| this.step_selection(1, cx)))
                .on_action(cx.listener(|this, _: &PreviousPhoto, _, cx| this.step_selection(-1, cx)))
                .on_action(cx.listener(|this, _: &PhotoBelow, _, cx| {
                    if this.in_compare() {
                        return this.compare_swap(cx);
                    }
                    let step = this.vertical_step();
                    this.step_selection(step, cx)
                }))
                .on_action(cx.listener(|this, _: &PhotoAbove, _, cx| {
                    if this.in_compare() {
                        return this.compare_make_select(cx);
                    }
                    let step = this.vertical_step();
                    this.step_selection(-step, cx)
                }))
                .on_action(cx.listener(|this, _: &Undo, _, cx| {
                    let next = this.photo().history_cursor + 1;
                    if next < this.photo().history.len() {
                        this.revert_history(next, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &Redo, _, cx| {
                    if let Some(next) = this.photo().history_cursor.checked_sub(1) {
                        this.revert_history(next, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &CopySettings, _, cx| this.open_copy_dialog(cx)))
                .on_action(cx.listener(|this, _: &PasteSettings, _, cx| this.paste_settings(cx)))
                .on_action(cx.listener(|this, _: &SyncSettings, _, cx| this.open_sync_settings(cx)))
                .on_action(cx.listener(|this, _: &PasteFromPrevious, _, cx| this.apply_previous(cx)))
                .on_action(cx.listener(|this, _: &ToggleAutoSync, _, cx| this.toggle_auto_sync(cx)))
                .on_action(cx.listener(|this, _: &MatchExposures, _, cx| this.match_total_exposures(cx)))
                .on_action(cx.listener(|this, _: &ResetSettings, _, cx| this.reset(cx)))
                .on_action(cx.listener(|this, _: &AutoTone, _, cx| this.auto_tone(cx)))
                .on_action(cx.listener(|this, _: &AutoWhiteBalance, _, cx| this.auto_white_balance(cx)))
                .on_action(cx.listener(|this, _: &ToggleWhitePicker, _, cx| this.toggle_white_picker(cx)))
                .on_action(cx.listener(|this, _: &ToggleReferenceView, _, cx| this.toggle_reference_view(cx)))
                .on_action(cx.listener(|this, _: &ToggleSoftProofing, _, cx| this.toggle_soft_proofing(cx)))
                .on_action(cx.listener(|this, _: &ToggleGamutWarning, _, cx| this.toggle_gamut_warning(cx)))
                .on_action(cx.listener(|this, _: &ToggleMasking, _, cx| this.toggle_masking(cx)))
                .on_action(cx.listener(|this, _: &Find, window, cx| this.find(window, cx)))
                .on_action(cx.listener(|this, _: &ToggleFilters, _, cx| this.toggle_filters(cx)))
            })
            .on_action(cx.listener(|this, _: &Import, window, cx| this.open_import(window, cx)))
            .when(has_photos, |root| {
                root.on_action(cx.listener(|this, _: &Export, _, cx| this.export(cx)))
                    .on_action(cx.listener(|this, _: &EditIn, _, cx| this.edit_in(cx)))
                    .on_action(cx.listener(|this, _: &ExportWithPrevious, _, cx| this.export_with_previous(cx)))
                    // ⌘N is a snapshot in Develop and a collection in the Library, as in Lightroom.
                    .on_action(cx.listener(|this, _: &NewSnapshot, _, cx| {
                        if this.module == Module::Develop {
                            this.new_snapshot(cx)
                        } else {
                            this.new_collection(cx)
                        }
                    }))
                    .on_action(cx.listener(|this, _: &CreateVirtualCopy, _, cx| this.create_virtual_copies(cx)))
                    .on_action(cx.listener(|this, _: &ToggleClipping, _, cx| {
                        if this.module == Module::Develop {
                            this.toggle_clipping(cx)
                        }
                    }))
                    .on_action(cx.listener(|this, _: &ToggleCurveTarget, _, cx| this.toggle_curve_target(cx)))
                    .on_action(cx.listener(|this, _: &NewPreset, _, cx| {
                        if this.module == Module::Develop {
                            this.new_preset(cx)
                        }
                    }))
            })
            .on_action(cx.listener(|this, _: &OpenCatalogs, _, cx| this.open_catalogs(cx)))
            .when(has_photos, |root| {
                root.on_action(cx.listener(|this, _: &SaveMetadata, _, cx| this.save_selected_metadata(cx)))
                    .on_action(cx.listener(|this, _: &ReadMetadata, _, cx| this.read_selected_metadata(cx)))
            })
            .on_action(cx.listener(|_, _: &Quit, _, cx| cx.quit()))
            .on_action(cx.listener(|this, _: &StartImport, _, cx| {
                // The sheet calls back into this view while starting, so start it once this
                // update has finished.
                if let Some((_, view, _)) = &this.import_dialog {
                    let view = view.clone();
                    cx.defer(move |cx| view.update(cx, |view, cx| view.start(cx)));
                }
            }))
            .on_action(cx.listener(|this, _: &CancelImport, _, cx| {
                if let Some((_, view, _)) = &this.import_dialog {
                    view.update(cx, |view, cx| view.cancel(cx));
                }
            }))
            // Folders and photos dropped on the window open the import sheet with them.
            .on_drop(cx.listener(|this, paths: &gpui_pre::ExternalPaths, _, cx| {
                this.open_import_with(paths.paths().to_vec(), cx);
            }))
            .children(header)
            .when_some(self.failure_alert.as_ref().map(|(_, alert, _)| alert.clone()), |e, alert| {
                e.child(div().flex_none().p(px(t.spacing.small)).bg(p.surface).child(alert))
            })
            .child(body)
            .child(self.render_toasts())
            .relative()
            .when_some(self.import_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .when_some(self.catalog_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .children(preview)
            .when_some(self.reject_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .when_some(self.sync_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .when_some(self.export_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .when_some(self.edit_in.dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .when_some(self.history_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .when_some(self.smart_editor.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .when_some(self.preset_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .when_some(self.context_menu.as_ref().map(|m| m.menu.clone()), |e, menu| e.child(menu))
    }
}

/// A line for the timing log, when `LAIKA_TIMING` names a file to keep one in: how long
/// each develop took, for measuring the app as it runs. Nothing is worked out otherwise.
fn note_timing(line: impl FnOnce() -> String) {
    // A page has no file to write to: its console has the lines, when it is set to show them.
    if cfg!(target_family = "wasm") {
        return log::debug!("{}", line());
    }
    static LOG: std::sync::OnceLock<Option<(std::sync::Mutex<std::fs::File>, web_time::Instant)>> = std::sync::OnceLock::new();
    let log = LOG.get_or_init(|| {
        let path = std::env::var_os("LAIKA_TIMING")?;
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok()?;
        use std::io::Write;
        let gpu = crate::imaging::gpu::adapter_name().filter(|_| crate::imaging::gpu::available());
        let _ = writeln!(file, "GPU: {}", gpu.as_deref().unwrap_or("none; developing on the CPU"));
        Some((std::sync::Mutex::new(file), web_time::Instant::now()))
    });
    if let Some((file, since)) = log {
        use std::io::Write;
        let _ = writeln!(file.lock().unwrap_or_else(|e| e.into_inner()), "{:>9.1} ms  {}", since.elapsed().as_secs_f64() * 1e3, line());
    }
}

/// Open the catalog chosen by `LAIKA_CATALOG`, the preferences, or the default location,
/// creating an empty one on first launch. If the remembered catalog has gone missing, the default
/// catalog opens instead. If a catalog can't be opened, an empty unsaved catalog stands in and the
/// error shows in the header; the file itself is left untouched.
fn open_catalog(prefs: &Prefs) -> (Option<Db>, Catalog, PathBuf, Option<String>) {
    let remembered = prefs.catalog.clone().filter(|path| path.exists());
    let path = crate::app_paths::catalog_override().or(remembered).unwrap_or_else(db::default_path);
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| s != "catalog")
        .unwrap_or_else(|| "Laika Catalog".into());
    let opened = Db::open(&path).and_then(|mut db| match db.load()? {
        Some(catalog) => Ok((db, catalog)),
        None => {
            let catalog = Catalog::new(name.clone(), Vec::new(), Vec::new(), 1);
            db.save_all(&catalog)?;
            Ok((db, catalog))
        }
    });
    match opened {
        Ok((db, catalog)) => (Some(db), catalog, path, None),
        Err(e) => (None, Catalog::new(name, Vec::new(), Vec::new(), 1), path, Some(e)),
    }
}

fn sort_id(sort: Sort) -> &'static str {
    match sort {
        Sort::CaptureTime => "capture",
        Sort::FileName => "name",
        Sort::Rating => "rating",
    }
}

/// The White balance menu: As shot, Auto, the RAW presets when the photo has an As-shot white,
/// and Custom (shown when Temp and Tint match no preset, as they do after Auto or the picker).
fn white_balance_select(raw: bool, cx: &mut Context<Laika>) -> Entity<Select> {
    let mut options = vec![OptionItem::new("as-shot", "As shot"), OptionItem::new("auto", "Auto")];
    if raw {
        options.extend(WHITE_BALANCE.iter().map(|(id, label, ..)| OptionItem::new(*id, *label)));
    }
    options.push(OptionItem::new("custom", "Custom"));
    cx.new(|_| Select::controlled("White balance", options, Some("as-shot".into())))
}

/// An image for the window from pixels developed for sRGB: they are written for the display
/// the window is on first, since nothing after this will do it.
pub fn render_image(mut developed: Developed) -> Arc<RenderImage> {
    let width = developed.width as usize;
    crate::imaging::space::display().convert_bgra(&mut developed.bgra, width);
    render_shown(developed)
}

/// An image for the window from pixels that are in the display's colour space already.
pub fn render_shown(developed: Developed) -> Arc<RenderImage> {
    let buffer = image::RgbaImage::from_raw(developed.width, developed.height, developed.bgra)
        .expect("developed buffer matches its size");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

/// A file timestamp in local time, e.g. "Sep 28, 2026 · 19:00".
pub(crate) fn format_time(time: std::time::SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(time).format("%b %-d, %Y · %H:%M").to_string()
}

/// Seconds since the epoch, already shifted to the capture's local time, formatted as above.
pub(crate) fn format_unix(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map_or_else(|| "Unknown".into(), |t| t.format("%b %-d, %Y · %H:%M").to_string())
}

/// Today in local time, e.g. "Sep 28".
pub(crate) fn today() -> String {
    chrono::Local::now().format("%b %-d").to_string()
}

/// The monospaced readout style used across both modules.
pub fn mono_value(text: impl Into<SharedString>, cx: &App) -> gpui_pre::Div {
    let t = theme(cx);
    div().font_family(MONO).text_size(px(t.typography.caption)).child(text.into())
}
