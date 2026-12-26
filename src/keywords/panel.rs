use std::collections::HashSet;

use gpui_pre::{
    Context, Div, Entity, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    PathPromptOptions, Stateful, Subscription, Window, div, prelude::*, px,
};
use mkit::button::{Button, Size, Variant};
use mkit::context_menu::MenuItem;
use mkit::tag_input::Suggestion;
use mkit::tree::{self, Tree, TreeNode};

use super::{KeywordIndex, KeywordRow, descendant, is_component, leaf, path_of, unique};
use crate::app::Laika;
use crate::catalog::PhotoId;
use crate::history::{Ask, MenuTarget};
use crate::ui::{self, palette, theme};

pub(crate) struct KeywordPanel {
    tree: Entity<Tree>,
    index: KeywordIndex,
    index_key: Option<(u64, u64)>,
    tree_key: Option<(u64, u64)>,
    painter: Option<String>,
    stroke: Option<HashSet<PhotoId>>,
    _subscriptions: [Subscription; 2],
}

impl KeywordPanel {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Laika>) -> Self {
        let tree = cx.new(|_| Tree::new("Keyword List", Vec::new()));
        let subscriptions = [
            cx.subscribe(&tree, |_, _, _: &tree::ActiveChanged, cx| cx.notify()),
            cx.subscribe_in(
                &tree,
                window,
                |app, _, e: &tree::ContextRequested, window, cx| {
                    app.open_menu(
                        MenuTarget::Keywords(Some(e.id.clone())),
                        e.position,
                        window,
                        cx,
                    );
                },
            ),
        ];
        Self {
            tree,
            index: KeywordIndex::default(),
            index_key: None,
            tree_key: None,
            painter: None,
            stroke: None,
            _subscriptions: subscriptions,
        }
    }
}

fn node(row: KeywordRow, book: &super::KeywordBook) -> TreeNode {
    let KeywordRow {
        path,
        count,
        children,
    } = row;
    let name = leaf(&path).to_owned();
    let detail = book
        .definitions
        .get(&path)
        .filter(|def| !def.synonyms.is_empty())
        .map_or_else(
            || count.to_string(),
            |def| format!("{count} · {}", def.synonyms.join(", ")),
        );
    if children.is_empty() {
        TreeNode::leaf(path, name)
    } else {
        TreeNode::branch(
            path,
            name,
            children
                .into_iter()
                .map(|row| node(row, book))
                .collect::<Vec<_>>(),
        )
    }
    .detail(detail)
}

impl Laika {
    fn keyword_index(&mut self) -> &KeywordIndex {
        let key = (self.generation, self.catalog.revision());
        if self.keyword_panel.index_key != Some(key) {
            self.keyword_panel.index = KeywordIndex::of(&self.catalog);
            self.keyword_panel.index_key = Some(key);
        }
        &self.keyword_panel.index
    }

    pub(crate) fn canonical_keywords(&mut self, words: Vec<String>) -> Vec<String> {
        if words.is_empty() {
            return words;
        }
        self.keyword_index();
        let book = &self.catalog.keyword_book;
        let index = &self.keyword_panel.index;
        unique(words.into_iter().map(|word| index.canonical(word, book)))
    }

    pub(crate) fn suggest_keywords(&mut self, query: &str, cx: &mut Context<Self>) {
        if !super::SUPPORTED || self.module != crate::app::Module::Library || !self.has_photos() {
            return;
        }
        self.keyword_index();
        let suggestions =
            self.keyword_panel
                .index
                .suggestions(query, &self.photo().keywords, &self.catalog);
        self.keywords.update(cx, |field, cx| {
            field.set_query_suggestions(suggestions.into_iter().map(Suggestion::new).collect(), cx)
        });
    }

    pub(crate) fn remember_keywords(&mut self, words: &[String]) {
        self.catalog_dirty |= self.catalog.keyword_book.remember(words);
    }

    fn save_keyword_book(
        &mut self,
        before: Option<crate::undo::CatalogBefore>,
        label: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.catalog_dirty = true;
        self.catalog.invalidate_queries();
        self.record_catalog(before, label);
        self.save_now(cx);
        self.refresh_keyword_suggestions(cx);
        cx.notify();
    }

