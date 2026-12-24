//! Text and section boundaries in the album's shared reading order.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use gpui_pre::{
    AnyElement, Context, Entity, Focusable, IntoElement, Subscription, Window, div, prelude::*, px,
};
use mkit::{
    button::{Button, Size, Variant},
    text_area::{InputChanged, TextArea},
};
use serde_json::{Value, json};

use super::{Album, layout::Item, page::PageStyle};
use crate::{
    app::{Laika, Module},
    catalog::PhotoId,
    ui,
    undo::Group,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Heading,
    Paragraph,
    Section,
}

impl Kind {
    const ALL: [Self; 3] = [Self::Heading, Self::Paragraph, Self::Section];

    fn id(self) -> &'static str {
        match self {
            Self::Heading => "heading",
            Self::Paragraph => "paragraph",
            Self::Section => "section",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Heading => "Heading",
            Self::Paragraph => "Paragraph",
            Self::Section => "Section title",
        }
    }

    pub fn metrics(self, style: PageStyle) -> (f32, f32) {
        match self {
            Self::Heading => (20.0, 28.0),
            Self::Paragraph => (style.body_size, style.body_line),
            Self::Section => (26.0, 34.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Block {
    pub id: u64,
    pub kind: Kind,
    pub text: String,
    pub before: Option<PhotoId>,
}

impl Block {
    pub fn to_json(&self) -> Value {
        json!({ "id": self.id, "kind": self.kind.id(), "text": self.text, "before": self.before })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let kind = value["kind"].as_str()?;
        Some(Self {
            id: value["id"].as_u64()?,
            kind: Kind::ALL
                .into_iter()
                .find(|candidate| candidate.id() == kind)?,
            text: value["text"].as_str().unwrap_or_default().to_owned(),
            before: value["before"]
                .as_u64()
                .and_then(|id| PhotoId::try_from(id).ok()),
        })
    }
}

pub(super) fn read_blocks(value: &Value) -> Vec<Block> {
    let mut ids = HashSet::new();
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Block::from_json)
        .filter(|block| ids.insert(block.id))
        .collect()
}

pub(super) enum Part<'a> {
    Photos(Range<usize>),
    Text(&'a Block),
}

impl Album {
    /// A boundary attached to an unavailable photo advances to the next available one.
    pub(super) fn story_parts(&self, items: &[Item]) -> Vec<Part<'_>> {
        if self.story.is_empty() {
            return vec![Part::Photos(0..items.len())];
        }
        let ranks: HashMap<_, _> = self
            .cells
            .iter()
            .enumerate()
            .map(|(rank, cell)| (cell.photo, rank))
            .collect();
        let photo_ranks: Vec<_> = items
            .iter()
            .map(|item| ranks.get(&item.photo).copied().unwrap_or(usize::MAX))
            .collect();
        let mut boundaries: Vec<_> = self
            .story
            .iter()
            .filter(|block| !block.text.trim().is_empty())
            .map(|block| {
                let cut = block
                    .before
                    .and_then(|id| ranks.get(&id))
                    .map_or(items.len(), |rank| {
                        photo_ranks.partition_point(|photo| photo < rank)
                    });
                (cut, block)
            })
            .collect();
        boundaries.sort_by_key(|(cut, _)| *cut);
        let mut parts = Vec::new();
        let mut start = 0;
        for (cut, block) in boundaries {
            if cut > start {
                parts.push(Part::Photos(start..cut));
            }
            parts.push(Part::Text(block));
            start = cut;
        }
        if start < items.len() || parts.is_empty() {
            parts.push(Part::Photos(start..items.len()));
        }
        parts
    }
}

struct Editor {
    input: Entity<TextArea>,
    _subscriptions: [Subscription; 2],
}

#[derive(Default)]
pub(super) struct Panel {
    scope: Option<(u64, String)>,
    editors: HashMap<u64, Editor>,
}

impl Laika {
    pub(super) fn render_album_story(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(album) = self.active_album() else {
            return div().into_any_element();
        };
        let scope = (self.generation, album.collection.clone());
        let selected = album
            .cell(self.selected)
            .filter(|cell| cell.placed)
            .map(|cell| cell.photo);
        let blocks: Vec<_> = album
            .story
            .iter()
            .map(|block| {
                let position = block
                    .before
                    .filter(|&id| self.catalog.contains(id))
                    .map(|id| format!("Before {}", self.catalog.photo(id).name))
                    .unwrap_or_else(|| "End of album".into());
                (block.clone(), position)
            })
            .collect();
        let panel = &mut self.album_workspace.story_panel;
        if panel.scope.as_ref() != Some(&scope) {
            panel.scope = Some(scope.clone());
            panel.editors.clear();
        }
        let ids: HashSet<_> = blocks.iter().map(|(block, _)| block.id).collect();
        panel.editors.retain(|id, _| ids.contains(id));
        let style = ui::theme(cx);
        let muted = ui::palette(cx).text_muted;
        let add = Kind::ALL.map(|kind| {
            let label = match kind {
                Kind::Heading => "Heading",
                Kind::Paragraph => "Paragraph",
                Kind::Section => "Section",
            };
            let id = format!("album-add-{}", kind.id());
            div()
                .debug_selector({
                    let id = id.clone();
                    move || id.clone()
                })
                .child(
                    Button::new(label)
                        .id(ui::id(&id))
                        .size(Size::Small)
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.add_album_story_block(kind, cx);
                            window.refresh();
                        })),
                )
        });
        let rows = blocks
            .iter()
            .map(|(block, position)| {
                let id = block.id;
                let editor = panel.editors.entry(id).or_insert_with(|| {
                    let input = cx.new(|cx| {
                        let mut area = TextArea::new(cx).with_label(block.kind.label());
                        area.set_value(&block.text, cx);
                        area
                    });
                    let scope = scope.clone();
                    let edited = cx.subscribe(&input, move |app, _, event: &InputChanged, cx| {
                        if app.module != Module::Album
                            || app.generation != scope.0
                            || app
                                .active_album()
                                .is_none_or(|album| album.collection != scope.1)
                        {
                            return;
                        }
                        let group = Group::AlbumStoryText(scope.1.clone(), id);
                        app.edit_album_grouped(
                            "edit album text block",
                            Some(group),
                            cx,
                            |catalog, album| {
                                let album = catalog.albums.get_mut(album).expect("active album");
                                let Some(block) =
                                    album.story.iter_mut().find(|block| block.id == id)
                                else {
                                    return false;
                                };
                                if block.text == event.0 {
                                    return false;
                                }
                                block.text.clone_from(&event.0);
                                album.changed = true;
                                true
                            },
                        );
                    });
                    let blur = cx.on_blur(&input.read(cx).focus_handle(cx), window, |app, _, _| {
                        app.undo_log.end_text_edit();
                    });
                    Editor {
                        input,
                        _subscriptions: [edited, blur],
                    }
                });
                editor
                    .input
                    .update(cx, |input, cx| input.set_value(&block.text, cx));
                let action = |label: &'static str, key: &str| {
                    Button::new(label)
                        .id(ui::id(&format!("album-story-{id}-{key}")))
                        .variant(Variant::Ghost)
                        .size(Size::Small)
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(style.spacing.xsmall))
                    .p(px(style.spacing.xsmall))
                    .border_1()
                    .border_color(ui::palette(cx).border)
                    .child(div().child(block.kind.label()))
                    .child(div().text_color(muted).child(position.clone()))
                    .child(
                        div()
                            .debug_selector(move || format!("album-story-input-{id}"))
                            .child(editor.input.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .child(
                                action("Before selected", "before")
                                    .disabled(selected.is_none() || block.before == selected)
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.move_album_story_block(id, selected, cx)
                                    })),
                            )
                            .child(
                                action("Move to end", "end")
                                    .disabled(block.before.is_none())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.move_album_story_block(id, None, cx)
                                    })),
                            )
                            .child(action("Remove", "remove").on_click(cx.listener(
                                move |app, _, _, cx| {
                                    app.edit_album(
                                        "remove album text block",
                                        cx,
                                        |catalog, album| {
                                            let album = catalog
                                                .albums
                                                .get_mut(album)
                                                .expect("active album");
                                            let before = album.story.len();
                                            album.story.retain(|block| block.id != id);
                                            let changed = album.story.len() != before;
                                            album.changed |= changed;
                                            changed
                                        },
                                    );
                                },
                            ))),
                    )
            })
            .collect::<Vec<_>>();
        div()
            .id("album-story")
            .mt(px(style.spacing.medium))
            .flex()
            .flex_col()
            .gap(px(style.spacing.small))
            .text_size(px(style.typography.caption))
            .child(
                div()
                    .font_weight(gpui_pre::FontWeight::SEMIBOLD)
                    .child("Story"),
            )
            .child(div().text_color(muted).child(if selected.is_some() {
                "Add a block before the selected photo."
            } else {
                "Add a block at the end of the album."
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(style.spacing.xsmall))
                    .children(add),
            )
            .children(rows)
            .into_any_element()
    }

    fn add_album_story_block(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let selected = self.selected;
        self.edit_album("add album text block", cx, |catalog, id| {
            let album = catalog.albums.get_mut(id).expect("active album");
            let before = album
                .cell(selected)
                .filter(|cell| cell.placed)
                .map(|cell| cell.photo);
            let id = album
                .story
                .iter()
                .map(|block| block.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            album.story.push(Block {
                id,
                kind,
                text: String::new(),
                before,
            });
            album.changed = true;
            true
        });
    }

    fn move_album_story_block(&mut self, id: u64, before: Option<PhotoId>, cx: &mut Context<Self>) {
        self.edit_album("move album text block", cx, |catalog, album| {
            let album = catalog.albums.get_mut(album).expect("active album");
            let Some(block) = album.story.iter_mut().find(|block| block.id == id) else {
                return false;
            };
            if block.before == before {
                return false;
            }
            block.before = before;
            album.changed = true;
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::album::layout::{Breakpoint, Grid, Span};

    #[test]
    fn album_story_and_responsive_overrides_survive_catalog_round_trip() {
        let mut album = Album::new("story", [10, 11, 12]);
        album.responsive_grids[1] = Some(Grid {
            columns: 2,
            ..Grid::default()
        });
        album.cells[2].responsive_spans[1] = Some(Span::full(2));
        album.story.push(Block {
            id: 1,
            kind: Kind::Section,
            text: "Ridge".into(),
            before: Some(11),
        });
        album.page.published_url = "https://example.com/story/".into();
        let decoded = Album::from_json(&album.to_json()).unwrap();
        assert_eq!(album, decoded);

        let items = [
            Item::new(10, Span::ONE, 1.0, false),
            Item::new(12, Span::ONE, 1.0, false),
        ];
        let (grid, columns, phone) = decoded.layout_inputs(Breakpoint::Phone, &items);
        assert_eq!(columns, 2);
        assert_eq!(grid.columns, 2);
        assert_eq!(phone[1].span, Span::full(2));
        assert_eq!(
            decoded.layout_inputs(Breakpoint::Tablet, &items).2.as_ref(),
            &items
        );
        let parts = decoded.story_parts(&phone);
        assert!(
            matches!(&parts[..], [Part::Photos(first), Part::Text(block), Part::Photos(last)]
            if *first == (0..1) && block.id == 1 && *last == (1..2))
        );
        album.reconcile(&HashSet::from([10, 12]), [10, 12]);
        assert_eq!(album.story[0].before, Some(12));
    }
}
