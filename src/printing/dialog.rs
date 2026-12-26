use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_pre::{
    AppContext, Context, Entity, PathPromptOptions, Render, RenderImage, Subscription, WeakEntity,
    Window, div, prelude::*, px,
};
use mkit::{
    button::{Button, Variant},
    checkbox::{ChangeRequested, Checkbox},
    dialog::{Dialog, OpenChanged},
    form_layout::{FormLayout, FormRow},
    scrubbable_number_field::{self as number, ScrubbableNumberField},
    select::{self, OptionItem, Select},
};

use super::{
    Caption, INTENT_OPTIONS, Job, PAPER_OPTIONS, PREVIEW_DPI, Paper, SHARPEN_OPTIONS, Spec, files,
    system,
};
use crate::{
    app::Laika,
    export::Item,
    imaging::{output::SharpenFor, proof::Intent},
    settings::{
        PRINT_INHERIT_PROOF, PRINT_INTENT, PRINT_MARGIN, PRINT_PAPER, PRINT_PROFILE, PRINT_SHARPEN,
        PROOF_DEFAULT_BPC, PROOF_DEFAULT_INTENT, PROOF_DEFAULT_PROFILE,
    },
    ui::{self, palette, theme},
};

struct Panel {
    app: WeakEntity<Laika>,
    generation: u64,
    photos: Arc<[Item]>,
    layout: Entity<Select>,
    paper: Entity<Select>,
    orientation: Entity<Select>,
    margin: Entity<ScrubbableNumberField>,
    columns: Entity<ScrubbableNumberField>,
    rows: Entity<ScrubbableNumberField>,
    caption: Entity<Select>,
    intent: Entity<Select>,
    sharpen: Entity<Select>,
    depth: Entity<Checkbox>,
    profile: Option<PathBuf>,
    compensate: bool,
    page: usize,
    preview_busy: bool,
    preview: Option<(Spec, usize, Result<Arc<RenderImage>, String>)>,
    working: bool,
    status: Option<String>,
    cancel: Arc<AtomicBool>,
    _changes: Vec<Subscription>,
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy)]
enum Action {
    Print,
    Pdf,
    Jpeg,
}

impl Laika {
    pub(crate) fn open_print(&mut self, cx: &mut Context<Self>) {
        if self.print_dialog.is_some() {
            return;
        }
        let photos: Arc<[Item]> = self
            .targets()
            .into_iter()
            .filter(|&id| self.catalog.contains(id) && self.catalog.photo(id).exif.video.is_none())
            .map(|id| Item::from_app(self, id))
            .collect::<Vec<_>>()
            .into();
        if photos.is_empty() {
            return;
        }
        let app = cx.weak_entity();
        let panel = cx.new(|cx| Panel::new(photos, self, app, cx));
        let focus = self.focus.clone();
        let dialog = cx
            .new(|_| Dialog::with_content("Print", move || panel.clone()).return_focus_to(&focus));
        let close = cx.subscribe(&dialog, |app, _, event: &OpenChanged, cx| {
            if !event.0 {
                app.print_dialog = None;
                cx.notify();
            }
        });
        self.print_dialog = Some((dialog, close));
        cx.notify();
    }
}

