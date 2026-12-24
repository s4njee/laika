//! User templates reuse presentation and encoding settings across albums.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use gpui_pre::{AnyElement, Context, Entity, IntoElement, div, prelude::*, px};
use mkit::{
    button::{Button, Size, Variant},
    text_field::TextField,
};
use serde_json::{Value, json};

use super::{
    Album, DEFAULT_TEMPLATE, grid_from_json, grid_to_json,
    layout::{Grid, Span},
    output::Settings,
    read_pair, span_from_json, span_to_json,
    theme::Theme,
};
use crate::{app::Laika, ui};

#[derive(Clone, Debug, PartialEq)]
struct SavedTemplate {
    layout: String,
    grid: Grid,
    responsive: [Option<Grid>; 2],
    theme: Theme,
    output: Settings,
    spans: Vec<[Option<Span>; 3]>,
}

impl SavedTemplate {
    fn capture(album: &Album) -> Self {
        let mut spans: Vec<_> = album
            .cells
            .iter()
            .filter(|cell| cell.placed)
            .map(|cell| {
                [
                    cell.span,
                    cell.responsive_spans[0],
                    cell.responsive_spans[1],
                ]
            })
            .collect();
        spans.truncate(
            spans
                .iter()
                .rposition(|row| row.iter().any(Option::is_some))
                .map_or(0, |last| last + 1),
        );
        Self {
            layout: album.template.clone(),
            grid: album.grid,
            responsive: album.responsive_grids,
            theme: album.theme,
            output: album.output.clone(),
            spans,
        }
    }

    fn apply(&self, album: &mut Album) -> bool {
        if &Self::capture(album) == self {
            return false;
        }
        album.template.clone_from(&self.layout);
        album.grid = self.grid;
        album.responsive_grids = self.responsive;
        album.theme = self.theme;
        album.output = self.output.clone();
        for (index, cell) in album
            .cells
            .iter_mut()
            .filter(|cell| cell.placed)
            .enumerate()
        {
            let [desktop, tablet, phone] = self.spans.get(index).copied().unwrap_or_default();
            cell.span = desktop;
            cell.responsive_spans = [tablet, phone];
        }
        for cell in album.cells.iter_mut().filter(|cell| !cell.placed) {
            cell.responsive_spans = [None; 2];
        }
        album.changed = true;
        true
    }

    fn to_json(&self) -> Value {
        json!({
            "layout": self.layout,
            "grid": grid_to_json(self.grid),
            "responsive": self.responsive.map(|grid| grid.map(grid_to_json)),
            "theme": self.theme.to_json(),
            "output": self.output.to_json(),
            "spans": self.spans.iter().map(|row| row.map(|span| span.map(span_to_json))).collect::<Vec<_>>(),
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let grid = value.get("grid")?;
        let layout = value["layout"]
            .as_str()
            .unwrap_or(DEFAULT_TEMPLATE)
            .to_owned();
        Some(Self {
            layout,
            grid: grid_from_json(grid),
            responsive: read_pair(&value["responsive"], grid_from_json),
            theme: Theme::from_json(&value["theme"]),
            output: Settings::from_json(&value["output"]),
            spans: value["spans"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|row| {
                    [0, 1, 2].map(|index| {
                        row.get(index)
                            .filter(|value| !value.is_null())
                            .map(span_from_json)
                    })
                })
                .collect(),
        })
    }
}

fn templates(value: &Value) -> BTreeMap<String, SavedTemplate> {
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| Some((name.clone(), SavedTemplate::from_json(value)?)))
        .collect()
}

fn store(
    path: &Path,
    update: impl FnOnce(&mut BTreeMap<String, SavedTemplate>),
) -> std::io::Result<BTreeMap<String, SavedTemplate>> {
    crate::prefs::modify_json(path, |value| {
        let mut saved = templates(value);
        update(&mut saved);
        *value = Value::Object(
            saved
                .iter()
                .map(|(name, template)| (name.clone(), template.to_json()))
                .collect(),
        );
        (true, saved)
    })
}

pub(super) struct Panel {
    path: PathBuf,
    name: Entity<TextField>,
    saved: BTreeMap<String, SavedTemplate>,
}

impl Laika {
    pub(super) fn sync_album_templates(&mut self, cx: &mut Context<Self>) {
        let path = if self.prefs_enabled {
            crate::export::presets_path().with_file_name("album-templates.json")
        } else {
            self.catalog_path.with_extension("album-templates.json")
        };
        if self
            .album_workspace
            .saved_templates
            .as_ref()
            .is_some_and(|panel| panel.path == path)
        {
            return;
        }
        let saved = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .map_or_else(BTreeMap::new, |value| templates(&value));
        let name = cx.new(|cx| {
            TextField::new(cx)
                .with_label("Album template name")
                .with_placeholder("Template name")
        });
        self.album_workspace.saved_templates = Some(Panel { path, name, saved });
    }

