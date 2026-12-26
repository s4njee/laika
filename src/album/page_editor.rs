//! The page masthead's two editing surfaces share a catalog edit and undo scope.

use gpui_pre::{
    AnyElement, Context, CursorStyle, Entity, Focusable, FontWeight, IntoElement, KeyBinding,
    Subscription, Window, actions, div, font, prelude::*, px, rgb,
};
use mkit::{
    text_area::{InlineStyle, InputChanged as AreaChanged, TextArea},
    text_field::{InputChanged as FieldChanged, TextField},
};

use super::{Album, PageText, page::PageStyle};
use crate::{
    app::{Laika, Module},
    ui,
    undo::Group,
};

actions!(album_page_editor, [FinishText]);

const KEY_CONTEXT: &str = "AlbumPageText";

pub(crate) fn key_bindings() -> [KeyBinding; 1] {
    [KeyBinding::new("escape", FinishText, Some(KEY_CONTEXT))]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Title,
    Eyebrow,
    Lede,
    Meta,
    SiteName,
    BackLabel,
    BackUrl,
    PublishedUrl,
}

impl Field {
    const ALL: [Self; 8] = [
        Self::Title,
        Self::Eyebrow,
        Self::Lede,
        Self::Meta,
        Self::SiteName,
        Self::BackLabel,
        Self::BackUrl,
        Self::PublishedUrl,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Eyebrow => "eyebrow",
            Self::Lede => "lede",
            Self::Meta => "meta",
            Self::SiteName => "site-name",
            Self::BackLabel => "back-label",
            Self::BackUrl => "back-url",
            Self::PublishedUrl => "published-url",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Title => "Title",
            Self::Eyebrow => "Eyebrow",
            Self::Lede => "Lede",
            Self::Meta => "Meta line",
            Self::SiteName => "Site name",
            Self::BackLabel => "Back link label",
            Self::BackUrl => "Back link URL",
            Self::PublishedUrl => "Published album URL",
        }
    }

    pub(super) fn text(self, page: &PageText) -> &str {
        match self {
            Self::Title => &page.title,
            Self::Eyebrow => &page.eyebrow,
            Self::Lede => &page.lede,
            Self::Meta => &page.meta,
            Self::SiteName => &page.site_name,
            Self::BackLabel => &page.back_label,
            Self::BackUrl => &page.back_url,
            Self::PublishedUrl => &page.published_url,
        }
    }

    fn text_mut(self, page: &mut PageText) -> &mut String {
        match self {
            Self::Title => &mut page.title,
            Self::Eyebrow => &mut page.eyebrow,
            Self::Lede => &mut page.lede,
            Self::Meta => &mut page.meta,
            Self::SiteName => &mut page.site_name,
            Self::BackLabel => &mut page.back_label,
            Self::BackUrl => &mut page.back_url,
            Self::PublishedUrl => &mut page.published_url,
        }
    }

    fn inline_style(self, page: PageStyle, width: f32, scale: f32) -> InlineStyle {
        let (size, line_height, weight, color) = match self {
            Self::Title => (
                page.title_size,
                page.title_line,
                page.title_weight,
                page.ink,
            ),
            Self::Eyebrow => (
                page.body_size,
                page.body_line,
                FontWeight::NORMAL,
                page.accent,
            ),
            Self::Meta => (
                page.body_size,
                page.body_line,
                FontWeight::NORMAL,
                page.secondary_ink,
            ),
            _ => (page.body_size, page.body_line, FontWeight::NORMAL, page.ink),
        };
        let mut font = font(page.font);
        font.weight = weight;
        InlineStyle {
            font,
            size: px(size * scale),
            line_height: px(line_height * scale),
            width: px(width * scale),
            color: rgb(color),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    generation: u64,
    album: String,
}

impl Scope {
    fn new(album: &Album, generation: u64) -> Self {
        Self {
            generation,
            album: album.collection.clone(),
        }
    }

    fn matches(&self, app: &Laika) -> bool {
        app.module == Module::Album
            && self.generation == app.generation
            && app
                .active_album()
                .is_some_and(|album| album.collection == self.album)
    }
}

pub(super) struct CanvasEditor {
    scope: Scope,
    field: Field,
    input: Entity<TextArea>,
    prefilled_title: bool,
    _subscriptions: [Subscription; 2],
}

enum Input {
    Line(Entity<TextField>),
    Area(Entity<TextArea>),
}

impl Input {
    fn element(&self) -> AnyElement {
        match self {
            Self::Line(input) => input.clone().into_any_element(),
            Self::Area(input) => input.clone().into_any_element(),
        }
    }

    fn sync(&self, text: &str, cx: &mut Context<Laika>) {
        match self {
            Self::Line(input) => input.update(cx, |input, cx| input.set_value(text, cx)),
            Self::Area(input) => input.update(cx, |input, cx| input.set_value(text, cx)),
        }
    }
}

pub(super) struct PageInspector {
    scope: Scope,
    inputs: [Input; 8],
    _subscriptions: Vec<Subscription>,
}

impl PageInspector {
    fn new(scope: Scope, page: &PageText, window: &mut Window, cx: &mut Context<Laika>) -> Self {
        let mut subscriptions = Vec::new();
        let inputs = Field::ALL.map(|field| {
            let scope = scope.clone();
            let text = field.text(page);
            if field == Field::Lede {
                let input = cx.new(|cx| {
                    let mut input = TextArea::new(cx).with_label(field.label());
                    input.set_value(text, cx);
                    input
                });
                subscriptions.push(
                    cx.subscribe(&input, move |app, _, event: &AreaChanged, cx| {
                        app.edit_page_text(&scope, field, &event.0, cx);
                    }),
                );
                subscriptions.push(cx.on_blur(
                    &input.read(cx).focus_handle(cx),
                    window,
                    |app, _, _| {
                        app.undo_log.end_text_edit();
                    },
                ));
                Input::Area(input)
            } else {
                let input = cx.new(|cx| {
                    let mut input = TextField::new(cx).with_label(field.label());
                    input.set_value(text, cx);
                    match field {
                        Field::Title => input.with_placeholder("Album name"),
                        Field::BackUrl => input.with_placeholder("https://"),
                        Field::PublishedUrl => input.with_placeholder("https://example.com/album/"),
                        _ => input,
                    }
                });
                subscriptions.push(cx.subscribe(
                    &input,
                    move |app, _, event: &FieldChanged, cx| {
                        app.edit_page_text(&scope, field, &event.0, cx);
                    },
                ));
                subscriptions.push(cx.on_blur(
                    &input.read(cx).focus_handle(cx),
                    window,
                    |app, _, _| {
                        app.undo_log.end_text_edit();
                    },
                ));
                Input::Line(input)
            }
        });
        Self {
            scope,
            inputs,
            _subscriptions: subscriptions,
        }
    }

    fn render(&self, cx: &Context<Laika>) -> AnyElement {
        let theme = ui::theme(cx);
        let muted = ui::palette(cx).text_muted;
        div()
            .debug_selector(|| "album-page-settings".into())
            .flex()
            .flex_col()
            .gap(px(theme.spacing.small))
            .children(
                Field::ALL
                    .into_iter()
                    .zip(&self.inputs)
                    .map(|(field, input)| {
                        div()
                            .debug_selector(move || format!("album-page-field-{}", field.id()))
                            .flex()
                            .flex_col()
                            .gap(px(theme.spacing.xsmall))
                            .child(
                                div()
                                    .text_size(px(theme.typography.caption))
                                    .child(field.label()),
                            )
                            .child(input.element())
                            .when(field == Field::Meta, |row| {
                                row.child(
                                    div()
                                        .text_size(px(theme.typography.caption))
                                        .text_color(muted)
                                        .child("{count} photographs · {places} · {dates}"),
                                )
                            })
                            .when(field == Field::PublishedUrl, |row| {
                                row.child(div().text_size(px(theme.typography.caption)).text_color(muted)
                                    .child("Used for hosted link previews. Enter the folder URL ending in / or the full index.html URL."))
                            })
                    }),
            )
            .into_any_element()
    }
}

impl Laika {
    pub(super) fn render_page_inspector(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let album = self.active_album()?;
        let scope = Scope::new(album, self.generation);
        if let Some(inspector) = &self.album_workspace.page_inspector
            && inspector.scope == scope
        {
            for (field, input) in Field::ALL.into_iter().zip(&inspector.inputs) {
                input.sync(field.text(&album.page), cx);
            }
            return Some(inspector.render(cx));
        }
        let inspector = PageInspector::new(scope, &album.page, window, cx);
        let element = inspector.render(cx);
        self.album_workspace.page_inspector = Some(inspector);
        Some(element)
    }

    fn edit_page_text(&mut self, scope: &Scope, field: Field, text: &str, cx: &mut Context<Self>) {
        if !scope.matches(self) {
            return;
        }
        let group = Group::AlbumPageText(scope.album.clone(), field);
        self.edit_album_grouped("change album page text", Some(group), cx, |catalog, id| {
            let album = catalog.albums.get_mut(id).expect("active album");
            let target = field.text_mut(&mut album.page);
            if target == text {
                return false;
            }
            text.clone_into(target);
            album.changed = true;
            true
        });
    }

    fn begin_page_text(
        &mut self,
        scope: Scope,
        field: Field,
        style: InlineStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !scope.matches(self) {
            return;
        }
        let album = self.active_album().expect("active album");
        let prefilled_title = field == Field::Title && album.page.title.trim().is_empty();
        let original = if field == Field::Title {
            super::module::album_title(album, self)
        } else {
            field.text(&album.page)
        }
        .to_owned();
        let input = cx.new(|cx| {
            let mut input = TextArea::new(cx).with_label(field.label());
            input.set_value(original, cx);
            input.set_inline_style(style, cx);
            input
        });
        let edit_scope = scope.clone();
        let id = input.entity_id();
        let text = cx.subscribe(&input, move |app, _, event: &AreaChanged, cx| {
            if let Some(editor) = app.album_workspace.canvas_page_editor.as_mut()
                && editor.input.entity_id() == id
            {
                editor.prefilled_title = false;
            }
            app.edit_page_text(&edit_scope, field, &event.0, cx);
        });
        let focus = input.read(cx).focus_handle(cx);
        let blur = cx.on_blur(&focus, window, move |app, _, cx| {
            if app
                .album_workspace
                .canvas_page_editor
                .as_ref()
                .is_some_and(|edit| edit.input.entity_id() == id)
            {
                app.album_workspace.canvas_page_editor = None;
                app.undo_log.end_text_edit();
                cx.notify();
            }
        });
        self.undo_log.end_text_edit();
        self.album_workspace.canvas_page_editor = Some(CanvasEditor {
            scope,
            field,
            input,
            prefilled_title,
            _subscriptions: [text, blur],
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn canvas_page_text(
        &self,
        album: &Album,
        field: Field,
        display: String,
        geometry: (f32, f32),
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let scope = Scope::new(album, self.generation);
        let style = field.inline_style(album.theme.page(), geometry.0, geometry.1);
        let key = format!("album-page-{}", field.id());

        let active = self
            .album_workspace
            .canvas_page_editor
            .as_ref()
            .filter(|editor| editor.scope == scope && editor.field == field);
        if let Some(editor) = active {
            editor.input.update(cx, |input, cx| {
                let raw = field.text(&album.page);
                // The album name is prefilled for an unset title. Don't replace it on redraw.
                if !editor.prefilled_title && input.text() != raw {
                    input.set_value(raw, cx);
                }
                input.set_inline_style(style, cx);
            });
            return Some(
                div()
                    .id(ui::id(&key))
                    .debug_selector(move || key.clone())
                    .key_context(KEY_CONTEXT)
                    .on_action(cx.listener(|app, _: &FinishText, window, cx| {
                        app.album_workspace.canvas_page_editor = None;
                        app.undo_log.end_text_edit();
                        window.focus(&app.focus, cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .debug_selector(|| "album-page-inline-editor".into())
                            .child(editor.input.clone()),
                    )
                    .into_any_element(),
            );
        }
        if display.trim().is_empty() && field != Field::Title {
            return None;
        }
        let mut text = div()
            .id(ui::id(&key))
            .debug_selector(move || key.clone())
            .focusable()
            .tab_stop(true)
            .role(gpui_pre::accesskit::Role::Button)
            .aria_label(format!("Edit {}", field.label().to_lowercase()))
            .aria_description(display.clone())
            .cursor(CursorStyle::IBeam)
            .font(style.font.clone())
            .text_size(style.size)
            .line_height(style.line_height)
            .text_color(style.color)
            .child(display);
        text = text.on_click(cx.listener(move |app, _, window, cx| {
            app.begin_page_text(scope.clone(), field, style.clone(), window, cx);
        }));
        Some(text.into_any_element())
    }
}