impl Panel {
    fn new(
        photos: Arc<[Item]>,
        app: &Laika,
        owner: WeakEntity<Laika>,
        cx: &mut Context<Self>,
    ) -> Self {
        let paper = app.catalog_setting(&PRINT_PAPER);
        let margin = app.catalog_setting(&PRINT_MARGIN);
        let sharpen = app.catalog_setting(&PRINT_SHARPEN);
        let (intent, profile) = if app.catalog_setting(&PRINT_INHERIT_PROOF) {
            (
                app.catalog_setting(&PROOF_DEFAULT_INTENT),
                app.catalog_setting(&PROOF_DEFAULT_PROFILE),
            )
        } else {
            (
                app.catalog_setting(&PRINT_INTENT),
                app.catalog_setting(&PRINT_PROFILE),
            )
        };
        let compensate = app.catalog_setting(&PROOF_DEFAULT_BPC);
        let select =
            |label: &str, options: &[(&str, &str)], current: &str, cx: &mut Context<Self>| {
                cx.new(|_| {
                    Select::new(
                        label.to_owned(),
                        options
                            .iter()
                            .map(|(id, label)| OptionItem::new(*id, *label))
                            .collect(),
                        Some(current.to_owned()),
                    )
                })
            };
        let number = |label: &str, value: f64, min: f64, max: f64, cx: &mut Context<Self>| {
            cx.new(|_| {
                ScrubbableNumberField::new(value)
                    .label(label.to_owned())
                    .bounds(Some(min), Some(max))
                    .step(1.0)
            })
        };
        let layout = select(
            "Layout",
            &[
                ("single", "One photo per page"),
                ("contact", "Contact sheet"),
            ],
            if photos.len() == 1 {
                "single"
            } else {
                "contact"
            },
            cx,
        );
        let mut panel = Self {
            app: owner,
            generation: app.generation,
            photos,
            layout,
            profile,
            compensate,
            paper: select("Paper", PAPER_OPTIONS, &paper, cx),
            orientation: select(
                "Orientation",
                &[("portrait", "Portrait"), ("landscape", "Landscape")],
                "portrait",
                cx,
            ),
            margin: number("Margin (mm)", f64::from(margin), 0.0, 60.0, cx),
            columns: number("Columns", 4.0, 1.0, 8.0, cx),
            rows: number("Rows", 5.0, 1.0, 10.0, cx),
            caption: select(
                "Captions",
                &[
                    ("photo", "Photo caption or title"),
                    ("file", "Filename"),
                    ("none", "Off"),
                ],
                "photo",
                cx,
            ),
            intent: select("Rendering intent", INTENT_OPTIONS, intent.id(), cx),
            sharpen: select("Print sharpening", SHARPEN_OPTIONS, &sharpen, cx),
            depth: cx.new(|_| Checkbox::new("16-bit PDF", false)),
            page: 0,
            preview_busy: false,
            preview: None,
            working: false,
            status: None,
            cancel: Arc::new(AtomicBool::new(false)),
            _changes: Vec::new(),
        };
        for control in [
            &panel.layout,
            &panel.paper,
            &panel.orientation,
            &panel.caption,
            &panel.intent,
            &panel.sharpen,
        ] {
            panel._changes.push(
                cx.subscribe(control, |panel, _, _: &select::ValueChanged, cx| {
                    panel.changed(cx)
                }),
            );
        }
        for control in [&panel.margin, &panel.columns, &panel.rows] {
            panel._changes.push(
                cx.subscribe(control, |panel, _, _: &number::ValueChanged, cx| {
                    panel.changed(cx)
                }),
            );
        }
        panel
            ._changes
            .push(cx.subscribe(&panel.depth, |_, _, _: &ChangeRequested, cx| cx.notify()));
        panel
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.status = None;
        cx.notify();
    }

    fn save_defaults(&mut self, cx: &mut Context<Self>) {
        let spec = self.spec(cx);
        let sharpen = spec.sharpen.map_or("none", crate::export::sharpen_for_id);
        let saved = self
            .app
            .update(cx, |app, cx| {
                app.generation == self.generation
                    && app.change_catalog_preferences(cx, |prefs| {
                        prefs.set(&PRINT_PAPER, spec.paper.id().into());
                        prefs.set(&PRINT_MARGIN, spec.margin_mm as u8);
                        prefs.set(&PRINT_SHARPEN, sharpen.into());
                        prefs.set(&PRINT_INHERIT_PROOF, false);
                        prefs.set(&PRINT_PROFILE, spec.profile);
                        prefs.set(&PRINT_INTENT, spec.intent);
                    })
            })
            .unwrap_or(false);
        if saved {
            self.status = Some("Saved print defaults for this catalog.".into());
            cx.notify();
        }
    }