    pub(crate) fn refresh_keyword_suggestions(&mut self, cx: &mut Context<Self>) {
        let query = self.keywords.read(cx).query().to_owned();
        self.suggest_keywords(&query, cx);
    }

    pub(crate) fn finish_keyword_dialog(
        &mut self,
        ask: Ask,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let before = self.catalog_before();
        match ask {
            Ask::NewKeyword => {
                let Some(path) = path_of(&value) else {
                    return self.show_notice("Enter a keyword path with names separated by |.", cx);
                };
                let path = self.canonical_keywords(vec![path]).remove(0);
                self.catalog
                    .keyword_book
                    .definitions
                    .entry(path)
                    .or_default();
                self.save_keyword_book(before, "create keyword", cx);
            }
            Ask::RenameKeyword => {
                let Some(from) = self.keyword_panel.tree.read(cx).active().map(str::to_owned)
                else {
                    return;
                };
                let Some(to) = path_of(&value) else {
                    return self.show_notice("Enter a keyword path with names separated by |.", cx);
                };
                self.rename_keyword(&from, &to, before, cx);
            }
            Ask::KeywordSynonyms => {
                let Some(path) = self.keyword_panel.tree.read(cx).active().map(str::to_owned)
                else {
                    return;
                };
                let synonyms = value
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>();
                if synonyms.iter().any(|word| !is_component(word)) {
                    return self.show_notice("Enter plain synonym names separated by commas.", cx);
                }
                self.catalog
                    .keyword_book
                    .definitions
                    .entry(path)
                    .or_default()
                    .synonyms = unique(synonyms.into_iter().map(str::to_owned));
                self.save_keyword_book(before, "edit keyword synonyms", cx);
            }
            Ask::SaveKeywordSet => {
                let words = self.photo().keywords.clone();
                if words.is_empty() {
                    return;
                }
                self.catalog.keyword_book.sets.insert(value, unique(words));
                self.save_keyword_book(before, "save keyword set", cx);
            }
            _ => {}
        }
    }

    fn rename_keyword(
        &mut self,
        from: &str,
        to: &str,
        before: Option<crate::undo::CatalogBefore>,
        cx: &mut Context<Self>,
    ) {
        if from == to {
            return;
        }
        let index = self.keyword_index();
        let moves_into_itself = descendant(to, from).is_some();
        let collides = index
            .counts
            .keys()
            .filter_map(|path| descendant(path, from))
            .any(|tail| {
                let target = format!("{to}{tail}").to_lowercase();
                index
                    .counts
                    .keys()
                    .any(|path| path.to_lowercase() == target && descendant(path, from).is_none())
            });
        if moves_into_itself || collides {
            return self.show_notice(
                "That keyword path already exists or is inside the keyword being renamed.",
                cx,
            );
        }
        let ids: Vec<_> = self
            .catalog
            .photos()
            .iter()
            .filter(|photo| {
                photo
                    .keywords
                    .iter()
                    .any(|path| descendant(path, from).is_some())
            })
            .map(|photo| photo.id)
            .collect();
        let photos = self.capture_photos(&ids, false);
        self.catalog.keyword_book.rename(from, to);
        for id in ids {
            let photo = self.catalog.photo_mut(id);
            photo.keywords = unique(photo.keywords.iter().map(|path| {
                descendant(path, from).map_or_else(|| path.clone(), |tail| format!("{to}{tail}"))
            }));
            self.dirty.insert(id);
        }
        if self
            .keyword_panel
            .painter
            .as_deref()
            .is_some_and(|path| descendant(path, from).is_some())
        {
            self.stop_keyword_painter(cx);
        }
        self.catalog_dirty = true;
        self.catalog.invalidate_queries();
        self.record_catalog_and_photos(before, "rename keyword", photos, None);
        self.save_now(cx);
        self.sync_metadata(cx);
        cx.notify();
    }