    pub(super) fn render_saved_album_templates(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let panel = self.album_workspace.saved_templates.as_ref()?;
        let style = ui::theme(cx);
        Some(
            div()
                .id("album-saved-templates")
                .flex()
                .flex_col()
                .gap(px(style.spacing.small))
                .border_t_1()
                .border_color(ui::palette(cx).border)
                .pt(px(style.spacing.small))
                .child(
                    div()
                        .font_weight(gpui_pre::FontWeight::SEMIBOLD)
                        .child("Saved templates"),
                )
                .child(panel.name.clone())
                .child(
                    Button::new("Save Album Template")
                        .id(ui::id("album-template-save"))
                        .size(Size::Small)
                        .variant(Variant::Outline)
                        .on_click(cx.listener(|app, _, _, cx| app.save_album_template(cx))),
                )
                .children(panel.saved.keys().enumerate().map(|(index, name)| {
                    let remove = name.clone();
                    let apply = name.clone();
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .child(div().flex_1().min_w(px(65.0)).child(name.clone()))
                        .child(
                            Button::new("Apply")
                                .id(ui::id(&format!("album-template-apply-{index}")))
                                .variant(Variant::Outline)
                                .size(Size::Small)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.apply_saved_album_template(&apply, cx)
                                })),
                        )
                        .child(
                            Button::new("Remove")
                                .id(ui::id(&format!("album-template-remove-{index}")))
                                .variant(Variant::Ghost)
                                .size(Size::Small)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.remove_album_template(&remove, cx)
                                })),
                        )
                }))
                .into_any_element(),
        )
    }

    fn save_album_template(&mut self, cx: &mut Context<Self>) {
        let Some(album) = self.active_album() else {
            return;
        };
        let template = SavedTemplate::capture(album);
        let Some(panel) = &mut self.album_workspace.saved_templates else {
            return;
        };
        let label = panel.name.read(cx).text().trim().to_owned();
        if label.is_empty() {
            self.show_notice("Enter an album template name first", cx);
            return;
        }
        let mut name = label.clone();
        match store(&panel.path, |saved| {
            let mut suffix = 2;
            while saved.keys().any(|key| key.eq_ignore_ascii_case(&name)) {
                name = format!("{label} ({suffix})");
                suffix += 1;
            }
            saved.insert(name.clone(), template);
        }) {
            Ok(saved) => {
                panel.saved = saved;
                panel.name.update(cx, |input, cx| input.set_value("", cx));
                self.show_notice(format!("Saved album template “{name}”"), cx);
            }
            Err(error) => {
                self.show_notice(format!("Couldn’t save the album template: {error}"), cx)
            }
        }
        cx.notify();
    }

    fn apply_saved_album_template(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(template) = self
            .album_workspace
            .saved_templates
            .as_ref()
            .and_then(|panel| panel.saved.get(name))
            .cloned()
        else {
            return;
        };
        if self.edit_album("apply saved album template", cx, |catalog, id| {
            template.apply(catalog.albums.get_mut(id).expect("active album"))
        }) {
            self.album_workspace.canvas.gesture = Default::default();
        }
    }

    fn remove_album_template(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.album_workspace.saved_templates else {
            return;
        };
        match store(&panel.path, |saved| {
            saved.remove(name);
        }) {
            Ok(saved) => panel.saved = saved,
            Err(error) => {
                self.show_notice(format!("Couldn’t remove the album template: {error}"), cx)
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_album_template_round_trips_and_applies_presentation_by_position() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("templates.json");
        let mut source = Album::new("source", [1, 2, 3]);
        source.template = "hero-grid".into();
        source.grid.columns = 4;
        source.responsive_grids[1] = Some(Grid {
            columns: 2,
            ..Grid::default()
        });
        source.cells[0].span = Some(Span::new(2, 2));
        source.cells[1].responsive_spans[1] = Some(Span::full(2));
        source.theme.show_captions = false;
        source.output.embed_fonts = false;
        let expected = SavedTemplate::capture(&source);
        store(&path, |saved| {
            saved.insert("Travel".into(), expected.clone());
        })
        .unwrap();
        let saved = templates(&serde_json::from_slice(&fs::read(path).unwrap()).unwrap());
        let template = &saved["Travel"];
        assert_eq!(template, &expected);

        let mut target = Album::new("target", [10, 11, 12, 13]);
        target.page.title = "Preserved title".into();
        target.cells[1].caption = Some("Preserved caption".into());
        assert!(template.apply(&mut target));
        assert_eq!(SavedTemplate::capture(&target), expected);
        assert_eq!(
            target
                .cells
                .iter()
                .map(|cell| cell.photo)
                .collect::<Vec<_>>(),
            [10, 11, 12, 13]
        );
        assert_eq!(target.page.title, "Preserved title");
        assert_eq!(
            target.cells[1].caption.as_deref(),
            Some("Preserved caption")
        );
        assert!(!template.apply(&mut target));
    }
}
