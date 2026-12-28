//! The Laika window: catalog state, background develop jobs, and the mkit controls that edit
//! them. The Library and Develop layouts live in `library.rs` and `develop.rs`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_pre::{
    App, AppContext, Bounds, Context, Entity, FocusHandle, FontWeight, IntoElement,
    ListAlignment, ListState, Modifiers, Pixels, Priority, Render, RenderImage, ScrollStrategy, SharedString,
    Subscription, Task, UniformListScrollHandle, Window, div, fill, point, prelude::*, px,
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
use mkit::tag_input::{Tag, TagInput, TagQueryChanged, TagsChanged};
use mkit::viewport::{PointerInput, TransformChanged, ViewTransform, Viewport};

use crate::assets::Icon;
use crate::catalog::{Catalog, Flag, Photo, PhotoId, Source, WHITE_BALANCE, load_source};
use crate::catalogs::CatalogPanel;
use crate::prefs;
use crate::settings::{LaunchCatalog, Prefs, LAUNCH_CATALOG};
use serde_json::{Value, json};
use crate::db::{self, Db};
use crate::review::Review;
use crate::save::{BackupSchedule, Store};
use crate::selection::{Click, Selection};
use mkit::inline_alert::InlineAlert;
use crate::gallery::{GalleryLayout, MAX_ROW_HEIGHT, MIN_ROW_HEIGHT};
use crate::host;
use crate::timeline::{TimelineModel, Travel};
use crate::imaging::{ClipOverlay, Developed, Histogram, Param, Prepared, Settings, Show, auto_tone, develop, develop_to, mark_clipping};
use crate::importer::ImportView;
use crate::thumbs::Thumb;
use crate::ui::{self, MONO, icon, layout, palette, theme};

/// Long edge of the develop preview, in source pixels.
const DEVELOP_EDGE: u32 = 1800;

pub use crate::shortcuts::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Module {
    Library,
    Develop,
    Album,
}

impl Module {
    fn id(self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::Develop => "develop",
            Self::Album => "album",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        match id {
            "library" => Some(Self::Library),
            "develop" => Some(Self::Develop),
            "album" if crate::album::module::SUPPORTED => Some(Self::Album),
            _ => None,
        }
    }
}

/// How the Library shows photos.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LibraryView {
    Grid,
    /// Chromeless, edge to edge.
    Gallery,
    /// Grouped by day, with a date scrubber on the right.
    Timeline,
    Map,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    People,
    /// The active photo, large.
    Loupe,
    /// A select and a candidate side by side, zoomed together.
    Compare,
    /// The selected photos, tiled.
    Survey,
}

impl LibraryView {
    pub(crate) const OPTIONS: &'static [(&'static str, &'static str)] = &[
        ("grid", "Grid"), ("gallery", "Gallery"), ("timeline", "Timeline"), ("map", "Map"),
        ("loupe", "Loupe"), ("compare", "Compare"), ("survey", "Survey"),
    ];
    pub(crate) const IDS: &'static [&'static str] = &["grid", "gallery", "timeline", "map", "loupe", "compare", "survey"];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Grid => "grid", Self::Gallery => "gallery", Self::Timeline => "timeline",
            Self::Map => "map", Self::Loupe => "loupe", Self::Compare => "compare", Self::Survey => "survey",
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Self::People => "people",
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        Some(match id {
            "grid" => Self::Grid, "gallery" => Self::Gallery, "timeline" => Self::Timeline,
            "map" if crate::map::SUPPORTED => Self::Map, "loupe" => Self::Loupe,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "people" => Self::People,
            "compare" => Self::Compare, "survey" => Self::Survey, _ => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    CaptureTime,
    FileName,
    Rating,
}

impl Sort {
    pub(crate) const OPTIONS: &'static [(&'static str, &'static str)] =
        &[("capture", "Capture time"), ("name", "File name"), ("rating", "Rating")];
    pub(crate) const IDS: &'static [&'static str] = &["capture", "name", "rating"];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::CaptureTime => "capture", Self::FileName => "name", Self::Rating => "rating",
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        Some(match id {
            "capture" => Self::CaptureTime, "name" => Self::FileName, "rating" => Self::Rating,
            _ => return None,
        })
    }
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
    pub comparison: Cell<Option<crate::before_after::Layout>>,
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
    pub(crate) develop_surround: Cell<Option<gpui_pre::Hsla>>,
    /// The masking tool's handles and brush outline, painted over the photo.
    pub marks: RefCell<Option<crate::masks_panel::Marks>>,
    #[cfg(target_os = "macos")]
    pub(crate) edr: RefCell<crate::hdr_preview::Layer>,
    #[cfg(target_os = "macos")]
    pub(crate) edr_allowed: Cell<bool>,
    #[cfg(target_os = "macos")]
    pub(crate) edr_image: RefCell<Option<Arc<crate::imaging::develop::Developed16>>>,
    pub(crate) range: Cell<crate::hdr_preview::Mode>,
    pub(crate) aid_drawing: RefCell<crate::view_aids::Drawing>,
}

impl Loupe {
    /// The transform Fit and Fill imply for a viewport of `size`.
    pub fn live_transform(&self, size: gpui_pre::Size<Pixels>) -> Option<ViewTransform> {
        let (cw, ch) = self.content.get();
        let fit = self.comparison.get().map_or(size, |layout| layout.fit_size(size));
        let (vw, vh) = (fit.width.as_f32(), fit.height.as_f32());
        let content = point(cw, ch);
        let mut transform = match self.zoom.get()? {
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
        }?;
        transform.offset_x += (size.width - fit.width).as_f32() / 2.0;
        transform.offset_y += (size.height - fit.height).as_f32() / 2.0;
        Some(transform)
    }

    fn paint(&self, bounds: Bounds<Pixels>, transform: ViewTransform, window: &mut Window) {
        if self.bounds.replace(Some(bounds)).map(|b| b.size) != Some(bounds.size) {
            // A resize changes what Fit means; render again so the owner syncs the viewport.
            // A refresh asked for while painting is lost; ask for one after this frame.
            window.on_next_frame(|window, _| window.refresh());
        }
        self.scale_factor.set(window.scale_factor());
        let t = self.live_transform(bounds.size).unwrap_or(transform);
        window.paint_quad(fill(bounds, self.paper.get().or_else(|| self.develop_surround.get()).unwrap_or_else(|| ui::PHOTO_SURROUND.into())));
        if let Some(layout) = self.comparison.get() {
            let [before, after] = layout.panes(bounds);
            for (pane, image, tiles) in [
                (before, self.before.borrow().clone(), false),
                (after, self.image.borrow().clone(), true),
            ] {
                window.with_content_mask(Some(gpui_pre::ContentMask { bounds: pane }), |window| {
                    self.paint_photo(pane, layout.pane_transform(bounds, pane, t), image, tiles, window);
                });
            }
            return;
        }
        let image = if self.show_before.get() { self.before.borrow().clone() } else { None }
            .or_else(|| self.image.borrow().clone());
        self.paint_photo(bounds, t, image, !self.show_before.get(), window);
    }

    fn paint_photo(&self, bounds: Bounds<Pixels>, t: ViewTransform, image: Option<Arc<RenderImage>>, tiles: bool, window: &mut Window) {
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
        // Clip the split with a content mask so dragging it never changes texture sampling.
        let clip = if self.comparison.get().is_some() { rect } else { bounds };
        let _ = window.paint_image(clip, rect, Default::default(), image, 0, false);
        #[cfg(target_os = "macos")]
        if tiles && self.edr_allowed.get() && let Some(image) = self.edr_image.borrow().as_ref() {
            self.edr.borrow_mut().paint(bounds, rect, image, window);
        }
        if tiles && self.range.get() == crate::hdr_preview::Mode::Standard {
            self.layer.borrow().paint(bounds, t, window);
        }
        if tiles {
            self.aid_drawing.borrow().paint(clip, rect, window);
        }
    }
}

/// The develop preview of the selected photo.
#[derive(Default)]
pub struct Preview {
    pub photo: Option<PhotoId>,
    #[cfg(test)]
    pub installed: Option<std::time::Instant>,
    pub prepared: Option<Arc<Prepared>>,
    pub(crate) shown_settings: Option<Settings>,
    /// The loupe image's pixels (BGRA) without clipping marks, kept while marks are shown.
    pub clean: Option<Arc<Vec<u8>>>,
    /// The photo without the mixer, in colour, while the mixer's targeted adjustment tool is on.
    pub mixer_reference: Option<crate::color_mixer::MixerReference>,
    pub(crate) point_reference: Option<crate::color_mixer::MixerReference>,
    pub histogram: Histogram,
    /// The colour space the loupe's image was developed into: the display's, or a proof's.
    pub space: crate::imaging::space::Target,
    pub before_key: Option<BeforeKey>,
    /// The photo's file was saved by another app: its source is read again, not reused.
    pub reload: bool,
    dirty: bool,
    pub(crate) running: bool,
    task: Option<Task<()>>,
}

#[derive(PartialEq)]
pub struct BeforeKey {
    settings: Settings,
    pass: Option<crate::soft_proof::Pass>,
    space: crate::imaging::space::Target,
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
    range: crate::hdr_preview::Mode,
    /// The soft proof it was put through.
    pass: Option<crate::soft_proof::Pass>,
    /// The colour space it was developed into.
    space: crate::imaging::space::Target,
    screen: crate::imaging::space::Target,
    outcome: Result<DevelopOutput, String>,
}

struct DevelopOutput {
    /// The camera's As-shot white, when the decoder read one (RAW).
    as_shot: Option<(f32, f32)>,
    prepared: Arc<Prepared>,
    main: Developed,
    #[cfg(target_os = "macos")]
    edr_image: Option<Arc<crate::imaging::develop::Developed16>>,
    /// The main image's pixels before clipping marks were painted on it, when they were.
    clean: Option<Vec<u8>>,
    /// The mixer tool's reference, with the settings it was developed with.
    reference: Option<(Settings, Developed)>,
    point_reference: Option<Developed>,
    before: Option<(BeforeKey, Developed)>,
    thumb: Option<Developed>,
}