    fn spec(&self, cx: &gpui_pre::App) -> Spec {
        let selected = |field: &Entity<Select>| field.read(cx).value().unwrap_or_default();
        let (columns, rows) = if selected(&self.layout) == "contact" {
            (
                self.columns.read(cx).value().round() as u8,
                self.rows.read(cx).value().round() as u8,
            )
        } else {
            (1, 1)
        };
        Spec {
            paper: Paper::from_id(selected(&self.paper)),
            landscape: selected(&self.orientation) == "landscape",
            margin_mm: self.margin.read(cx).value().round() as u16,
            columns,
            rows,
            caption: match selected(&self.caption) {
                "file" => Caption::FileName,
                "none" => Caption::None,
                _ => Caption::Photo,
            },
            profile: self.profile.clone(),
            intent: Intent::from_id(selected(&self.intent)).unwrap_or_default(),
            compensate: self.compensate,
            sharpen: match selected(&self.sharpen) {
                "matte" => Some(SharpenFor::MattePaper),
                "glossy" => Some(SharpenFor::GlossyPaper),
                _ => None,
            },
        }
    }

    fn choose_profile(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose Printer ICC Profile".into()),
        });
        cx.spawn(async move |panel, cx| {
            let Some(path) = paths
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|mut files| files.pop())
            else {
                return;
            };
            panel
                .update(cx, |panel, cx| {
                    panel.profile = Some(path);
                    panel.changed(cx);
                })
                .ok();
        })
        .detach();
    }

    fn preview(
        &mut self,
        spec: &Spec,
        cx: &mut Context<Self>,
    ) -> (Option<Arc<RenderImage>>, Option<String>) {
        if let Some((_, _, result)) = self
            .preview
            .as_ref()
            .filter(|(rendered, page, _)| rendered == spec && *page == self.page)
        {
            return match result {
                Ok(image) => (Some(image.clone()), None),
                Err(error) => (None, Some(error.clone())),
            };
        }
        if !self.preview_busy && !self.working {
            self.preview_busy = true;
            let (spec, page, photos, cancel) = (
                spec.clone(),
                self.page,
                self.photos.clone(),
                self.cancel.clone(),
            );
            cx.spawn(async move |panel, cx| {
                let (spec, result) = cx
                    .background_executor()
                    .spawn(async move {
                        let result = preview_page(&spec, page, photos, &cancel);
                        (spec, result)
                    })
                    .await;
                panel
                    .update(cx, |panel, cx| {
                        panel.preview_busy = false;
                        panel.preview = Some((spec, page, result));
                        cx.notify();
                    })
                    .ok();
            })
            .detach();
        }
        (None, Some("Preparing preview…".into()))
    }

    fn begin(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        let spec = self.spec(cx);
        let pages = spec.pages(self.photos.len());
        let photos = self.photos.clone();
        let cancel = self.cancel.clone();
        let deep = self.depth.read(cx).is_checked();
        let parent = system::parent(window);
        let folder = crate::export::default_folder();
        let print = matches!(action, Action::Print);
        let choose: gpui_pre::Task<Result<Option<PathBuf>, String>> = match action {
            Action::Print => gpui_pre::Task::ready(Ok(None)),
            Action::Jpeg if pages > 1 => {
                let response = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some("Save JPEG Pages".into()),
                });
                cx.spawn(async move |_, _| {
                    let paths = response
                        .await
                        .map_err(|error| error.to_string())?
                        .map_err(|error| error.to_string())?;
                    Ok(paths.and_then(|mut paths| paths.pop()))
                })
            }
            _ => {
                let name = if matches!(action, Action::Pdf) {
                    "Print.pdf"
                } else {
                    "Print.jpg"
                };
                let answer = cx.prompt_for_new_path(&folder, Some(name));
                cx.spawn(async move |_, _| {
                    answer
                        .await
                        .map_err(|error| error.to_string())?
                        .map_err(|error| error.to_string())
                })
            }
        };
        self.working = true;
        self.status = Some(if print {
            "Preparing print job…".into()
        } else {
            "Preparing pages…".into()
        });
        cx.notify();
        cx.spawn(async move |panel, cx| {
            let destination = choose.await.and_then(|path| {
                path.map(|path| make_destination(path, action, pages, deep, &photos))
                    .transpose()
            });
            let result = match destination {
                Err(error) => Err(error),
                Ok(Some(destination)) => {
                    cx.background_executor()
                        .spawn(async move {
                            let job = Job::new(spec, photos)?;
                            let path = destination.save(&job, &cancel)?;
                            Ok(Outcome::Saved(path))
                        })
                        .await
                }
                Ok(None) if print => {
                    cx.background_executor()
                        .spawn(async move {
                            let job = Job::new(spec, photos)?;
                            super::check_cancel(&cancel)?;
                            Ok(Outcome::Print(system::prepare(&job, parent, &cancel)?))
                        })
                        .await
                }
                Ok(None) => Ok(Outcome::Cancelled),
            };
            panel
                .update(cx, |panel, cx| {
                    panel.working = false;
                    panel.status = match result.and_then(Outcome::message) {
                        Ok(status) => status,
                        Err(error) => Some(error),
                    };
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }
}

enum Outcome {
    Saved(PathBuf),
    Print(system::Ready),
    Cancelled,
}

impl Outcome {
    fn message(self) -> Result<Option<String>, String> {
        match self {
            Self::Saved(path) => Ok(Some(format!("Saved to {}", path.display()))),
            Self::Print(ready) => Ok(ready.show()?.then(|| "Print job submitted.".into())),
            Self::Cancelled => Ok(None),
        }
    }
}

fn make_destination(
    path: PathBuf,
    action: Action,
    pages: usize,
    deep: bool,
    photos: &[Item],
) -> Result<files::Destination, String> {
    Ok(match action {
        Action::Pdf => files::Destination::Pdf(files::FileTarget::new(path, true, photos)?, deep),
        Action::Jpeg if pages > 1 => files::Destination::JpegFolder(path),
        Action::Jpeg => files::Destination::Jpeg(files::FileTarget::new(path, false, photos)?),
        Action::Print => unreachable!("the print dialog has no file destination"),
    })
}

fn preview_page(
    spec: &Spec,
    page: usize,
    photos: Arc<[Item]>,
    cancel: &AtomicBool,
) -> Result<Arc<RenderImage>, String> {
    let job = Job::new(spec.clone(), photos)?;
    let paper = job.page(page, PREVIEW_DPI, cancel)?;
    let (width, height) = paper.dimensions();
    let mut bgra: Vec<u8> = job
        .colours
        .screen_rgb(paper)
        .chunks_exact(3)
        .flat_map(|p| [p[2], p[1], p[0], 255])
        .collect();
    crate::imaging::space::display().convert_bgra(&mut bgra, width as usize);
    let image = image::RgbaImage::from_raw(width, height, bgra)
        .ok_or("Couldn’t create the page preview.")?;
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let spec = self.spec(cx);
        let pages = spec.pages(self.photos.len());
        self.page = self.page.min(pages.saturating_sub(1));
        let validation = spec.grid(PREVIEW_DPI).err();
        let (image, preview_note) = if validation.is_none() {
            self.preview(&spec, cx)
        } else {
            (None, None)
        };
        let p = palette(cx);
        let t = theme(cx);
        let row = || div().flex().items_center().gap(px(t.spacing.small));
        let brief = |text: String| {
            div()
                .text_size(px(t.typography.caption))
                .text_color(p.text_muted)
                .child(text)
        };
        let page_button = |title: &'static str,
                           key: &'static str,
                           direction: isize,
                           disabled: bool,
                           cx: &mut Context<Self>| {
            Button::new(title)
                .id(ui::id(key))
                .variant(Variant::Outline)
                .disabled(disabled)
                .on_click(cx.listener(move |panel, _, _, cx| {
                    panel.page = panel.page.saturating_add_signed(direction);
                    cx.notify();
                }))
        };
        let preview = div()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .bg(p.elevated)
                    .rounded(px(t.radii.medium))
                    .p(px(t.spacing.medium))
                    .children(image.map(|image| {
                        gpui_pre::img(image)
                            .size_full()
                            .object_fit(gpui_pre::ObjectFit::Contain)
                    })),
            )
            .child(
                row()
                    .child(page_button(
                        "Previous",
                        "print-previous",
                        -1,
                        self.page == 0,
                        cx,
                    ))
                    .child(
                        brief(format!("Page {} of {pages}", self.page + 1))
                            .flex_1()
                            .text_center(),
                    )
                    .child(page_button(
                        "Next",
                        "print-next",
                        1,
                        self.page + 1 >= pages,
                        cx,
                    )),
            );
        let profile = self
            .profile
            .as_ref()
            .and_then(|path| path.file_name())
            .map_or_else(
                || "System colour".into(),
                |name| name.to_string_lossy().into_owned(),
            );
        let choose_profile = Button::new("Choose…")
            .id(ui::id("print-profile"))
            .variant(Variant::Outline)
            .on_click(cx.listener(|panel, _, _, cx| panel.choose_profile(cx)));
        let clear_profile = self.profile.as_ref().map(|_| {
            Button::new("Clear")
                .id(ui::id("print-profile-clear"))
                .variant(Variant::Ghost)
                .on_click(cx.listener(|panel, _, _, cx| {
                    panel.profile = None;
                    panel.changed(cx);
                }))
        });
        let profile = div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.xsmall))
            .child(brief(profile).truncate())
            .child(row().child(choose_profile).children(clear_profile));
        let mut controls = FormLayout::new()
            .compact(true)
            .label_width(105.0)
            .row(FormRow::new("Layout", self.layout.clone()))
            .row(FormRow::new("Paper", self.paper.clone()))
            .row(FormRow::new("Orientation", self.orientation.clone()))
            .row(FormRow::new("Margin (mm)", self.margin.clone()));
        if self.layout.read(cx).value() == Some("contact") {
            controls = controls
                .row(FormRow::new("Columns", self.columns.clone()))
                .row(FormRow::new("Rows", self.rows.clone()));
        }
        controls = controls
            .row(FormRow::new("Captions", self.caption.clone()))
            .row(FormRow::new("Sharpen for", self.sharpen.clone()))
            .row(FormRow::new("Profile", profile));
        if self.profile.is_some() {
            controls = controls.row(FormRow::new("Intent", self.intent.clone()));
        }
        controls = controls
            .row(FormRow::new("", self.depth.clone()))
            .row(FormRow::new(
                "",
                Button::new("Save Print Defaults")
                    .id(ui::id("print-defaults"))
                    .variant(Variant::Outline)
                    .disabled(self.working)
                    .on_click(cx.listener(|panel, _, _, cx| panel.save_defaults(cx))),
            ));
        let disabled = self.working || validation.is_some();
        let action = |label, key: &'static str, command, variant, cx: &mut Context<Self>| {
            let button = Button::new(label)
                .id(ui::id(key))
                .variant(variant)
                .disabled(disabled)
                .on_click(
                    cx.listener(move |panel, _, window, cx| panel.begin(command, window, cx)),
                );
            div().debug_selector(move || key.into()).child(button)
        };
        let status = validation
            .or_else(|| self.status.clone())
            .or(preview_note)
            .unwrap_or_default();
        let room = window.viewport_size();
        div()
            .w(px(820.0).min(room.width - px(72.0)))
            .h(px(630.0).min(room.height - px(112.0)))
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            .child(
                row()
                    .flex_1()
                    .min_h(px(0.))
                    .items_stretch()
                    .child(preview)
                    .child(
                        div()
                            .id("print-settings")
                            .w(px(332.))
                            .flex_none()
                            .h_full()
                            .overflow_y_scroll()
                            .pr(px(t.spacing.small))
                            .child(controls),
                    ),
            )
            .child(
                row()
                    .child(brief(status).flex_1().min_w(px(0.)).truncate())
                    .child(action(
                        "Save PDF…",
                        "print-save-pdf",
                        Action::Pdf,
                        Variant::Outline,
                        cx,
                    ))
                    .child(action(
                        "Save JPEG…",
                        "print-save-jpeg",
                        Action::Jpeg,
                        Variant::Outline,
                        cx,
                    ))
                    .child(action(
                        "Print…",
                        "print-system",
                        Action::Print,
                        Variant::Default,
                        cx,
                    )),
            )
    }
}