    fn apply_keyword_words(
        &mut self,
        mut ids: Vec<PhotoId>,
        words: &[String],
        cx: &mut Context<Self>,
    ) {
        ids.retain(|&id| {
            self.catalog.contains(id)
                && words
                    .iter()
                    .any(|word| !self.catalog.photo(id).keywords.contains(word))
        });
        if ids.is_empty() {
            return;
        }
        self.remember_keywords(words);
        let count = self.mark_photos(&ids, "apply keywords", None, cx, |photo| {
            photo.keywords = unique(photo.keywords.iter().cloned().chain(words.iter().cloned()));
        });
        self.sync_metadata(cx);
        self.notice_batch(count, |n| format!("Applied keywords to {n} photos"), cx);
    }

    pub(crate) fn painting_keywords(&self) -> bool {
        self.stack_view() && self.keyword_panel.painter.is_some()
    }

    pub(crate) fn stop_keyword_painter(&mut self, cx: &mut Context<Self>) {
        self.finish_keyword_stroke(cx);
        if self.keyword_panel.painter.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn finish_keyword_stroke(&mut self, cx: &mut Context<Self>) {
        if let Some(ids) = self.keyword_panel.stroke.take()
            && let Some(word) = self.keyword_panel.painter.clone()
        {
            self.apply_keyword_words(ids.into_iter().collect(), &[word], cx);
        }
    }

    pub(crate) fn keyword_paint_tile(
        &self,
        tile: Stateful<Div>,
        id: PhotoId,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        tile.when(self.painting_keywords(), |tile| {
            tile.cursor_crosshair()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |app, _: &MouseDownEvent, window, cx| {
                        window.focus(&app.focus, cx);
                        app.keyword_panel.stroke = Some(HashSet::from([id]));
                    }),
                )
                .on_mouse_move(cx.listener(move |app, event: &MouseMoveEvent, _, _| {
                    if event.pressed_button == Some(MouseButton::Left)
                        && let Some(stroke) = &mut app.keyword_panel.stroke
                    {
                        stroke.insert(id);
                    }
                }))
        })
    }

    pub(crate) fn keyword_menu(&self, path: Option<&str>) -> Vec<MenuItem> {
        let mut items = vec![MenuItem::new("new", "New keyword…")];
        if let Some(path) = path {
            items.extend([
                MenuItem::new("add-child", "New child keyword…"),
                MenuItem::new("rename", "Rename or move…"),
                MenuItem::new("synonyms", "Edit synonyms…"),
                MenuItem::new("apply", format!("Apply “{}” to selection", leaf(path)))
                    .disabled(!self.has_photos()),
                MenuItem::new("paint", format!("Paint “{}”", leaf(path)))
                    .disabled(!self.stack_view()),
            ]);
        }
        items.push(
            MenuItem::new("save-set", "Save active photo’s keywords as a set…")
                .disabled(!self.has_photos() || self.photo().keywords.is_empty()),
        );
        for name in self.catalog.keyword_book.sets.keys() {
            items.push(
                MenuItem::new(format!("set:{name}"), format!("Apply set “{name}”"))
                    .disabled(!self.has_photos()),
            );
            items.push(MenuItem::new(
                format!("remove-set:{name}"),
                format!("Delete set “{name}”"),
            ));
        }
        items.push(MenuItem::new("import", "Import keyword list…"));
        items.push(MenuItem::new("export", "Export keyword list…"));
        items
    }

    pub(crate) fn keyword_menu_chosen(
        &mut self,
        path: Option<String>,
        item: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = path.as_deref() {
            self.keyword_panel
                .tree
                .update(cx, |tree, cx| tree.set_active(Some(path), cx));
            match item {
                "add-child" => {
                    self.open_history_dialog(Ask::NewKeyword, format!("{path}|New keyword"), cx)
                }
                "rename" => self.open_history_dialog(Ask::RenameKeyword, path.into(), cx),
                "synonyms" => {
                    let words = self
                        .catalog
                        .keyword_book
                        .definitions
                        .get(path)
                        .map_or_else(String::new, |def| def.synonyms.join(", "));
                    self.open_history_dialog(Ask::KeywordSynonyms, words, cx);
                }
                "apply" => self.apply_keyword_words(self.selected_photos(), &[path.into()], cx),
                "paint" => {
                    self.keyword_panel.painter = Some(path.into());
                    cx.notify();
                }
                _ => {}
            }
        }
        match item {
            "new" => self.open_history_dialog(Ask::NewKeyword, String::new(), cx),
            "save-set" => self.open_history_dialog(Ask::SaveKeywordSet, String::new(), cx),
            "import" => self.import_keywords(cx),
            "export" => self.export_keywords(cx),
            _ => {
                if let Some(name) = item.strip_prefix("set:")
                    && let Some(words) = self.catalog.keyword_book.sets.get(name).cloned()
                {
                    self.apply_keyword_words(self.selected_photos(), &words, cx);
                }
                if let Some(name) = item.strip_prefix("remove-set:") {
                    let before = self.catalog_before();
                    if self.catalog.keyword_book.sets.remove(name).is_some() {
                        self.save_keyword_book(before, "delete keyword set", cx);
                    }
                }
            }
        }
    }

    fn import_keywords(&mut self, cx: &mut Context<Self>) {
        let generation = self.generation;
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import keyword list".into()),
        });
        self.tasks.push(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let text = cx
                .background_executor()
                .spawn(async move { std::fs::read_to_string(path).map_err(|e| e.to_string()) })
                .await;
            this.update(cx, |app, cx| {
                if app.generation != generation {
                    return;
                }
                let before = app.catalog_before();
                match text.and_then(|text| app.catalog.keyword_book.import_text(&text)) {
                    Ok(count) => {
                        app.save_keyword_book(before, "import keyword list", cx);
                        app.show_notice(format!("Imported {count} keyword definitions."), cx);
                    }
                    Err(error) => {
                        app.show_notice(format!("Couldn't import the keyword list. {error}"), cx)
                    }
                }
            })
            .ok();
        }));
    }

    fn export_keywords(&mut self, cx: &mut Context<Self>) {
        self.keyword_index();
        let text = self
            .catalog
            .keyword_book
            .export_text(&self.keyword_panel.index);
        let picked = cx.prompt_for_new_path(&crate::export::default_folder(), Some("Keywords.txt"));
        self.tasks.push(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move { std::fs::write(path, text).map_err(|e| e.to_string()) })
                .await;
            this.update(cx, |app, cx| match result {
                Ok(()) => app.show_notice("Exported the keyword list.", cx),
                Err(error) => {
                    app.show_notice(format!("Couldn't export the keyword list. {error}"), cx)
                }
            })
            .ok();
        }));
    }

    pub(crate) fn render_keyword_list(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        self.keyword_index();
        if self.keyword_panel.tree_key != self.keyword_panel.index_key {
            let roots = self
                .keyword_panel
                .index
                .rows()
                .into_iter()
                .map(|row| node(row, &self.catalog.keyword_book))
                .collect();
            self.keyword_panel
                .tree
                .update(cx, |tree, cx| tree.set_roots(roots, cx));
            self.keyword_panel.tree_key = self.keyword_panel.index_key;
        }
        let t = theme(cx);
        let p = palette(cx);
        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.small))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(t.typography.caption))
                            .child("Keyword List"),
                    )
                    .child(
                        Button::new("⋯")
                            .id(ui::id("keyword-list-options"))
                            .size(Size::Small)
                            .variant(Variant::Ghost)
                            .on_click(cx.listener(
                                |app, event: &gpui_pre::ClickEvent, window, cx| {
                                    let active =
                                        app.keyword_panel.tree.read(cx).active().map(str::to_owned);
                                    app.open_menu(
                                        MenuTarget::Keywords(active),
                                        event.position(),
                                        window,
                                        cx,
                                    );
                                },
                            )),
                    ),
            )
            .when_some(self.keyword_panel.painter.clone(), |panel, path| {
                panel
                    .child(
                        div()
                            .text_size(px(t.typography.caption))
                            .text_color(p.text_muted)
                            .child(format!("Painting “{}” · Esc to finish", leaf(&path))),
                    )
                    .child(
                        Button::new("Done painting")
                            .id(ui::id("keyword-painter-done"))
                            .size(Size::Small)
                            .on_click(cx.listener(|app, _, _, cx| app.stop_keyword_painter(cx))),
                    )
            })
            .child(
                div()
                    .id("keyword-list-tree")
                    .max_h(px(220.0))
                    .overflow_y_scroll()
                    .child(self.keyword_panel.tree.clone()),
            )
    }
}