pub struct Laika {
    pub catalog: Catalog,
    pub module: Module,
    pub(crate) hdr_preview: crate::hdr_preview::Mode,
    pub(crate) aids: crate::view_aids::Aids,
    pub library_view: LibraryView,
    pub gallery: Option<GalleryLayout>,
    pub gallery_row_height: f32,
    pub gallery_scroll: UniformListScrollHandle,
    pub gallery_hint: bool,
    gallery_hint_task: Option<Task<()>>,
    pub timeline: Option<TimelineModel>,
    pub(crate) map: crate::map::Map,
    pub(crate) album_workspace: crate::album::module::AlbumWorkspace,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) album_output: crate::album::export::Output,
    pub timeline_list: ListState,
    pub(crate) timeline_nav: crate::timeline::Navigation,
    pub(crate) timeline_starts_at_four: bool,
    pub(crate) timeline_file_dates: Option<Task<()>>,
    /// Scroll to the selection once the current view has laid out (its layout is built lazily).
    pub reveal_pending: bool,
    /// The active ("most selected") photo: the one the inspector, Develop and the loupe show.
    pub selected: PhotoId,
    /// Every selected photo; always includes `selected`.
    pub selection: Selection,
    pub previous_selection: Option<PhotoId>,
    pub source: Source,
    pub(crate) library_index: RefCell<crate::library_index::LibraryIndex>,
    pub(crate) filmstrip: crate::filmstrip::Filmstrip,
    /// The Library filter: what the filter bar's modes let through.
    pub filter: crate::filter::LibraryFilter,
    /// The filter bar's controls, saved presets and lock.
    pub filter_bar: crate::filter_bar::FilterBar,
    pub sort: Sort,
    pub columns: usize,
    pub before: bool,
    pub before_after: crate::before_after::Layout,
    pub(crate) before_after_uses_default: bool,
    pub comparison_grab: Option<f32>,
    pub comparison_overlay: Entity<crate::before_after::Overlay>,
    pub basic_open: bool,
    pub effects_open: bool,
    pub open_panels: Vec<&'static str>,
    pub(crate) workspace: crate::workspace::Workspace,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) second_window: crate::second_window::State,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) cull_mode: crate::cull_mode::CullMode,
    pub zoom: Zoom,
    /// Copied settings and the groups chosen to paste.
    pub clipboard: Option<(crate::sync_settings::Copied, crate::sync_settings::Choices)>,
    pub(crate) sync_choices: Option<crate::sync_settings::Choices>,
    /// The Copy / Sync Settings dialog.
    pub sync_dialog: Option<(Entity<Dialog>, Subscription)>,
    /// The Export dialog.
    pub export_dialog: Option<(Entity<Dialog>, Subscription)>,
    #[cfg(not(target_family = "wasm"))]
    pub(crate) print_dialog: Option<(Entity<Dialog>, Subscription)>,
    #[cfg(not(target_family = "wasm"))]
    pub(crate) slideshow_dialog: Option<(Entity<Dialog>, Subscription)>,
    #[cfg(not(target_family = "wasm"))]
    pub(crate) slideshow_window: Option<gpui_pre::WindowHandle<crate::slideshow::Player>>,
    #[cfg(not(target_family = "wasm"))]
    pub(crate) save_copy_open: bool,
    #[cfg(all(not(target_family = "wasm"), not(target_os = "macos")))]
    pub(crate) save_copy_options: Option<(Entity<Dialog>, Subscription)>,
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
    #[cfg(not(target_family = "wasm"))]
    pub(crate) clipboard_photo_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub(crate) activity: crate::activity::Activity,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) actions: crate::actions::Workspace,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) publish_dialog: Option<(Entity<Dialog>, Subscription)>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) publish_progress: Option<std::sync::Arc<crate::export::Progress>>,
    /// Auto Sync: edits to the active photo go to every selected photo.
    pub auto_sync: bool,
    /// The active photo's settings when Auto Sync last looked.
    pub auto_sync_base: Option<(PhotoId, Settings)>,
    /// The catalog database; `None` when it couldn't be opened (the reason is in `save_error`).
    pub db: Option<Store>,
    pub catalog_path: PathBuf,
    pub prefs: Prefs,
    #[cfg(test)]
    pub(crate) test_preferences_path: Option<PathBuf>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) system_access: crate::appearance::SystemAccess,
    /// False when `LAIKA_CATALOG` chose the catalog, so test runs leave preferences alone.
    pub prefs_enabled: bool,
    pub(crate) safe_mode: bool,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) updates: crate::updates::Updates,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) network: crate::network::Network,
    #[cfg(not(target_family = "wasm"))]
    pub(crate) diagnostics: crate::diagnostics::Diagnostics,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) lightroom_dialog: Option<crate::lightroom::ImportDialog>,
    pub(crate) xmp_review_dialog: Option<(Entity<Dialog>, Subscription)>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) folder_watch: crate::folder_watch::State,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) tether: crate::tether::State,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) catalog_transfer_dialog: Option<crate::catalog_transfer::TransferDialog>,
    /// Bumped when another catalog opens; background jobs from an older generation are dropped.
    pub generation: u64,
    /// The selection and view last written to the catalog.
    pub saved_ui: Option<Value>,
    pub catalog_dialog: Option<(Entity<Dialog>, Entity<CatalogPanel>, Subscription)>,
    /// The Delete Rejected Photos confirmation.
    pub reject_dialog: Option<(Entity<Dialog>, Subscription)>,
    /// The Loupe, Compare and Survey views.
    pub review: Review,
    pub(crate) standard_preview_edge: u32,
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
    pub(crate) point_colours: crate::point_colour_panel::PointPanel,
    pub(crate) mask_point_colours: crate::point_colour_panel::PointPanel,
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
    pub(crate) negative: crate::negative_panel::NegativePanel,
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
    pub(crate) cutout_colour: Option<(PhotoId, [u8; 3], Entity<mkit::text_field::TextField>)>,
    pub(crate) annotate_panel: Option<Entity<crate::annotate::Panel>>,
    pub(crate) retouch: crate::retouch::Tool,
    /// What found masks (subject, sky, people…) are waiting for, and the searches under way.
    pub finder: crate::mask_finder::Finder,
    /// The display the window is on, whose profile photos are painted for (L29).
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) display: crate::display::Shown,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) preferences: Option<gpui_pre::WindowHandle<crate::preferences::Panel>>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) main_window: gpui_pre::WindowHandle<Laika>,
    pub(crate) help_dialog: Option<crate::develop_help::HelpDialog>,
    pub(crate) develop_hint: Option<crate::develop_help::Hint>,
    pub(crate) seen_develop_hints: u8,
    pub(crate) slider_used: bool,
    pub(crate) hint_pending: bool,
    #[cfg(target_os = "linux")]
    pub(crate) menus: crate::menus::InWindowMenus,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) command_tools: crate::command_tools::CommandTools,
    /// The Folders panel: its tree, the disks, and what was last found missing.
    pub folders_panel: crate::folders_panel::FoldersPanel,
    pub dates_panel: crate::dates::DatesPanel,
    /// The Collections panel: which sets are folded, and what its dialog is asking.
    pub collections_panel: crate::collections::CollectionsPanel,
    /// The targeted adjustment tool that's on, if any: drags on the photo go to its panel.
    pub target: Option<crate::target::TargetTool>,
    /// Smart previews: what the active photo is edited from, and builds under way.
    pub smart: crate::smart_preview::SmartPreviews,
    /// Photos changed since the last write, and whether catalog-level state changed.
    pub dirty: HashSet<PhotoId>,
    pub(crate) deleted: HashSet<PhotoId>,
    pub(crate) undo_log: crate::undo::UndoLog,
    pub catalog_dirty: bool,
    pub save_error: Option<String>,
    /// A background write is running.
    pub(crate) pending_write: Option<Arc<crate::save::PendingWrite>>,
    /// View state waiting to be written.
    pub pending_ui: Option<Value>,
    pub last_saved: Option<chrono::DateTime<chrono::Local>>,
    pub retry_task: Option<Task<()>>,
    pub failure_alert: Option<(String, Entity<InlineAlert>, Subscription)>,
    pub(crate) toasts: Vec<crate::save::Notice>,
    pub(crate) import_devices: Vec<crate::import_sources::devices::Device>,
    pub(crate) import_sources: Option<Vec<crate::import_sources::ImportSource>>,
    pub backup_schedule: BackupSchedule,
    /// The catalog setting "Automatically write changes into XMP".
    pub auto_write_xmp: bool,
    /// Photos whose metadata is being written to their files, and ones to write again after.
    pub xmp_writing: HashSet<PhotoId>,
    pub xmp_rewrite: HashMap<PhotoId, crate::xmp_sync::Overwrite>,
    /// A check of every file for outside changes is running.
    pub xmp_checking: bool,
    /// Quit work already ran (it can be reached from both ⌘Q and closing the window).
    pub quit_done: bool,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) backup_watch: crate::backup::Watch,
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
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) welcome_pending: bool,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) welcome_startup: bool,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) welcome_when_empty: bool,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) welcome_dismissed: bool,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) sample_session: Option<crate::welcome::SampleSession>,
    pub importing: bool,
    /// Following the catalog's Photos library, when it has one to follow.
    pub photos_sync: crate::photos_sync::PhotosSync,
    pub preview_error: Option<String>,
    pub preview: Preview,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) video_loupe: Option<crate::video_loupe::VideoLoupe>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) video_adjust_open: bool,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) video_scrub: crate::video::scrub::Scrub,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) video_availability: crate::video::availability::Availability,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) people: crate::people::State,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) similarity: crate::similar::State,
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
    pub(crate) quick: crate::quick_develop::QuickPanel,
    /// The New / Rename preset and group dialogs.
    pub preset_dialog: Option<(Entity<Dialog>, Subscription)>,
    pub keywords: Entity<TagInput>,
    pub(crate) keyword_panel: crate::keywords::KeywordPanel,
    pub(crate) metadata_panel: crate::photo_metadata::MetadataPanel,

    viewport_subscription: Option<[Subscription; 2]>,
    flush_task: Option<Task<()>>,
    pub(crate) tasks: Vec<Task<()>>,
    pub(crate) _subscriptions: Vec<Subscription>,
}

impl Laika {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (prefs, prefs_enabled, rejected) = match crate::app_paths::catalog_override() {
            Some(_) => (Prefs::default(), false, Vec::new()),
            None => {
                let (prefs, rejected) = Prefs::load_for_app(&prefs::default_path());
                (prefs, true, rejected)
            }
        };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        crate::video::configure(&prefs);
        let opened = open_catalog(&prefs);
        let mut app = Self::with_catalog(prefs, prefs_enabled, false, opened, window, cx);
        crate::settings::report_rejected(&mut app, rejected, cx);
        app
    }

    #[cfg(test)]
    pub(crate) fn with_test_catalog(catalog: Catalog, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_catalog(Prefs::default(), false, false, (None, catalog, path, None), window, cx)
    }

    #[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
    pub(crate) fn with_test_preference_file(
        catalog: Catalog, catalog_path: PathBuf, preferences: PathBuf,
        window: &mut Window, cx: &mut Context<Self>,
    ) -> Self {
        let prefs = Prefs::load(&preferences);
        let mut app = Self::with_catalog(prefs, false, false, (None, catalog, catalog_path, None), window, cx);
        app.network = crate::network::Network::new(&app.prefs, false, Some(preferences.clone()));
        app.test_preferences_path = Some(preferences);
        app.prefs_enabled = true;
        app
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn new_safe(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut prefs = Prefs::default();
        prefs.set(&crate::settings::GPU, false);
        prefs.set(&crate::settings::DISPLAY, crate::settings::DisplayPreference::Srgb);
        prefs.clear_edits();
        crate::imaging::gpu::set_enabled(false);
        crate::imaging::space::set_display(crate::imaging::space::Target::SRGB);
        let catalog = Catalog::new("Laika Catalog", Vec::new(), Vec::new(), 1);
        Self::with_catalog(prefs, false, true, (None, catalog, db::default_path(), None), window, cx)
    }

    fn with_catalog(
        prefs: Prefs,
        prefs_enabled: bool,
        safe_mode: bool,
        (db, catalog, catalog_path, save_error): (Option<Db>, Catalog, PathBuf, Option<String>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        crate::shortcuts::install(&prefs, cx);
        crate::strings::install(prefs.language(), cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let updates = crate::updates::Updates::from_prefs(prefs.clone());
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let network = crate::network::Network::new(&prefs, safe_mode, prefs_enabled.then(prefs::default_path));
        let edit_in = crate::edit_in::EditIn::new(&prefs);
        let selected = catalog.photos().first().map_or(0, |p| p.id);
        let ui = db.as_ref().and_then(Db::load_ui);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let ui = if safe_mode { ui } else { crate::startup::workspace_at_launch(&prefs, ui) };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let welcome = prefs.value(&crate::settings::LAUNCH_WELCOME);
        let db: Option<Store> = db.map(|db| Arc::new(Mutex::new(db)));
        let settings = catalog.photos().first().map(|p| p.settings).unwrap_or_default();
        let loupe = Rc::new(Loupe::default());
        let app = cx.weak_entity();
        let comparison_overlay = cx.new(|cx| crate::before_after::Overlay::new(app, loupe.clone(), cx));
        loupe.zoom.set(Some(Zoom::Fit));
        loupe.content.set((DEVELOP_EDGE as f32, (DEVELOP_EDGE * 2 / 3) as f32));
        loupe.scale_factor.set(window.scale_factor());

        let module_nav = cx.new(|cx| {
            let mut modules = vec![
                Segment::new("library", "Library").tooltip(ui::shortcut_hint("Library", Command::ShowLibrary, cx)),
                Segment::new("develop", "Develop").tooltip(ui::shortcut_hint("Develop", Command::ShowDevelop, cx)),
            ];
            if crate::album::module::SUPPORTED {
                modules.push(Segment::new("album", "Album").tooltip(ui::shortcut_hint("Album", Command::ShowAlbum, cx)));
            }
            SegmentedControl::controlled("Modules", modules, Some("develop".into()))
        });
        let treatment = cx.new(|cx| {
            SegmentedControl::controlled(
                "Treatment",
                vec![Segment::new("color", crate::strings::text(cx, "Color")), Segment::new("bw", "Black & white")],
                Some(if settings.bw { "bw" } else { "color" }.into()),
            )
        });
        // On macOS and Linux, desktop preflight has already prepared Develop.
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        cx.background_executor()
            .spawn(async {
                let found = crate::imaging::gpu::open().await;
                // (In a browser this is the one place it is said: there is no log file there.)
                if found {
                    log::info!("Develop adapter: {}", crate::imaging::gpu::adapter_name().as_deref().unwrap_or("GPU (name unavailable)"));
                } else {
                    log::info!("Develop adapter: CPU (GPU disabled or unavailable)");
                }
            })
            .detach();
        let (histogram_view, histogram_subscriptions) = crate::histogram::new_view(cx);
        let (curve, curve_subscriptions) = crate::tone_curve::new_panel(cx);
        let (mixer, mixer_subscriptions) = crate::color_mixer::new_panel(cx);
        let (point_colours, point_subscriptions) = crate::point_colour_panel::new_panel(false, cx);
        let (mask_point_colours, mask_point_subscriptions) = crate::point_colour_panel::new_panel(true, cx);
        let (grading, grading_subscriptions) = crate::color_grading::new_panel(cx);
        let (detail, detail_subscriptions) = crate::detail_panel::new_panel(cx);
        let (lens_panel, lens_subscriptions) = crate::lens_panel::new_panel(cx);
        let (look, look_subscriptions) = crate::look_panels::new_panel(cx);
        let (negative, negative_subscriptions) = crate::negative_panel::new_panel(cx);
        let (picker, picker_subscriptions) = crate::white_picker::new_picker(cx);
        let (proof, proof_subscriptions) = crate::soft_proof::new_proof(cx);
        let (mask_controls, mask_subscriptions) = crate::masks_panel::new_controls(cx);
        let (retouch, retouch_subscriptions) = crate::retouch::new_tool(cx);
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
        let dates_panel = crate::dates::DatesPanel::new(cx);
        let search = cx.new(|_| {
            SearchField::new("Search photos")
                .placeholder("Search by keyword or file name")
                .debounce(Duration::from_millis(120))
        });
        let sort_select = cx.new(|_| {
            Select::controlled(
                "Sort",
                Sort::OPTIONS.iter().map(|&(id, label)| OptionItem::new(id, label)).collect(),
                Some("capture".into()),
            )
        });
        let thumb_size = cx.new(|_| Slider::controlled("Thumbnails", vec![4.0], 1.0, 8.0, 1.0));
        let presets = crate::presets::PresetStore::load(&crate::presets::presets_path());
        let (quick, quick_subscriptions) = crate::quick_develop::QuickPanel::new(&settings, &presets, cx);
        let mut preset_options = vec![OptionItem::new("default", "Default settings")];
        preset_options.extend(presets.all().into_iter().map(|p| OptionItem::new(p.id, p.name)));
        let preset_amount = cx.new(|_| PrecisionSlider::controlled("Preset amount", 100.0, 0.0, 200.0, 1.0).reset_value(100.0));
        let quick_preset = cx.new(|_| Select::controlled("Preset", preset_options, Some("default".into())));
        let keywords = cx.new(|_| {
            TagInput::new("Keywords").placeholder("Add keyword").validator(|value| {
                value.split('|').any(|part| part.chars().count() > 40)
                    .then(|| "Each keyword level is at most 40 characters".to_string())
            })
        });
        let keyword_panel = crate::keywords::KeywordPanel::new(window, cx);
        let metadata_panel = crate::photo_metadata::MetadataPanel::new(window, cx);
        let (timeline_nav, timeline_subscription) = crate::timeline::Navigation::new(cx);

        let mut subscriptions = vec![
            cx.subscribe(&module_nav, |this, _, e: &segmented_control::ValueChanged, cx| {
                match e.0.as_deref().and_then(Module::from_id) {
                    Some(Module::Album) => this.open_album_module(cx),
                    Some(module) => this.set_module(module, cx),
                    None => {},
                }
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
            cx.subscribe(&keywords, |this, _, e: &TagQueryChanged, cx| {
                this.suggest_keywords(&e.query, cx);
            }),
            cx.subscribe(&keywords, |this, _, e: &TagsChanged, cx| {
                let tags: Vec<String> = e.tags.iter().map(|t| t.value.clone()).collect();
                this.set_keywords(tags, cx);
            }),
            // Write pending changes before the app exits.
            cx.on_app_quit(|this, _| {
                if let Err(error) = this.quit_tasks() {
                    log::error!("Laika quit before it could save the catalog: {error}");
                }
                async {}
            }),
        ];
        subscriptions.extend(histogram_subscriptions);
        subscriptions.extend(curve_subscriptions);
        subscriptions.extend(mixer_subscriptions);
        subscriptions.extend(point_subscriptions);
        subscriptions.extend(mask_point_subscriptions);
        subscriptions.extend(grading_subscriptions);
        subscriptions.extend(detail_subscriptions);
        subscriptions.extend(lens_subscriptions);
        subscriptions.extend(look_subscriptions);
        subscriptions.extend(negative_subscriptions);
        subscriptions.extend(picker_subscriptions);
        subscriptions.extend(proof_subscriptions);
        subscriptions.extend(mask_subscriptions);
        subscriptions.extend(retouch_subscriptions);
        subscriptions.extend(filter_subscriptions);
        subscriptions.extend(quick_subscriptions);
        subscriptions.push(timeline_subscription);
        for (param, slider) in &sliders {
            let param = *param;
            subscriptions.push(cx.subscribe(
                slider,
                move |this, slider, e: &precision_slider::ChangeRequested, cx| {
                    this.slider_used = true;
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
                    this.quick.sync_param(param, value, cx);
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
            closing.update(cx, |this, cx| match this.quit_tasks() {
                Ok(()) => {
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    if this.take_quit_backup_warning(cx) {
                        return false;
                    }
                    true
                },
                Err(error) => {
                    this.keep_open_on_save_error(error, cx);
                    false
                }
            }).unwrap_or(true)
        });
        let timeline_list = ListState::new(0, ListAlignment::Top, px(0.0));
        // Repaint the scrubber's position marker as the timeline scrolls.
        let view = cx.entity().downgrade();
        timeline_list.set_scroll_handler(move |_, _, cx| {
            view.update(cx, |app, cx| {
                app.timeline_nav.scrolled();
                cx.notify();
            }).ok();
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
            map: Default::default(),
            album_workspace: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            album_output: Default::default(),
            timeline_list,
            timeline_nav,
            timeline_starts_at_four: false,
            timeline_file_dates: None,
            reveal_pending: false,
            selected,
            selection: Selection::single(selected),
            previous_selection: None,
            source: Source::All,
            library_index: RefCell::default(),
            filmstrip: Default::default(),
            filter: Default::default(),
            filter_bar,
            sort: Sort::CaptureTime,
            columns: 6,
            before: false,
            before_after: Default::default(),
            before_after_uses_default: true,
            comparison_grab: None,
            comparison_overlay,
            basic_open: true,
            effects_open: false,
            open_panels: Vec::new(),
            workspace: crate::workspace::Workspace::new(cx),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            second_window: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            cull_mode: Default::default(),
            zoom: Zoom::Fit,
            clipboard: None,
            sync_choices: None,
            sync_dialog: None,
            export_dialog: None,
            #[cfg(not(target_family = "wasm"))]
            print_dialog: None,
            #[cfg(not(target_family = "wasm"))]
            slideshow_dialog: None,
            #[cfg(not(target_family = "wasm"))]
            slideshow_window: None,
            #[cfg(not(target_family = "wasm"))]
            save_copy_open: false,
            #[cfg(all(not(target_family = "wasm"), not(target_os = "macos")))]
            save_copy_options: None,
            history_dialog: None,
            smart_editor: None,
            context_menu: None,
            hover: Default::default(),
            history_scroll: UniformListScrollHandle::new(),
            export_run: None,
            #[cfg(not(target_family = "wasm"))]
            clipboard_photo_cancel: None,
            activity: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            actions: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            publish_dialog: None,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            publish_progress: None,
            auto_sync: false,
            auto_sync_base: None,
            db,
            catalog_path,
            prefs,
            #[cfg(test)]
            test_preferences_path: None,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            system_access: Default::default(),
            prefs_enabled,
            safe_mode,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            updates,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            network,
            #[cfg(not(target_family = "wasm"))]
            diagnostics: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            lightroom_dialog: None,
            xmp_review_dialog: None,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            folder_watch: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            tether: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            catalog_transfer_dialog: None,
            generation: 0,
            saved_ui: None,
            catalog_dialog: None,
            reject_dialog: None,
            review,
            standard_preview_edge: DEVELOP_EDGE,
            crop_tool: None,
            tile_workers: None,
            last_ratio: 1,
            loupe_press: None,
            histogram_view,
            hdr_preview: Default::default(),
            aids: Default::default(),
            histogram_drag: None,
            curve,
            mixer,
            point_colours,
            mask_point_colours,
            grading,
            detail,
            alt_down: false,
            lens_panel,
            lens_database_ready: cfg!(any(target_os = "linux", target_os = "macos")),
            look,
            negative,
            picker,
            reference: Default::default(),
            proof,
            edit_in,
            masking: crate::masking::Masking::new(mask_controls),
            cutout_colour: None,
            annotate_panel: None,
            retouch,
            finder: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            display: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            preferences: None,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            main_window: gpui_pre::WindowHandle::new(window.window_handle().window_id()),
            help_dialog: None,
            develop_hint: None,
            seen_develop_hints: 0,
            slider_used: false,
            hint_pending: false,
            #[cfg(target_os = "linux")]
            menus: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            command_tools: Default::default(),
            collections_panel: Default::default(),
            folders_panel,
            dates_panel,
            target: None,
            smart: Default::default(),
            clip_overlay: ClipOverlay::default(),
            pixel_readout: None,
            dirty: HashSet::new(),
            deleted: HashSet::new(),
            undo_log: Default::default(),
            catalog_dirty: false,
            save_error,
            pending_write: None,
            pending_ui: None,
            last_saved: None,
            retry_task: None,
            failure_alert: None,
            toasts: Vec::new(),
            import_devices: Vec::new(),
            import_sources: None,
            backup_schedule: BackupSchedule::Weekly,
            auto_write_xmp: false,
            xmp_writing: HashSet::new(),
            xmp_rewrite: HashMap::new(),
            xmp_checking: false,
            quit_done: false,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            backup_watch: Default::default(),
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
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            welcome_pending: false,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            welcome_startup: !safe_mode && welcome == crate::region::Welcome::Always,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            welcome_when_empty: welcome != crate::region::Welcome::Never,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            welcome_dismissed: false,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            sample_session: None,
            importing: false,
            photos_sync: Default::default(),
            preview_error: None,
            preview: Preview::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            video_loupe: None,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            video_adjust_open: false,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            video_scrub: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            video_availability: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            people: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            similarity: Default::default(),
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
            quick,
            preset_dialog: None,
            keywords,
            keyword_panel,
            metadata_panel,
            viewport_subscription: None,
            flush_task: None,
            tasks: Vec::new(),
            _subscriptions: subscriptions,
        };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        this.init_preferences(window, cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if !safe_mode { this.watch_display(cx); }
        this.open_smart_previews();
        this.restore_activity();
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
        #[cfg(all(not(test), any(target_os = "macos", target_os = "linux")))]
        this.watch_import_sources(cx);
        #[cfg(all(not(test), any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        this.watch_import_devices(cx);
        // What the Photos library this catalog follows has gained and lost since.
        this.watch_photos_library(cx);

        this.subscribe_viewport(cx);
        this.subscribe_white_balance(cx);
        this.initialize_catalog_settings();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        this.watch_backups(cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        this.refresh_folder_watches(cx);
        this.save_now(cx);
        this.tile_workers = Some(crate::zoom::TileWorkers::start(cx));
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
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
        }
        // Other apps may have changed files while Laika was in the background.
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.check_files(None, cx);
                if this.module == Module::Album {
                    this.check_folders(cx);
                }
                // Back from an editor, perhaps: look at what was handed to it straight away.
                this.check_external_edits(cx);
                #[cfg(all(not(test), any(target_os = "macos", target_os = "linux")))]
                this.schedule_update_check(cx);
            } else {
                // ⌥ let go while another app is in front is never heard of.
                this.set_alt_down(false, cx);
            }
        });
        this._subscriptions.push(activation);
        if this.prefs_enabled && this.db.is_some() {
            let path = this.catalog_path.clone();
            this.change_preferences(cx, |prefs| prefs.opened(&path));
        }
        this.apply_ui_state(ui.as_ref(), cx);
        this.sync_controls(cx);
        this.sync_metadata(cx);
        this.sync_failure_alert(cx);
        this.request_develop(cx);
        this.check_files(None, cx);
        #[cfg(all(not(test), any(target_os = "macos", target_os = "linux")))]
        this.schedule_update_check(cx);
        this
    }

    /// Whether there is a selected photo, i.e. the catalog isn't empty.
    pub fn has_photos(&self) -> bool {
        self.catalog.contains(self.selected)
    }

    /// The selection and view, stored in the catalog so a relaunch returns to them.
    pub(crate) fn ui_state(&self) -> Value {
        let source = match &self.source {
            Source::All | Source::Similar => json!({ "kind": "all" }),
            Source::QuickCollection => json!({ "kind": "quick" }),
            Source::PreviousImport => json!({ "kind": "previous-import" }),
            Source::Folder(name) => json!({ "kind": "folder", "name": name }),
            Source::Collection(id) => json!({ "kind": "collection", "id": id }),
            Source::Missing => json!({ "kind": "missing" }),
            Source::Dates(period, starts_at_four) => json!({ "kind": "dates", "period": period.id(), "starts_at_four": starts_at_four }),
            Source::OnThisDay => json!({ "kind": "on-this-day" }),
            Source::Place(path) => json!({ "kind": "place", "path": path }),
        };
        let mut state = json!({
            "selected": self.selected,
            "module": self.module.id(),
            "album_workspace": self.album_workspace.to_json(),
            "metadata_view": self.metadata_panel.view.id(),
            "view": self.library_view.id(),
            "review_selection": self.review_selection_state(),
            "source": source,
            "filter": self.filter.to_json(),
            "filter_lock": self.filter_bar.lock,
            "folded_sets": self.collections_panel.collapsed.iter().filter(|id| self.catalog.collection(id).is_some()).collect::<std::collections::BTreeSet<_>>(),
            "sort": self.sort.id(),
            "columns": self.columns,
            "timeline_starts_at_four": self.timeline_starts_at_four,
            "timeline_boundary_in_preferences": true,
            "timeline_level": self.timeline_nav.level.id(),
            "timeline_events": self.timeline_nav.events,
            "timeline_collapsed": self.timeline_nav.collapsed.as_ref(),
            "white_picker": { "size": self.picker.size, "auto_dismiss": self.picker.auto_dismiss },
            "reference": self.reference.to_json(),
            "before_after": self.before_after.to_json(),
            "before_after_default": self.before_after_uses_default,
            "proof": self.proof.to_json(),
            "edit_watches": self.edit_in.watches.to_json(),
            "workspace": self.workspace_to_json(),
        });
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        { state["second_window"] = self.second_window.to_json(); }
        state
    }

    /// Write the selection and view when they change.
    pub fn save_ui_state(&mut self) {
        if self.db.is_none() {
            return;
        }
        let ui = self.ui_state();
        let latest = self.pending_ui.as_ref()
            .or_else(|| self.pending_write.as_ref().and_then(|write| write.batch.ui.as_ref()))
            .or(self.saved_ui.as_ref());
        if latest != Some(&ui) {
            self.pending_ui = Some(ui);
        }
    }

    /// Restore a stored selection and view. Anything that no longer applies (a removed photo or
    /// collection) falls back to the default.
    pub fn apply_ui_state(&mut self, ui: Option<&Value>, cx: &mut Context<Self>) {
        let ui = ui.cloned().unwrap_or(Value::Null);
        use crate::settings::{DEFAULT_COLUMNS, DEFAULT_LIBRARY_VIEW, DEFAULT_SORT, TIMELINE_DAY_BOUNDARY};
        if ui["timeline_starts_at_four"].as_bool() == Some(true)
            && ui["timeline_boundary_in_preferences"].as_bool() != Some(true)
            && !self.catalog.settings.contains(TIMELINE_DAY_BOUNDARY.definition.id)
            && self.catalog.settings.set(&TIMELINE_DAY_BOUNDARY, crate::library_behavior::DayBoundary::Four).is_ok()
        {
            self.catalog_dirty = true;
        }
        self.timeline_starts_at_four = self.catalog_setting(&TIMELINE_DAY_BOUNDARY).at_four();
        self.timeline_nav.restore(ui["timeline_level"].as_str(), cx);
        self.timeline_nav.events = ui["timeline_events"].as_bool().unwrap_or(false);
        self.timeline_nav.collapsed = Rc::new(serde_json::from_value(ui["timeline_collapsed"].clone()).unwrap_or_default());
        self.timeline_file_dates = None;
        use crate::before_after::{Layout, Mode};
        self.before_after = Layout::from_json(&ui["before_after"], Mode::default());
        self.before_after_uses_default = ui["before_after_default"].as_bool()
            .unwrap_or(self.before_after.mode() == Mode::default());
        if self.before_after_uses_default {
            self.before_after.set_mode(self.prefs.value(&crate::settings::COMPARISON_MODE));
        }
        self.before = false;
        self.comparison_grab = None;
        self.loupe.comparison.set(None);
        self.loupe.show_before.set(false);
        let text = |key: &str| ui.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        if let Some(id) = ui.get("selected").and_then(Value::as_u64).map(|id| id as PhotoId)
            && self.catalog.contains(id)
        {
            self.selected = id;
        }
        self.selection = Selection::single(self.selected);
        self.module = Module::from_id(&text("module")).unwrap_or(Module::Develop);
        self.album_workspace.restore(&ui["album_workspace"]);
        self.library_view = LibraryView::from_id(&text("view")).unwrap_or_else(|| self.prefs.value(&DEFAULT_LIBRARY_VIEW));
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.module == Module::Develop && self.has_photos() && self.photo().exif.video.is_some() {
            self.module = Module::Library;
            self.library_view = LibraryView::Loupe;
        }
        let field = |key: &str| ui.get("source").and_then(|s| s.get(key)).and_then(Value::as_str).map(str::to_string);
        self.source = match field("kind").as_deref() {
            Some("quick") => Source::QuickCollection,
            Some("previous-import") => Source::PreviousImport,
            Some("dates") => field("period").as_deref().and_then(crate::dates::DatePeriod::read)
                .map_or(Source::All, |period| Source::Dates(period, self.timeline_starts_at_four)),
            Some("on-this-day") => Source::OnThisDay,
            Some("place") => ui["source"]["path"].as_str().map(|path| Source::Place(path.to_owned())).unwrap_or(Source::All),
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
        self.sort = Sort::from_id(&text("sort")).unwrap_or_else(|| self.prefs.value(&DEFAULT_SORT));
        self.columns = ui["columns"].as_u64().unwrap_or(u64::from(self.prefs.value(&DEFAULT_COLUMNS))).clamp(2, 9) as usize;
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
        self.restore_workspace(&ui["workspace"]);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.second_window.restore(&ui["second_window"]);
        if self.module == Module::Album {
            self.restore_album_selection();
        }
        self.metadata_panel.set_view(crate::photo_metadata::View::parse(ui["metadata_view"].as_str()), cx);
        self.restore_watches(ui.get("edit_watches"), cx);
        self.reveal_stack_selection(cx);
        if self.date_limited() {
            self.reconcile_date_selection(cx);
        }
        self.restore_review_selection(&ui["review_selection"]);
        // Bring the controlled mkit controls in line with the restored state.
        let (sort, size) = (self.sort.id(), 10.0 - self.columns as f64);
        let module = self.module.id();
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
        let (painter, over, camera) = (loupe.clone(), loupe.clone(), loupe.clone());
        cx.new(|_| {
            Viewport::new("Photo", point(w, h), move |bounds, transform, window| {
                painter.paint(bounds, transform, window)
            })
            // The Navigator and the toolbar readout give zoom in true image pixels instead.
            .show_toolbar(false)
            .controlled(ViewTransform::default())
            .map_zoom_anchor(move |at, bounds| {
                camera.comparison.get().map_or(at, |layout| layout.camera_anchor(bounds, at))
            })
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
                this.retouch_pointer(e, cx);
                this.annotation_pointer(e, cx);
            }),
        ]);
    }

    pub fn photo(&self) -> &Photo {
        self.catalog.photo(self.selected)
    }

    /// The selected photo, marked for saving.
    pub fn photo_mut(&mut self) -> &mut Photo {
        self.note_develop_edit();
        self.dirty.insert(self.selected);
        self.catalog.photo_mut(self.selected)
    }

    // ---------------------------------------------------------------- navigation and selection

    pub fn set_module(&mut self, module: Module, cx: &mut Context<Self>) {
        if module == Module::Album && !crate::album::module::SUPPORTED {
            return;
        }
        let previous = self.module;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if module != Module::Library {
            self.clear_video_scrub(cx);
        }
        if module != Module::Develop {
            self.close_annotate(cx);
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.welcome_startup && self.has_photos() {
            self.welcome_startup = false;
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if module == Module::Develop {
            if self.has_photos() && self.photo().exif.video.is_some() {
                self.video_adjust_open = true;
                self.set_library_view(LibraryView::Loupe, cx);
                return;
            }
            self.close_video_loupe(cx);
        }
        if self.module != module {
            self.cancel_album_gesture(cx);
            self.cancel_album_focal(cx);
            self.stop_keyword_painter(cx);
            self.develop_hint = None;
            self.workspace.finish_drag();
            self.finish_comparison_drag(cx);
        }
        if module != Module::Develop {
            self.cancel_point_picker(cx);
            self.cancel_film_picker(cx);
            self.close_retouch(cx);
            self.close_crop_tool(true, cx);
        }
        self.module = module;
        if previous != module && self.hdr_preview != crate::hdr_preview::Mode::Standard {
            self.request_develop(cx);
        }
        if module == Module::Album {
            self.reconcile_album_selection(cx);
            if previous != Module::Album {
                self.check_folders(cx);
            }
        } else if module == Module::Library && previous == Module::Album {
            let order = self.visible_order();
            if !order.contains(&self.selected) && let Some(&first) = order.first() {
                self.select(first, cx);
            }
            self.prune_selection(cx);
        }
        if module != Module::Library || self.library_view != LibraryView::Timeline {
            self.timeline_nav.clear_scrubber();
        }
        self.reveal_stack_selection(cx);
        self.refresh_keyword_suggestions(cx);
        self.save_now(cx);
        let value = module.id();
        self.module_nav.update(cx, |nav, cx| nav.set_value(Some(value.into()), cx));
        // In Develop a photo of the followed library is worked on from its original.
        #[cfg(target_family = "wasm")]
        if module == Module::Develop {
            self.request_develop(cx);
        }
        cx.notify();
    }

    pub fn set_library_view(&mut self, view: LibraryView, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if view != LibraryView::Grid {
            self.clear_video_scrub(cx);
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if view != LibraryView::Loupe {
            self.close_video_loupe(cx);
        }
        if !matches!(view, LibraryView::Grid | LibraryView::Timeline) {
            self.stop_keyword_painter(cx);
        }
        self.library_view = view;
        self.set_module(Module::Library, cx);
        self.enter_library_view(view, cx);
        if view == LibraryView::Map { self.ensure_map_filmstrip(cx); }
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
                if let Some(index) = self.visible_order().iter().position(|&p| p == id) {
                    self.grid_scroll.scroll_to_item(index / self.columns.max(1), ScrollStrategy::Nearest);
                }
            }
            LibraryView::Gallery => {
                if let Some(&row) = self.gallery.as_ref().and_then(|g| g.row_of.get(&id)) {
                    self.gallery_scroll.scroll_to_item(row, ScrollStrategy::Nearest);
                }
            }
            LibraryView::Timeline => {
                self.timeline_nav.scrolled();
                if let Some(ix) = self.timeline_item_for_photo(id) {
                    self.timeline_list.scroll_to_reveal_item(ix);
                }
            }
            LibraryView::Map | LibraryView::Loupe | LibraryView::Compare | LibraryView::Survey => {}
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            LibraryView::People => {}
        }
    }

    /// How many photos up or down moves in the current view.
    fn vertical_step(&self) -> isize {
        match (self.module, self.library_view) {
            (Module::Develop | Module::Album, _) => 1,
            (Module::Library, LibraryView::Loupe | LibraryView::Compare | LibraryView::Survey) => 1,
            (Module::Library, LibraryView::Map) => 1,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            (Module::Library, LibraryView::People) => 1,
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
        self.expand_album_photo(cx);
    }

    /// A click on a photo in the grid, gallery, timeline or filmstrip: ⌘ adds or removes it, ⇧
    /// selects the run from the active photo, and a plain click selects it alone.
    pub fn click_photo(&mut self, id: PhotoId, modifiers: Modifiers, cx: &mut Context<Self>) {
        let visible = self.navigation_order();
        self.click_photo_in_order(id, modifiers, &visible, cx);
    }

    pub(crate) fn click_photo_in_order(&mut self, id: PhotoId, modifiers: Modifiers, visible: &[PhotoId], cx: &mut Context<Self>) {
        let click = if modifiers.secondary() {
            Click::Toggle
        } else if modifiers.shift {
            Click::Range
        } else {
            Click::Plain
        };
        let mut active = self.selected;
        self.selection.click(&mut active, id, click, visible);
        self.activate(active, cx);
        self.expand_album_photo(cx);
    }

    /// ⌘A: select every photo shown.
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        let order = self.navigation_order();
        if self.module == Module::Album {
            if let Some(&first) = order.first() {
                self.selection = Selection::from_photos(order.iter().copied());
                if !self.selection.contains(self.selected) {
                    self.activate(first, cx);
                }
                cx.notify();
            }
            return;
        }
        let visible = if self.module == Module::Library && self.library_view == LibraryView::Map && self.map.untagged {
            self.untagged_filmstrip(&order)
        } else {
            order
        };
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
        let visible = self.navigation_order();
        let Some(index) = visible.iter().position(|&id| id == self.selected) else { return };
        let next = (index as isize + delta).clamp(0, visible.len() as isize - 1) as usize;
        let mut active = self.selected;
        self.selection.click(&mut active, visible[next], Click::Range, &visible);
        self.activate(active, cx);
        self.expand_album_photo(cx);
    }

    /// After the filter or search changed: photos no longer shown leave a multi-selection.
    pub(crate) fn prune_selection(&mut self, cx: &mut Context<Self>) {
        if self.selection.len() < 2 {
            return;
        }
        let visible = self.selectable_order();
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
        self.selected_order().to_vec()
    }

    /// The photos an action applies to: the whole selection in the Library, as in Lightroom's
    /// grid, and only the active photo in Develop.
    pub fn targets(&self) -> Vec<PhotoId> {
        // In Loupe, Compare and Survey a key acts on the photo being looked at.
        let loupe_batch = self.library_view == LibraryView::Loupe && self.prefs.value(&crate::settings::LOUPE_BATCH);
        if self.module == Module::Album || (self.module == Module::Library && (!self.library_view.is_review() || loupe_batch)) {
            self.selected_photos()
        } else {
            vec![self.selected]
        }
    }

    /// Make `id` the active photo, leaving the rest of the selection as it is.
    /// The settings the loupe shows: with the crop tool open, the whole straightened photo.
    pub fn view_settings(&self, settings: Settings) -> Settings {
        if self.target == Some(crate::target::TargetTool::Film(crate::negative_panel::FilmSample::Base)) {
            let mut scan = Settings::default();
            scan.orientation = settings.orientation;
            scan.lens = settings.lens;
            for param in Param::LENS {
                scan.set(param, settings.get(param));
            }
            return scan;
        }
        // A profile pointed at in the browser is shown on the photo while the pointer is there.
        let mut view = crate::look_panels::with_hovered_profile(settings, self.look.hover);
        if self.crop_tool.is_some() {
            view.crop = settings.crop.uncropped();
            view.annotations = Default::default();
        }
        view
    }

    pub(crate) fn activate(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        if id != self.selected {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            self.close_video_loupe(cx);
            self.retouch.clear_selection();
            self.cancel_point_picker(cx);
            self.cancel_film_picker(cx);
        }
        // The crop tool works on one photo; moving on keeps its crop.
        if id != self.selected && self.crop_tool.is_some() {
            self.close_crop_tool(true, cx);
        }
        // A photo that was never developed (e.g. the first in a just-filled catalog) still needs
        // its controls and preview brought up.
        if id != self.selected {
            self.undo_log.end_text_edit();
        }
        if id != self.selected || self.preview.photo != Some(id) {
            // Write the photo being left (e.g. a drag still inside its debounce).
            self.save_now(cx);
            self.previous_selection = Some(self.selected);
            self.selected = id;
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            if self.module == Module::Develop && self.photo().exif.video.is_some() {
                self.set_library_view(LibraryView::Loupe, cx);
            }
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
        self.visible_order().to_vec()
    }

    pub(crate) fn step_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        // Compare moves its candidate and Survey moves within its tiles.
        if self.review.preview.is_none() && self.review_step(delta, cx) {
            return;
        }
        // An arrow key alone goes back to one photo.
        let visible = self.navigation_order();
        if visible.is_empty() {
            return;
        }
        let index = visible.iter().position(|&id| id == self.selected);
        if index.is_none() && self.module == Module::Album
            && self.album_workspace.filter == crate::album::module::TrayFilter::MissingAlt
        {
            self.select(visible[0], cx);
            return;
        }
        let index = index.map_or(0, |i| i as isize);
        let next = (index + delta).clamp(0, visible.len() as isize - 1) as usize;
        self.select(visible[next], cx);
    }

    pub(crate) fn navigation_order(&self) -> Rc<[PhotoId]> {
        if self.module == Module::Album { self.album_tray_order() } else { self.visible_order() }
    }

    pub fn set_source(&mut self, source: Source, cx: &mut Context<Self>) {
        // Unless the filter is locked, it stays behind with the source being left.
        let from = std::mem::replace(&mut self.source, source.clone());
        if from != source {
            self.timeline_nav.clear_scrubber();
        }
        self.filter_for_source(&from, &source, cx);
        let visible = self.visible_photos();
        if !visible.contains(&self.selected) && let Some(&first) = visible.first() {
            self.select(first, cx);
        }
        self.prune_selection(cx);
        self.save_ui_state();
        cx.notify();
    }

    // ---------------------------------------------------------------- editing

    /// Change the selected photo, then bring every control and the preview up to date.
    pub fn edit(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Photo)) {
        if !self.has_photos() || self.photo().exif.video.is_some() {
            return;
        }
        if self.module == Module::Library && crate::undo::SUPPORTED {
            let id = self.selected;
            let before = self.capture_photos(&[id], true);
            f(self.catalog.photo_mut(id));
            self.dirty.insert(id);
            self.record_catalog_and_photos(None, "develop settings", before, None);
        } else {
            f(self.photo_mut());
        }
        // Discrete edits are written now; only slider drags wait for the debounce.
        self.save_now(cx);
        self.sync_controls(cx);
        self.request_develop(cx);
        cx.notify();
    }

    /// Change every photo an action applies to, each from its own current state.
    pub fn edit_all(&mut self, label: &'static str, cx: &mut Context<Self>, f: impl Fn(&mut Photo)) -> usize {
        self.edit_photos(&self.targets(), label, cx, f)
    }

    pub(crate) fn edit_photos(
        &mut self, targets: &[PhotoId], label: &'static str, cx: &mut Context<Self>, f: impl Fn(&mut Photo),
    ) -> usize {
        let targets: Vec<_> = targets.iter().copied().filter(|&id| self.catalog.photo(id).exif.video.is_none()).collect();
        if targets.is_empty() { return 0; }
        let batch = crate::undo::SUPPORTED && (self.module == Module::Library || targets.len() > 1);
        let before = if batch { self.capture_photos(&targets, true) } else { Vec::new() };
        if !batch {
            self.note_develop_edit();
        }
        for &id in &targets {
            self.dirty.insert(id);
            f(self.catalog.photo_mut(id));
        }
        let count = if batch { self.record_catalog_and_photos(None, label, before, None) } else { targets.len() };
        if batch {
            self.auto_sync_base = self.has_photos().then(|| (self.selected, self.photo().settings));
        }
        self.save_now(cx);
        self.sync_controls(cx);
        self.request_develop(cx);
        cx.notify();
        count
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
        let defaults = self.catalog_setting(&crate::settings::DEVELOP_DEFAULTS);
        let count = self.edit_all("reset settings", cx, |photo| {
            photo.settings = defaults.for_photo(photo);
            let key = format!("reset-{}", photo.history.len());
            let label = if crate::develop_defaults::SUPPORTED { "Default settings" } else { "Reset" };
            photo.record(key, label, "");
        });
        self.notice_batch(count, |n| format!("Reset {n} photos"), cx);
    }

    pub(crate) fn previous_photo_id(&self) -> Option<PhotoId> {
        self.previous_selection.filter(|&id| self.catalog.contains(id))
    }

    pub fn apply_previous(&mut self, cx: &mut Context<Self>) {
        let Some(previous) = self.previous_photo_id() else { return };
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
        let count = self.edit_all("quick develop", cx, |photo| {
            let v = photo.settings.get(param) + delta;
            photo.set_param(param, v);
        });
        let amount = if param == Param::Exposure { format!("{delta:+.2} EV") } else { format!("{delta:+.0}") };
        self.notice_batch(count, |n| format!("{} {amount} on {n} photos", param.label()), cx);
    }

    /// Change a catalog field of every targeted photo as one operation.
    pub(crate) fn mark_all(&mut self, label: &'static str, cx: &mut Context<Self>, edit: impl Fn(&mut Photo)) -> usize {
        self.mark_photos(&self.targets(), label, None, cx, edit)
    }

    pub fn set_rating(&mut self, rating: u8, toggle: bool, cx: &mut Context<Self>) {
        let rating = if toggle && self.photo().rating == rating { 0 } else { rating };
        let ids = self.rating_and_flag_targets();
        let count = self.mark_photos(&ids, "rating", None, cx, |photo| photo.rating = rating);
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
        let count = self.mark_all("quick collection", cx, |photo| photo.quick_collection = added);
        let (verb, preposition) = if added { ("Added", "to") } else { ("Removed", "from") };
        let what = if count > 1 { format!("{count} photos") } else { name };
        self.show_notice(format!("{verb} {what} {preposition} the quick collection"), cx);
    }

    /// The keyword field changed. It shows the active photo's keywords, so what was added or
    /// removed there is added to or removed from every targeted photo.
    fn set_keywords(&mut self, tags: Vec<String>, cx: &mut Context<Self>) {
        let before = self.photo().keywords.clone();
        let tags = if crate::keywords::SUPPORTED { self.canonical_keywords(tags) } else { tags };
        let added: Vec<String> = tags.iter().filter(|t| !before.contains(t)).cloned().collect();
        let removed: Vec<String> = before.iter().filter(|t| !tags.contains(t)).cloned().collect();
        if added.is_empty() && removed.is_empty() {
            self.sync_metadata(cx);
            return;
        }
        self.remember_keywords(&added);
        let active = self.selected;
        let count = self.mark_all("keywords", cx, |photo| {
            if photo.id == active {
                photo.keywords = tags.clone();
                return;
            }
            photo.keywords.retain(|k| !removed.contains(k));
            photo.keywords.extend(added.iter().filter(|k| !photo.keywords.contains(k)).cloned().collect::<Vec<_>>());
        });
        self.sync_metadata(cx);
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
        let Some(name) = self.catalog.collection(&collection).filter(|c| c.takes_photos()).map(|c| c.name.clone()) else { return };
        let before = self.catalog_before();
        let removed = self.catalog.remove_from_collection(&collection, &ids);
        if removed == 0 {
            return;
        }
        self.record_catalog(before, "remove photos from collection");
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
        if crate::before_after::SUPPORTED && (!self.has_photos() || self.module != Module::Develop) {
            return;
        }
        self.close_retouch(cx);
        self.before = !self.before;
        self.finish_comparison_drag(cx);
        self.loupe.show_before.set(self.before && !crate::before_after::SUPPORTED);
        if self.before && crate::before_after::SUPPORTED && self.reference.on {
            self.reference.on = false;
            self.save_ui_state();
        }
        if self.before && self.has_photos() {
            let view = self.view_settings(self.photo().settings);
            let key = self.before_key(view);
            if self.preview.photo != Some(self.selected) || self.preview.before_key.as_ref() != Some(&key) {
                self.request_develop(cx);
            }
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
        self.quick.sync_controls(&settings, cx);
        let treatment = if settings.bw { "bw" } else { "color" };
        self.treatment.update(cx, |t, cx| t.set_value(Some(treatment.into()), cx));
        self.sync_white_balance(cx);
        self.sync_preset_amount(cx);
        self.sync_negative_controls(cx);
        if settings.bw {
            self.cancel_point_picker(cx);
        }
        self.sync_point_colours(crate::point_colour_panel::ColourScope::Photo, cx);
        if let Some(index) = self.selected_mask() {
            self.sync_point_colours(crate::point_colour_panel::ColourScope::Mask(index), cx);
        }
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
        self.keywords.update(cx, |k, cx| k.set_tags(tags, cx));
        self.refresh_keyword_suggestions(cx);
        self.sync_metadata_panel(cx);
    }

    // ---------------------------------------------------------------- background develop

    /// Develop the selected photo in the background. Edits made while a job runs coalesce into
    /// one follow-up job, so dragging a slider never queues up stale work.
    pub fn request_develop(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() || self.photo().exif.video.is_some() {
            return;
        }
        self.preview.dirty = true;
        if !self.preview.running {
            self.start_develop(cx);
        }
    }

    fn before_key(&self, view: Settings) -> BeforeKey {
        let settings = self.before_settings(view);
        let pass = if crate::before_after::SUPPORTED && self.show_mode() == Show::Photo {
            self.proof_pass()
        } else {
            None
        };
        let space = crate::display::loupe_space(pass.as_ref());
        BeforeKey { settings, pass, space }
    }

    fn start_develop(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() || self.photo().exif.video.is_some() {
            self.preview.dirty = false;
            return;
        }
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
        if reload {
            self.preview.before_key = None;
        }
        let prepared = if same_photo && !reload { self.preview.prepared.clone() } else { None };
        let clip = self.clip_overlay;
        let show = self.show_mode();
        let range = self.hdr_preview_mode();
        let show_cutout = show == Show::Photo && self.crop_tool.is_none();
        let cutout_stamp = (show_cutout && crate::imaging::cutout::active(&view)).then(|| origin.cache_key());
        // The sharpening mask is not a photo to proof.
        let pass = self.proof_pass().filter(|_| show == Show::Photo);
        let proofing = pass.clone();
        // Into the display's own colour space, or the one the proof takes it on from.
        let space = crate::display::loupe_space(pass.as_ref());
        let screen = crate::imaging::space::display();
        let cutout_display = screen.clone();
        let into = space.clone();
        let before_key = self.before.then(|| self.before_key(view))
            .filter(|key| !same_photo || self.preview.before_key.as_ref() != Some(key));
        // The mixer's tool reads colours from a develop without the mixer; a new one is only
        // needed when something other than the mixer has changed.
        let reference = crate::color_mixer::reference_settings(view);
        let need_reference = matches!(self.target, Some(crate::target::TargetTool::Mixer(_)))
            && !(same_photo && self.preview.mixer_reference.as_ref().is_some_and(|r| r.settings == reference));
        let need_point = matches!(self.target, Some(crate::target::TargetTool::PointColour(_)))
            && !(same_photo && !reload && self.preview.point_reference.as_ref().is_some_and(|r| r.settings == view));
        let thumb_source = self.thumbs.get(&id)
            .filter(|thumb| thumb.settings != settings || (photo.as_shot.is_none() && thumb.source.as_shot.is_some()))
            .map(|thumb| thumb.source.clone());
        let generation = self.generation;
        let edge = self.standard_preview_edge;
        let job = cx.background_executor().spawn_with_priority(Priority::High, async move {
            let prepared = match prepared {
                Some(prepared) => prepared,
                None => Arc::new(Prepared::new(Arc::new(load_source(&origin, Some(edge))?))),
            };
            let as_shot = prepared.source.as_shot;
            // A RAW's first develop is when its As-shot white becomes known.
            let white = as_shot.unwrap_or(white);
            // On the GPU when there is one; the sharpening mask is the CPU's alone.
            let started = web_time::Instant::now();
            let mut extended = (range != crate::hdr_preview::Mode::Standard)
                .then(|| crate::imaging::develop::develop_hdr(&prepared, &view, white));
            if show == Show::Photo && !view.annotations.is_empty()
                && let Some(hdr) = &mut extended
            {
                let mut pixels = crate::imaging::output::Rgb16::from_raw(hdr.width, hdr.height, std::mem::take(&mut hdr.rgb))
                    .expect("developed HDR pixels match their frame");
                view.annotations.composite(&mut pixels, &crate::imaging::space::Target::SRGB, true);
                hdr.rgb = pixels.into_raw();
            }
            let on_gpu = if show == Show::Photo && extended.is_none() {
                crate::imaging::gpu::develop_to_async(&prepared, &view, white, &into).await
            } else { None };
            let by_gpu = on_gpu.is_some();
            let mut main = if let Some(extended) = &extended {
                crate::imaging::hdr::preview(extended, &into, range.is_hdr())
            } else {
                on_gpu.unwrap_or_else(|| develop_to(&prepared, &view, white, show, &into))
            };
            let main_took = started.elapsed();
            let clean = match &proofing {
                Some(pass) => pass.finish(&mut main, clip, || develop_to(&prepared, &view, white, show, &pass.gamut())),
                None => {
                    let clean = clip.any().then(|| main.bgra.clone());
                    if range.is_hdr() {
                        if clip.any() && let Some(extended) = &extended {
                            crate::imaging::hdr::mark_clipping(&mut main, extended, clip.for_display(&into));
                        }
                    } else if !matches!(show, Show::Spots(_)) {
                        mark_clipping(&mut main, clip.for_display(&into));
                    }
                    clean
                }
            };
            if let Some(stamp) = cutout_stamp
                && let Ok(Some(alpha)) = crate::imaging::cutout::Matte::build(&view, &prepared, (main.width, main.height), &stamp)
            {
                alpha.preview(&mut main, view.cutout_background, &cutout_display);
            }
            let reference = need_reference.then(|| (reference, develop(&prepared, &reference, white)));
            let point_reference = need_point.then(|| {
                develop_to(&prepared, &view, white, Show::PointColourInput, &crate::imaging::space::Target::point_colour_reference())
            });
            let before = if let Some(key) = before_key {
                let settings = key.settings;
                let on_gpu = crate::imaging::gpu::develop_to_async(&prepared, &settings, white, &key.space).await;
                let developed = on_gpu.unwrap_or_else(|| develop_to(&prepared, &settings, white, Show::Photo, &key.space));
                Some((key, developed))
            } else {
                None
            };
            // The filmstrip's thumbnail follows the edit. It is developed once for each step,
            // so its blurs are only worked out when the settings use them.
            let thumb = thumb_source.map(|source| develop(&Prepared::for_one_develop(source), &settings, white));
            note_timing(|| {
                format!(
                    "develop photo {id} {} {}x{} processing {:.2} ms, whole job {:.2} ms",
                    if by_gpu { "gpu" } else { "cpu" },
                    main.width,
                    main.height,
                    main_took.as_secs_f64() * 1e3,
                    started.elapsed().as_secs_f64() * 1e3
                )
            });
            #[cfg(target_os = "macos")]
            let edr_image = extended.filter(|_| range.is_hdr()).map(Arc::new);
            Ok(DevelopOutput {
                as_shot, prepared, main, clean, reference, point_reference, before, thumb,
                #[cfg(target_os = "macos")]
                edr_image,
            })
        });
        self.preview.task = Some(cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let result = DevelopResult { generation, id, settings, view, clip, show, range, pass, space, screen, outcome };
            this.update(cx, |this, cx| this.finish_develop(result, cx)).ok();
        }));
    }

    fn finish_develop(&mut self, result: DevelopResult, cx: &mut Context<Self>) {
        if result.generation != self.generation {
            return; // From a catalog that has since been closed.
        }
        self.preview.running = false;
        if result.screen != crate::imaging::space::display() || result.range != self.hdr_preview_mode() {
            self.request_develop(cx);
            return;
        }
        if !self.catalog.contains(result.id) || !self.has_photos() {
            // A catalog removal may have landed while this preview was developing.
            self.request_develop(cx);
            cx.notify();
            return;
        }
        note_timing(|| format!("photo {} preview callback", result.id));
        self.refresh_source_status(cx); // The file may have come or gone since it was last asked about.
        let DevelopResult { id, settings, view, clip, show, range, pass, space, outcome, .. } = result;
        if self.preview.photo != Some(id) {
            self.preview.before_key = None;
            self.preview.prepared = None;
            self.preview.shown_settings = None;
            self.preview.mixer_reference = None;
            self.preview.point_reference = None;
            self.pixel_readout = None;
            if let Some(old) = self.loupe.before.borrow_mut().take() {
                cx.drop_image(old, None);
            }
        }
        self.preview.photo = Some(id);
        match outcome {
            Err(message) => {
                self.preview_error = Some(message);
                self.preview.shown_settings = None;
                self.preview.histogram = Histogram::default();
                self.loupe.range.set(crate::hdr_preview::Mode::Standard);
                #[cfg(target_os = "macos")]
                self.loupe.edr_image.borrow_mut().take();
                if let Some(old) = self.loupe.image.borrow_mut().take() {
                    cx.drop_image(old, None);
                }
                if self.selected != id {
                    self.start_develop(cx);
                }
            }
            Ok(output) => {
                #[cfg(target_os = "macos")]
                self.loupe.edr_image.replace(output.edr_image);
                let DevelopOutput { as_shot, prepared, main, clean, reference, point_reference, before, thumb, .. } = output;
                self.loupe.range.set(range);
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
                if let Some(developed) = point_reference {
                    self.preview.point_reference = Some(crate::color_mixer::MixerReference {
                        settings: view,
                        width: developed.width as usize,
                        bgra: Arc::new(developed.bgra),
                    });
                } else if !matches!(self.target, Some(crate::target::TargetTool::PointColour(_))) {
                    self.preview.point_reference = None;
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
                self.preview.shown_settings = Some(view);
                self.preview.histogram = main.histogram.clone();
                self.preview.space = space.clone();
                let image = render_shown(main);
                if let Some(old) = self.loupe.image.borrow_mut().replace(image) {
                    cx.drop_image(old, None);
                }
                #[cfg(test)]
                {
                    self.preview.installed = Some(std::time::Instant::now());
                }
                // The picker's loupe shows the photo as it now is.
                self.read_picker(cx);
                if let Some((key, before)) = before {
                    if let Some(old) = self.loupe.before.borrow_mut().replace(render_shown(before)) {
                        cx.drop_image(old, None);
                    }
                    self.preview.before_key = Some(key);
                    self.comparison_overlay.update(cx, |_, cx| cx.notify());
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
                let before_changed = self.before && self.preview.before_key.as_ref() != Some(&self.before_key(view));
                if self.preview.dirty || stale || before_changed {
                    self.start_develop(cx);
                }
            }
        }
        self.sync_viewport(cx);
        self.viewport.update(cx, |_, cx| cx.notify());
        self.pump_thumbs(cx);
        cx.notify();
    }

    // ---------------------------------------------------------------- saving

    /// Batch slider drags: write shortly after the last change. After a failure the retry timer
    /// takes over instead.
    fn schedule_flush(&mut self, cx: &mut Context<Self>) {
        if self.flush_task.is_some() || self.pending_write.is_some() || self.save_error.is_some() || !self.has_unsaved() {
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
        let activity = self.activity_button(cx);
        let export_progress = if crate::activity::SUPPORTED { None } else { self.render_export_progress(cx) };
        #[cfg(not(any(target_os = "macos", target_family = "wasm")))]
        let diagnostics = Some(
            Button::new("Diagnostics…")
                .id(ui::id("header-diagnostics"))
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .on_click(cx.listener(|this, _, window, cx| this.save_diagnostics(window, cx))),
        );
        #[cfg(any(target_os = "macos", target_family = "wasm"))]
        let diagnostics = None::<Button>;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let return_from_samples = self.sample_session.is_some().then(|| {
            Button::new("Return to my catalog")
                .id(ui::id("welcome-leave-samples"))
                .variant(ButtonVariant::Outline)
                .size(ButtonSize::Small)
                .on_click(cx.listener(|this, _, _, cx| this.close_sample_catalog(cx)))
        });
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let return_from_samples = None::<Button>;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let update_badge = self.render_update_badge(cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let offline_badge = self.offline_badge(cx);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let offline_badge = None::<Button>;
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let update_badge = None::<Tooltip>;
        let show_import = host::FILES && return_from_samples.is_none();
        div()
            .h(ui::scaled(layout::HEADER, cx))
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
                    .child(div().min_w(px(0.0)).overflow_hidden().child(if host::CATALOG_FILES {
                        Tooltip::new(
                            ui::shortcut_hint("Catalogs", Command::OpenCatalogs, cx),
                            div()
                                .id("catalog-switcher")
                                .flex()
                                .min_w(px(0.0))
                                .items_center()
                                .gap(px(t.spacing.xsmall))
                                .h(px(t.controls.xsmall))
                                .px(px(t.spacing.small))
                                .rounded(px(t.radii.medium))
                                .cursor_pointer()
                                .text_color(p.text_muted)
                                .hover(move |s| s.bg(p.muted).text_color(p.text))
                                .child(div().min_w(px(0.0)).truncate().child(self.catalog.name.clone()))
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
                    }))
                    .child(div().flex_none().whitespace_nowrap().child(save_status))
                    .children(export_progress),
            )
            .child(div().debug_selector(|| "module-switcher".into())
                .w(ui::scaled(if crate::album::module::SUPPORTED { 244.0 } else { 176.0 }, cx))
                .flex_none().child(self.module_nav.clone()))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_end()
                    .gap(px(t.spacing.small))
                    .children(update_badge)
                .children(offline_badge)
                    .children(activity)
                    .children(diagnostics)
                    // Each of these needs something a browser page doesn't have: another
                    // program to hand photos to, or files to read and write.
                    .children(host::PROGRAMS.then(|| {
                        mkit::tooltip::Tooltip::new(
                            ui::shortcut_hint("Edit in another app", Command::EditIn, cx),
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
                    .children(return_from_samples)
                    .children(show_import.then(|| {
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

impl Laika {
    pub(crate) fn quit_app(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        match self.quit_tasks() {
            Ok(()) => {
                if self.take_quit_backup_warning(cx) { return; }
            }
            Err(error) => {
                self.keep_open_on_save_error(error, cx);
                return;
            }
        }
        cx.quit();
    }
}

impl Render for Laika {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let t = theme(cx);
        self.frame += 1;
        self.focus_search_when_drawn(window, cx);
        self.loupe.scale_factor.set(window.scale_factor());
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            self.sync_display(window, cx);
            let selected = self.prefs.value(&crate::settings::PREVIEW_PIXELS);
            let edge = if selected > 0 {
                selected
            } else {
                window.display(cx).map_or(DEVELOP_EDGE, |display| {
                    let size = display.bounds().size;
                    (f32::from(size.width).max(f32::from(size.height)) * window.scale_factor()).round().clamp(800.0, 4096.0) as u32
                })
            };
            if edge != self.standard_preview_edge {
                self.standard_preview_edge = edge;
                self.preview.reload = true;
                self.clear_large_previews(cx);
                if self.module == Module::Develop {
                    self.request_develop(cx);
                }
            }
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if let Some(cull) = self.render_cull_mode(window, cx) {
            #[cfg(target_os = "macos")]
            self.sync_edr(window, cx, true);
            return cull.into_any_element();
        }
        let comparison = self.comparison_layout();
        let comparison_changed = self.loupe.comparison.replace(comparison) != comparison;
        if comparison_changed {
            self.viewport.update(cx, |_, cx| cx.notify());
        }
        let proofing = self.proof.on;
        if comparison_changed || self.comparison_overlay.read(cx).proofing != proofing {
            self.comparison_overlay.update(cx, |overlay, cx| {
                overlay.proofing = proofing;
                cx.notify();
            });
        }
        self.sync_viewport(cx);
        self.request_tiles(window, cx);
        self.run_auto_sync(cx);
        self.sync_develop_aids(cx);
        if self.module == Module::Develop {
            if self.scope_view() == crate::view_aids::Scope::Histogram {
                self.sync_histogram(cx);
            }
            self.sync_curve(cx);
            self.sync_mixer(cx);
            self.sync_grading(cx);
            self.sync_lens(cx);
        }
        self.sync_detail(window, cx);
        self.sync_look(cx);
        self.sync_picker(cx);
        self.sync_retouch_controls(cx);
        self.sync_proof(cx);
        self.sync_masking(cx);
        self.sync_finder(cx);
        self.sync_filter_bar(cx);
        self.sync_folders(cx);
        self.request_profile_thumbs(cx);
        self.request_detail_pane(cx);
        self.sync_source_status(cx);
        self.save_ui_state();
        self.schedule_flush(cx);
        let has_photos = self.has_photos();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let welcome_visible = self.on_welcome_screen();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let welcome_visible = false;
        let chromeless =
            has_photos && !welcome_visible && self.module == Module::Library && self.library_view == LibraryView::Gallery;
        let lights = if self.module == Module::Library { self.review.lights.chrome_opacity() } else { 1.0 };
        let top_shown = self.workspace.shown(self.module, crate::workspace::Edge::Top);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let offline_footer = if chromeless || !top_shown { self.offline_badge(cx) } else { None };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let offline_footer = None::<Button>;
        let header = (!chromeless && top_shown).then(|| {
            div().debug_selector(|| "workspace-top".into()).flex_none().opacity(lights).child(self.render_header(cx))
        });
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let display_status = (!has_photos && !self.workspace.clear_view(self.module)).then(|| div()
            .flex_none()
            .flex()
            .justify_end()
            .border_t_1()
            .border_color(p.border)
            .bg(p.surface)
            .px(px(8.0))
            .child(self.display_status(cx)));
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let display_status = None::<gpui_pre::Div>;
        let preview = self.render_preview_overlay(cx);
        self.review.release_focus(&self.focus, window, cx);
        // Develop's loupe too: its own arrow keys would pan instead of changing photo.
        if self.loupe.bounds.get().is_some() && gpui_pre::Focusable::focus_handle(self.viewport.read(cx), cx).is_focused(window) {
            window.focus(&self.focus, cx);
        }
        let body = match self.module {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            _ if welcome_visible => self.render_welcome(cx).into_any_element(),
            Module::Album => self.render_album(window, cx),
            _ if !has_photos => self.render_empty_catalog(cx).into_any_element(),
            Module::Develop => self.render_develop(window, cx).into_any_element(),
            Module::Library => self.render_library(window, cx).into_any_element(),
        };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let lightroom_dialog = self.lightroom_dialog.as_ref().map(|import| import.dialog.clone());
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let lightroom_dialog = None::<Entity<Dialog>>;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let catalog_transfer_dialog = self.catalog_transfer_dialog.as_ref().map(|transfer| transfer.dialog.clone());
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let catalog_transfer_dialog = None::<Entity<Dialog>>;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let folder_watch_dialog = self.watch_review_dialog();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let folder_watch_dialog = None::<Entity<Dialog>>;
        let toasts = self.render_toasts(cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let actions_dialog = self.actions.editor.as_ref().map(|(dialog, _)| dialog.clone());
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let actions_dialog = None::<Entity<Dialog>>;
        #[cfg(not(target_family = "wasm"))]
        let diagnostics_dialog = self.diagnostics_dialog();
        #[cfg(target_family = "wasm")]
        let diagnostics_dialog = None::<Entity<Dialog>>;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let update_dialog = self.update_dialog();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let update_dialog = None::<Entity<Dialog>>;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let (enabled_menu_commands, command_surfaces) = {
            let mut enabled = self.enabled_commands(cx);
            let surfaces = self.command_surfaces(&enabled, cx);
            if self.command_tools.palette_open() {
                enabled.retain(|command| matches!(command, Command::OpenCommandPalette | Command::Quit));
            }
            (enabled, surfaces)
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let command_surfaces = None::<gpui_pre::AnyElement>;
        #[cfg(target_os = "linux")]
        let menu_bar = top_shown.then(|| self.render_menu_bar(&enabled_menu_commands, cx));
        #[cfg(not(target_os = "linux"))]
        let menu_bar = None::<gpui_pre::AnyElement>;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let safe_mode = self.safe_mode.then(|| self.render_safe_mode(cx));
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let safe_mode = None::<gpui_pre::Div>;
        #[cfg(target_os = "macos")]
        self.sync_edr(window, cx,
            preview.is_some() || lightroom_dialog.is_some() || catalog_transfer_dialog.is_some() || self.xmp_review_dialog.is_some()
                || folder_watch_dialog.is_some() || diagnostics_dialog.is_some() || update_dialog.is_some() || actions_dialog.is_some());
        let root = div()
            .id("laika")
            .key_context(match (self.module, self.library_view) {
                (Module::Develop, _) => "Laika LaikaDevelop",
                (Module::Album, _) => "Laika LaikaAlbum",
                (Module::Library, LibraryView::Timeline) if self.stack_view() => "Laika LaikaTimeline LaikaStack",
                (Module::Library, LibraryView::Timeline) => "Laika LaikaTimeline",
                _ if self.stack_view() => "Laika LaikaStack",
                (Module::Library, LibraryView::Survey) => "Laika LaikaSurvey",
                _ => KEY_CONTEXT,
            })
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(p.background)
            .text_color(p.text)
            .text_size(px(t.typography.body))
            .map(|root| {
                #[cfg(any(target_os = "macos", target_os = "linux", target_family = "wasm"))]
                let root = root.font_family(ui::SANS);
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                let root = root.on_action(cx.listener(|this, _: &OpenTether, _, cx| this.open_tether(cx)))
                    .on_action(cx.listener(|this, _: &SecondWindow, window, cx| this.toggle_second_window(window, cx)));
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                let root = root.on_action(cx.listener(|this, _: &CullMode, window, cx| this.start_cull_mode(window, cx)));
                root
            })
            .on_mouse_move(cx.listener(|this, event: &gpui_pre::MouseMoveEvent, window, cx| {
                this.drag_filmstrip(event, cx);
                this.drag_comparison(event, cx);
                this.drag_workspace(event, window, cx);
                this.drag_timeline_scrubber(event, cx);
                if event.pressed_button == Some(gpui_pre::MouseButton::Left) {
                    this.drag_album_resize(event.position, event.modifiers, cx);
                    this.drag_album_focal(event.position, cx);
                }
            }))
            .on_mouse_up(gpui_pre::MouseButton::Left, cx.listener(|this, event, _, cx| {
                this.finish_keyword_stroke(cx);
                this.finish_filmstrip_drag();
                this.workspace.finish_drag();
                this.finish_comparison_drag(cx);
                this.finish_timeline_scrub(event, cx);
                this.finish_album_pointer(event.position, event.modifiers, cx);
                this.finish_album_focal(event.position, cx);
            }))
            .on_mouse_up_out(gpui_pre::MouseButton::Left, cx.listener(|this, event, _, cx| {
                this.finish_keyword_stroke(cx);
                this.finish_filmstrip_drag();
                this.workspace.finish_drag();
                this.finish_comparison_drag(cx);
                this.finish_timeline_scrub(event, cx);
                this.cancel_album_gesture(cx);
                this.cancel_album_focal(cx);
            }))
            .on_modifiers_changed(cx.listener(|this, e: &gpui_pre::ModifiersChangedEvent, window, cx| {
                if this.alt_down != e.modifiers.alt {
                    this.set_alt_down(e.modifiers.alt, cx);
                }
                this.drag_album_resize(window.mouse_position(), e.modifiers, cx);
            }))
            .on_action(cx.listener(|this, _: &Undo, _, cx| this.undo(cx)))
            .on_action(cx.listener(|this, _: &Redo, _, cx| this.redo(cx)))
            .when(crate::host::FILES, |root| {
                #[cfg(not(target_family = "wasm"))]
                let root = root
                    .on_action(cx.listener(|this, _: &CopyPhoto, _, cx| this.copy_photo(cx)))
                    .on_action(cx.listener(|this, _: &PastePhoto, _, cx| this.paste_photo(cx)));
                root
            })
            .on_action(cx.listener(|this, _: &ShowLibrary, _, cx| this.set_library_view(LibraryView::Grid, cx)))
            .on_action(cx.listener(|this, _: &ShowAlbum, window, cx| {
                this.open_album_module(cx);
                window.focus(&this.focus, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowGallery, _, cx| this.set_library_view(LibraryView::Gallery, cx)))
            .on_action(cx.listener(|this, _: &ShowMap, window, cx| {
                if crate::map::SUPPORTED {
                    this.set_library_view(LibraryView::Map, cx);
                    this.show_map_filmstrip(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowTimeline, _, cx| this.set_library_view(LibraryView::Timeline, cx)))
            .on_action(cx.listener(|this, _: &TimelineNewest, _, cx| this.travel_timeline(Travel::Newest, cx)))
            .on_action(cx.listener(|this, _: &TimelineOldest, _, cx| this.travel_timeline(Travel::Oldest, cx)))
            .on_action(cx.listener(|this, _: &TimelineMonthUp, _, cx| this.travel_timeline(Travel::MonthUp, cx)))
            .on_action(cx.listener(|this, _: &TimelineMonthDown, _, cx| this.travel_timeline(Travel::MonthDown, cx)))
            .on_action(cx.listener(|this, _: &TimelineYearUp, _, cx| this.travel_timeline(Travel::YearUp, cx)))
            .on_action(cx.listener(|this, _: &TimelineYearDown, _, cx| this.travel_timeline(Travel::YearDown, cx)))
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
                if this.module == Module::Album {
                    let preview = this.cancel_album_gesture(cx);
                    let focal = this.cancel_album_focal(cx);
                    let drag = cx.stop_active_drag(window);
                    if preview || focal || drag { return; }
                }
                if this.dismiss_timeline_calendar(window, cx) || this.cancel_scrub_range(cx) {
                    return;
                }
                // Escape with the import sheet open closes it; mid-import, that cancels the import.
                if let Some((_, view, _)) = &this.import_dialog {
                    let view = view.clone();
                    cx.defer(move |cx| view.update(cx, |view, cx| view.escape(cx)));
                } else if this.painting_keywords() {
                    this.stop_keyword_painter(cx);
                } else if this.picker.on {
                    // Esc puts the white balance picker away: nothing is edited.
                    this.close_white_picker(cx);
                } else if this.retouch.mode().is_some() {
                    this.cancel_retouch(cx);
                } else if this.cancel_point_picker(cx) || this.cancel_film_picker(cx) {
                    return;
                } else if this.masking.on {
                    // Esc drops a gradient waiting to be drawn, then puts the masking tool away.
                    if this.masking.pending.take().is_none() {
                        this.close_masking(cx);
                    }
                    cx.notify();
                } else if this.crop_tool.is_some() {
                    // Esc leaves the crop tool, putting back the crop it opened with.
                    this.close_crop_tool(false, cx);
                } else if this.annotate_panel.is_some() {
                    this.close_annotate(cx);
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
                if this.crop_tool.is_some() {
                    this.close_crop_tool(true, cx);
                } else if this.module == Module::Library && this.has_photos() {
                    let target = this.prefs.value(&crate::settings::RETURN_OPENS);
                    if target == crate::library_behavior::OpenPhoto::Loupe && this.library_view.is_review() {
                        this.set_library_view(LibraryView::Grid, cx);
                    } else {
                        this.open_library_photo(target, cx);
                    }
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &LargerPhotos, window, cx| {
                if this.module == Module::Library && this.library_view == LibraryView::Timeline {
                    return this.step_timeline_zoom(true, Some(window.mouse_position()), cx);
                }
                this.gallery_row_height = (this.gallery_row_height + 40.0).min(MAX_ROW_HEIGHT);
                this.columns = this.columns.saturating_sub(1).max(2);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SmallerPhotos, window, cx| {
                if this.module == Module::Library && this.library_view == LibraryView::Timeline {
                    return this.step_timeline_zoom(false, Some(window.mouse_position()), cx);
                }
                this.gallery_row_height = (this.gallery_row_height - 40.0).max(MIN_ROW_HEIGHT);
                this.columns = (this.columns + 1).min(9);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ShowDevelop, _, cx| this.set_module(Module::Develop, cx)))
            .on_action(cx.listener(|this, _: &EditCaptureTime, _, cx| this.open_capture_time(cx)))
            // Actions on the selected photo exist only once the catalog has one.
            .when(has_photos && (self.module != Module::Album || self.album_photo_selected()), |root| {
                root.on_action(cx.listener(|this, _: &ToggleBefore, _, cx| this.toggle_before(cx)))
                // Culling commands share the current auto-advance preference.
                .on_action(cx.listener(|this, _: &Rate0, window, cx| this.cull(window, cx, |this, cx| this.set_rating(0, false, cx))))
                .on_action(cx.listener(|this, _: &Rate1, window, cx| this.cull(window, cx, |this, cx| this.set_rating(1, this.prefs.value(&crate::settings::REPEAT_RATING_CLEARS), cx))))
                .on_action(cx.listener(|this, _: &Rate2, window, cx| this.cull(window, cx, |this, cx| this.set_rating(2, this.prefs.value(&crate::settings::REPEAT_RATING_CLEARS), cx))))
                .on_action(cx.listener(|this, _: &Rate3, window, cx| this.cull(window, cx, |this, cx| this.set_rating(3, this.prefs.value(&crate::settings::REPEAT_RATING_CLEARS), cx))))
                .on_action(cx.listener(|this, _: &Rate4, window, cx| this.cull(window, cx, |this, cx| this.set_rating(4, this.prefs.value(&crate::settings::REPEAT_RATING_CLEARS), cx))))
                .on_action(cx.listener(|this, _: &Rate5, window, cx| this.cull(window, cx, |this, cx| this.set_rating(5, this.prefs.value(&crate::settings::REPEAT_RATING_CLEARS), cx))))
                .on_action(cx.listener(|this, _: &TogglePick, window, cx| this.cull(window, cx, |this, cx| this.set_flag(Flag::Picked, cx))))
                .on_action(cx.listener(|this, _: &Unpick, window, cx| this.cull(window, cx, |this, cx| this.set_flag(Flag::Unflagged, cx))))
                .on_action(cx.listener(|this, _: &Reject, window, cx| {
                    // In the crop tool X turns the crop on its side, as in Lightroom.
                    if this.crop_tool.is_some() {
                        return this.swap_crop(cx);
                    }
                    this.cull(window, cx, |this, cx| this.set_flag(Flag::Rejected, cx))
                }))
                .on_action(cx.listener(|this, _: &RotateLeft, _, cx| {
                    this.orient_selection(crate::imaging::orientation::Orientation::Counterclockwise, "Rotate Left", cx)
                }))
                .on_action(cx.listener(|this, _: &RotateRight, _, cx| {
                    this.orient_selection(crate::imaging::orientation::Orientation::Clockwise, "Rotate Right", cx)
                }))
                .on_action(cx.listener(|this, _: &FlipHorizontal, _, cx| {
                    this.orient_selection(crate::imaging::orientation::Orientation::FlipHorizontal, "Flip Horizontal", cx)
                }))
                .on_action(cx.listener(|this, _: &FlipVertical, _, cx| {
                    this.orient_selection(crate::imaging::orientation::Orientation::FlipVertical, "Flip Vertical", cx)
                }))
                .on_action(cx.listener(|this, _: &ToggleCropTool, _, cx| this.toggle_crop_tool(cx)))
            .on_action(cx.listener(|this, _: &ToggleAnnotate, _, cx| this.toggle_annotate(cx)))
            .on_action(cx.listener(|this, _: &RemoveBackground, _, cx| this.remove_background(cx)))
                .on_action(cx.listener(|this, _: &ToggleSpotRemoval, _, cx| this.toggle_retouch(crate::imaging::retouch::Kind::Heal, cx)))
                .on_action(cx.listener(|this, _: &ToggleRemove, _, cx| this.toggle_retouch(crate::imaging::retouch::Kind::Remove, cx)))
                .on_action(cx.listener(|this, _: &ToggleEyeCorrection, _, cx| this.toggle_retouch(crate::imaging::retouch::Kind::RedEye, cx)))
                .on_action(cx.listener(|this, _: &VisualizeSpots, _, cx| this.toggle_visualize_spots(cx)))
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
                .on_action(cx.listener(|this, _: &RemoveFromCollection, _, cx| {
                    if this.module != Module::Album { this.remove_selection_from_collection(cx); }
                }))
                .on_action(cx.listener(|this, _: &NextPhoto, _, cx| {
                    if !this.navigate_album(1, 0, cx) { this.step_selection(1, cx); }
                }))
                .on_action(cx.listener(|this, _: &PreviousPhoto, _, cx| {
                    if !this.navigate_album(-1, 0, cx) { this.step_selection(-1, cx); }
                }))
                .on_action(cx.listener(|this, _: &PhotoBelow, _, cx| {
                    if this.navigate_album(0, 1, cx) { return; }
                    if this.in_compare() {
                        return this.compare_swap(cx);
                    }
                    let step = this.vertical_step();
                    this.step_selection(step, cx)
                }))
                .on_action(cx.listener(|this, _: &PhotoAbove, _, cx| {
                    if this.navigate_album(0, -1, cx) { return; }
                    if this.in_compare() {
                        return this.compare_make_select(cx);
                    }
                    let step = this.vertical_step();
                    this.step_selection(-step, cx)
                }))
                .on_action(cx.listener(|this, _: &CopySettings, _, cx| this.open_copy_dialog(cx)))
                .on_action(cx.listener(|this, _: &PasteSettings, _, cx| this.paste_settings(cx)))
                .on_action(cx.listener(|this, _: &SyncSettings, _, cx| this.open_sync_settings(cx)))
                .on_action(cx.listener(|this, _: &UpdateMasks, _, cx| this.update_selected_masks(cx)))
                .on_action(cx.listener(|this, _: &RetryFailedMasks, _, cx| this.retry_failed_masks(cx)))
                .on_action(cx.listener(|this, _: &PasteFromPrevious, _, cx| this.apply_previous(cx)))
                .on_action(cx.listener(|this, _: &ToggleAutoSync, _, cx| this.toggle_auto_sync(cx)))
                .on_action(cx.listener(|this, _: &MatchExposures, _, cx| this.match_total_exposures(cx)))
                .on_action(cx.listener(|this, _: &ResetSettings, _, cx| this.reset(cx)))
                .on_action(cx.listener(|this, _: &AutoTone, _, cx| this.auto_tone(cx)))
                .on_action(cx.listener(|this, _: &AutoWhiteBalance, _, cx| this.auto_white_balance(cx)))
                .on_action(cx.listener(|this, _: &ToggleWhitePicker, _, cx| this.toggle_white_picker(cx)))
                .on_action(cx.listener(|this, _: &ToggleReferenceView, _, cx| this.toggle_reference_view(cx)))
                .on_action(cx.listener(|this, _: &GroupStack, _, cx| this.group_stack(cx)))
                .on_action(cx.listener(|this, _: &ToggleStack, _, cx| this.toggle_stack(this.selected, cx)))
                .on_action(cx.listener(|this, _: &AutoStack, _, cx| this.ask_auto_stack(cx)))
                .on_action(cx.listener(|this, _: &ToggleSoftProofing, _, cx| this.toggle_soft_proofing(cx)))
                .on_action(cx.listener(|this, _: &ToggleGamutWarning, _, cx| this.toggle_gamut_warning(cx)))
                .on_action(cx.listener(|this, _: &ToggleMasking, _, cx| this.toggle_masking(cx)))
                .on_action(cx.listener(|this, _: &Find, window, cx| this.find(window, cx)))
                .on_action(cx.listener(|this, _: &ToggleFilters, _, cx| this.toggle_filters(cx)))
            })
            .when(self.module == Module::Album, |root| root
                .on_action(cx.listener(|_, _: &FocusNextAlbumControl, window, cx| window.focus_next(cx)))
                .on_action(cx.listener(|_, _: &FocusPreviousAlbumControl, window, cx| window.focus_prev(cx)))
                .on_action(cx.listener(|this, _: &PlaceAlbumPhotos, _, cx| this.place_album_selection(cx)))
                .on_action(cx.listener(|this, _: &MoveAlbumEarlier, _, cx| this.move_album_selection(false, cx)))
                .on_action(cx.listener(|this, _: &MoveAlbumLater, _, cx| this.move_album_selection(true, cx)))
                .on_action(cx.listener(|this, _: &UnplaceAlbumPhotos, _, cx| this.unplace_album_selection(cx)))
                .on_action(cx.listener(|this, _: &RemoveFromAlbum, _, cx| this.remove_album_selection(cx)))
                .on_action(cx.listener(|this, _: &AlbumSpanNarrower, _, cx| this.resize_album_selection(-1, 0, cx)))
                .on_action(cx.listener(|this, _: &AlbumSpanWider, _, cx| this.resize_album_selection(1, 0, cx)))
                .on_action(cx.listener(|this, _: &AlbumSpanShorter, _, cx| this.resize_album_selection(0, -1, cx)))
                .on_action(cx.listener(|this, _: &AlbumSpanTaller, _, cx| this.resize_album_selection(0, 1, cx))))
            .on_action(cx.listener(|this, _: &Import, window, cx| this.open_import(window, cx)))
            .when(cfg!(any(target_os = "macos", target_os = "linux")), |root| {
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                let root = root
                    .on_action(cx.listener(|this, _: &ExportAlbum, window, cx| this.request_album_export(false, window, cx)))
                    .on_action(cx.listener(|this, _: &OpenFiles, _, cx| this.pick_open_paths(cx)))
                    .on_action(cx.listener(|this, _: &ImportLightroomCatalog, _, cx| this.pick_lightroom_catalog(false, cx)))
                    .on_action(cx.listener(|this, _: &ImportLightroomLibrary, _, cx| this.pick_lightroom_catalog(true, cx)))
                    .on_action(cx.listener(|this, _: &ImportCatalogPackage, _, cx| this.pick_catalog_transfer(cx)))
                    .on_action(cx.listener(|this, _: &ExportCatalogPackage, _, cx| this.open_catalog_export(cx)))
                    .on_action(cx.listener(|this, _: &CheckForUpdates, _, cx| this.request_update_check(cx)))
                    .on_action(cx.listener(|this, _: &UpdateSettings, _, cx| {
                        this.open_settings_at(crate::settings::UPDATE_AUTOMATIC.definition.id, cx)
                    }))
                    .on_action(cx.listener(|this, _: &OpenPreferences, _, cx| this.open_preferences(cx)))
                    .on_action(cx.listener(|this, _: &ImportApplePhotos, _, cx| this.open_welcome_apple_photos(cx)))
                    .on_action(cx.listener(|this, _: &SyncApplePhotos, _, cx| this.sync_photos_library(cx)))
                    .on_action(cx.listener(|this, _: &BackUpCatalog, _, cx| this.back_up_now(cx)))
                    .on_action(cx.listener(|this, _: &RestoreFromBackup, _, cx| this.open_restore_backups(cx)))
                    .on_action(cx.listener(|this, _: &ShowInFiles, _, cx| this.show_photo_location(this.selected, cx)))
                    .on_action(cx.listener(|this, _: &LocateOriginal, _, cx| this.locate_photo(this.selected, cx)))
                    .on_action(cx.listener(|this, _: &LabelPurple, window, cx| this.cull(window, cx, |this, cx| this.set_label(4, cx))))
                    .on_action(cx.listener(|this, _: &NewCollection, _, cx| this.new_collection(cx)))
                    .on_action(cx.listener(|this, _: &NewSmartCollection, _, cx| this.new_smart_collection(None, cx)))
                    .on_action(cx.listener(|this, _: &NewCollectionSet, _, cx| this.create_collection_of_kind("new-set", None, cx)))
                    .on_action(cx.listener(|this, _: &NewAlbum, _, cx| this.new_album_from_selection(cx)))
                    .on_action(cx.listener(|this, _: &CompareSwap, _, cx| this.compare_swap(cx)))
                    .on_action(cx.listener(|this, _: &CompareSelect, _, cx| this.compare_make_select(cx)))
                    .on_action(cx.listener(|this, _: &BuildSmartPreviews, _, cx| this.build_smart_previews(this.selected_photos(), cx)))
                    .on_action(cx.listener(|this, _: &DiscardSmartPreviews, _, cx| this.discard_smart_previews(this.selected_photos(), cx)))
                    .on_action(cx.listener(|this, _: &CreateProofCopy, _, cx| this.create_proof_copy(cx)))
                    .on_action(cx.listener(|this, _: &ToggleMaskOverlay, _, cx| this.toggle_mask_overlay(cx)))
                    .on_action(cx.listener(|this, _: &LockCropAspect, _, cx| this.toggle_crop_lock(cx)))
                    .on_action(cx.listener(|this, _: &SwapCropAspect, _, cx| this.swap_crop(cx)))
                    .on_action(cx.listener(|this, _: &ResetCrop, _, cx| this.reset_crop(cx)))
                    .on_action(cx.listener(|this, _: &ApplyCrop, _, cx| this.close_crop_tool(true, cx)))
                    .on_action(cx.listener(|this, _: &ClearFilters, _, cx| this.filter_none(cx)))
                    .on_action(cx.listener(|this, _: &LockFilters, _, cx| this.toggle_filter_lock(cx)))
                    .on_action(cx.listener(|this, _: &IncludeSubfolders, _, cx| this.toggle_subfolders(cx)))
                    .on_action(cx.listener(|this, _: &FitZoom, _, cx| this.set_zoom(Zoom::Fit, cx)))
                    .on_action(cx.listener(|this, _: &FillZoom, _, cx| this.set_zoom(Zoom::Fill, cx)))
                    .on_action(cx.listener(|this, _: &ActualSizeZoom, _, cx| this.set_zoom(Zoom::Ratio(1), cx)))
                    .on_action(cx.listener(|this, _: &TripleZoom, _, cx| this.set_zoom(Zoom::Ratio(3), cx)))
                    .on_action(cx.listener(|_, _: &MinimizeWindow, window, _| window.minimize_window()))
                    .on_action(cx.listener(|_, _: &ZoomWindow, window, _| window.zoom_window()))
                    .on_action(cx.listener(|this, _: &OpenCommandPalette, window, cx| this.toggle_command_palette(window, cx)))
                    .on_action(cx.listener(|this, _: &ShowShortcutSheet, window, cx| this.open_shortcut_sheet(window, cx)))
                    .when(has_photos && !chromeless, |root| root
                    .on_action(cx.listener(|this, _: &ToggleWorkspaceSides, window, cx| this.toggle_workspace_sides(window, cx)))
                    .on_action(cx.listener(|this, _: &ToggleWorkspaceAll, window, cx| this.toggle_workspace_all(window, cx)))
                    .on_action(cx.listener(|this, _: &ToggleWorkspaceTop, window, cx| this.toggle_workspace_edge(crate::workspace::Edge::Top, window, cx)))
                    .on_action(cx.listener(|this, _: &ToggleWorkspaceFilmstrip, window, cx| this.toggle_workspace_edge(crate::workspace::Edge::Bottom, window, cx)))
                    .on_action(cx.listener(|this, _: &ToggleWorkspaceLeft, window, cx| this.toggle_workspace_edge(crate::workspace::Edge::Left, window, cx)))
                    .on_action(cx.listener(|this, _: &ToggleWorkspaceRight, window, cx| this.toggle_workspace_edge(crate::workspace::Edge::Right, window, cx)))
                    .on_action(cx.listener(|this, _: &ToggleWorkspaceSolo, _, cx| this.toggle_solo(cx)))
                    .on_action(cx.listener(|this, _: &ShowWorkspaceSections, _, cx| this.show_all_workspace_sections(cx))))
                    .on_action(cx.listener(|this, _: &UserGuide, _, cx| {
                        this.open_help(None, cx);
                    }));
                #[cfg(target_os = "linux")]
                let root = root.on_action(cx.listener(|this, _: &FocusMenus, window, cx| {
                    if !this.workspace.shown(this.module, crate::workspace::Edge::Top) {
                        this.toggle_workspace_edge(crate::workspace::Edge::Top, window, cx);
                        let app = cx.weak_entity();
                        window.on_next_frame(move |window, cx| {
                            let _ = app.update(cx, |this, cx| this.focus_menu_bar(window, cx));
                        });
                    } else {
                        this.focus_menu_bar(window, cx);
                    }
                }));
                root
            })
            .when(has_photos, |root| {
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                let root = root.on_action(cx.listener(|this, _: &PublishSource, _, cx| this.open_publish(cx)));
                #[cfg(not(target_family = "wasm"))]
                let root = root
                    .on_action(cx.listener(|this, _: &SaveCopy, _, cx| this.save_copy(cx)))
                    .on_action(cx.listener(|this, _: &PrintPhotos, _, cx| this.open_print(cx)))
                    .on_action(cx.listener(|this, _: &PlaySlideshow, _, cx| this.open_slideshow(cx)));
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
            .when(crate::host::FILES, |root| {
                root.on_action(cx.listener(|_this, _: &SaveDiagnostics, _window, _cx| {
                    #[cfg(not(target_family = "wasm"))]
                    _this.save_diagnostics(_window, _cx);
                }))
            })
            .when(has_photos, |root| {
                root.on_action(cx.listener(|this, _: &SaveMetadata, _, cx| this.save_selected_metadata(cx)))
                    .on_action(cx.listener(|this, _: &ReadMetadata, _, cx| this.read_selected_metadata(cx)))
                    .on_action(cx.listener(|this, _: &ReviewXmp, _, cx| this.review_xmp_differences(cx)))
            })
            .on_action(cx.listener(|this, _: &Quit, _, cx| this.quit_app(cx)))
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
            .when(cfg!(any(target_os = "macos", target_os = "linux")), |root| {
                root.on_drag_move(|drag: &gpui_pre::DragMoveEvent<gpui_pre::ExternalPaths>, window, cx| {
                    if window.last_input_was_keyboard() {
                        // GPUI's native drag events leave the last input modality unchanged.
                        // Its drop hit test suppresses pointer interaction in keyboard modality.
                        let movement = drag.event.clone();
                        window.defer(cx, move |window, cx| {
                            if cx.has_active_drag() && window.last_input_was_keyboard() {
                                window.dispatch_event(gpui_pre::PlatformInput::MouseMove(movement), cx);
                            }
                        });
                    }
                })
            })
            .on_drop(cx.listener(|this, paths: &gpui_pre::ExternalPaths, _, cx| {
                this.open_paths(paths.paths().to_vec(), cx);
            }))
            .children(menu_bar)
            .children(header)
            .children(safe_mode)
            .when_some(self.failure_alert.as_ref().map(|(_, alert, _)| alert.clone()), |e, alert| {
                e.child(div().flex_none().p(px(t.spacing.small)).bg(p.surface).child(alert))
            })
            .child(body)
            .children(display_status)
            .children(offline_footer)
            .relative()
            .when_some(self.import_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .child(toasts)
            .when_some(self.catalog_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .children(preview)
            .when_some(self.reject_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .when_some(self.sync_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .when_some(self.export_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .children({
                #[cfg(not(target_family = "wasm"))]
                { self.print_dialog.as_ref().map(|(dialog, _)| dialog.clone()) }
                #[cfg(target_family = "wasm")]
                { None::<Entity<Dialog>> }
            })
            .children({
                #[cfg(not(target_family = "wasm"))]
                { self.slideshow_dialog.as_ref().map(|(dialog, _)| dialog.clone()) }
                #[cfg(target_family = "wasm")]
                { None::<Entity<Dialog>> }
            })
            .when(!cfg!(any(target_os = "macos", target_family = "wasm")), |root| {
                #[cfg(all(not(target_family = "wasm"), not(target_os = "macos")))]
                let root = root.when_some(self.save_copy_options.as_ref().map(|(dialog, _)| dialog.clone()), |e, dialog| e.child(dialog));
                root
            })
            .when_some(self.edit_in.dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .when_some(self.history_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .when_some(self.metadata_panel.preset_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .when_some(self.smart_editor.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .when_some(self.preset_dialog.as_ref().map(|(d, ..)| d.clone()), |e, dialog| e.child(dialog))
            .children(lightroom_dialog)
            .children(self.xmp_review_dialog.as_ref().map(|(dialog, _)| dialog.clone()))
            .children({
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                { self.publish_dialog.as_ref().map(|(dialog, _)| dialog.clone()) }
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                { None::<Entity<Dialog>> }
            })
            .children(catalog_transfer_dialog)
            .children(actions_dialog)
            .children(folder_watch_dialog)
            .children({
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                { self.tether.setup.as_ref().map(|(dialog, _)| dialog.clone()) }
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                { None::<Entity<Dialog>> }
            })
            .children(self.help_dialog.as_ref().map(|help| help.dialog.clone()))
            .children(self.activity_dialog())
            .children(diagnostics_dialog)
            .children(update_dialog)
            .when_some(self.context_menu.as_ref().map(|m| m.menu.clone()), |e, menu| e.child(menu))
            .children(command_surfaces);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let root = {
            let root = root.on_action(cx.listener(|this, _: &ManageActions, window, cx| this.open_actions(window, cx)))
                .when(!self.command_tools.palette_open() && self.action_available(cx), |root| root
                    .on_action(cx.listener(|this, action: &crate::actions::RunAction, _, cx| this.run_selection_action(&action.id, cx)))
                    .on_action(cx.listener(|this, action: &crate::actions::RunMenuAction, _, cx| this.run_selection_action(&action.id, cx))))
                .on_action(cx.listener(|this, _: &Enhance, window, cx| {
                this.confirm_enhance(window, cx);
            })).when(enabled_menu_commands.contains(&Command::MergePhotos), |root| {
                root.on_action(cx.listener(|this, _: &MergePhotos, window, cx| this.confirm_merge(window, cx)))
                    .on_action(cx.listener(|this, _: &MergeHdr, _, cx| this.merge_hdr_now(cx)))
            });
            let mut root = root.when(enabled_menu_commands.contains(&Command::EditIn), |root| {
                root.on_action(cx.listener(|this, action: &crate::edit_in::EditUsingPreset, _, cx| {
                    this.send_to_editor_preset(action.id, cx);
                }))
            });
            for command in enabled_menu_commands {
                command.listen_menu(root.interactivity(), cx);
            }
            root
        };
        root.into_any_element()
    }
}

#[cfg(not(target_family = "wasm"))]
use crate::diagnostics::note_timing;

/// A page has no file to write to. Its console has the lines when set to show them.
#[cfg(target_family = "wasm")]
fn note_timing(line: impl FnOnce() -> String) {
    log::debug!("{}", line());
}

/// Open the catalog chosen by `LAIKA_CATALOG`, the preferences, or the default location,
/// creating an empty one on first launch. If the remembered catalog has gone missing, the default
/// catalog opens instead. If a catalog can't be opened, an empty unsaved catalog stands in and the
/// error shows in the header; the file itself is left untouched.
fn open_catalog(prefs: &Prefs) -> (Option<Db>, Catalog, PathBuf, Option<String>) {
    let override_path = crate::app_paths::catalog_override();
    let path = override_path.clone().or_else(|| prefs.launch_path().map(Path::to_path_buf))
        .unwrap_or_else(db::default_path);
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| s != "catalog")
        .unwrap_or_else(|| "Laika Catalog".into());
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if override_path.is_none() && matches!(prefs.get(&LAUNCH_CATALOG), LaunchCatalog::Specific(_))
        && Db::check_catalog_name(&path).is_err()
    {
        let error = format!("The startup catalog at “{}” is unavailable. Open it from Catalogs when it is available.", path.display());
        return (None, Catalog::new(name, Vec::new(), Vec::new(), 1), path, Some(error));
    }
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

/// Today in local time, e.g. "Sep 28".
pub(crate) fn today() -> String {
    chrono::Local::now().format("%b %-d").to_string()
}

/// The monospaced readout style used across both modules.
pub fn mono_value(text: impl Into<SharedString>, cx: &App) -> gpui_pre::Div {
    let t = theme(cx);
    div().font_family(MONO).text_size(px(t.typography.caption)).child(text.into())
}
