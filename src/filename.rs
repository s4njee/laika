//! Filename tokens shared by import and export.

use chrono::{Datelike, NaiveDate};
use gpui_pre::{AppContext, Context, Div, Entity, div, prelude::*, px};
use mkit::{
    button::{Button, Size, Variant},
    text_field::TextField,
};

pub(crate) const FILE_TOKENS: &[&str] = &["{name}", "{seq}", "{date}", "{title}", "{text}"];
pub(crate) const DATE_TOKENS: &[&str] = &["{year}", "{month}", "{day}", "{date}"];

pub(crate) fn valid(pattern: &str, tokens: &[&str]) -> bool {
    let mut rest = pattern;
    while let Some(index) = rest.find(['{', '}']) {
        rest = &rest[index..];
        let Some(token) = tokens.iter().find(|token| rest.starts_with(**token)) else {
            return false;
        };
        rest = &rest[token.len()..];
    }
    true
}

fn expand(pattern: &str, field: impl Fn(&str) -> Option<String>) -> String {
    let mut expanded = String::new();
    let mut rest = pattern;
    while let Some(start) = rest.find('{') {
        expanded.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find('}') else { break };
        let token = &rest[..=end];
        match field(token) {
            Some(value) => expanded.push_str(&value),
            None => expanded.push_str(token),
        }
        rest = &rest[end + 1..];
    }
    expanded.push_str(rest);
    expanded
}

pub(crate) fn stem(
    pattern: &str,
    name: &str,
    sequence: usize,
    date: &str,
    title: &str,
    text: &str,
) -> String {
    let original = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let title = if title.trim().is_empty() {
        original
    } else {
        title.trim()
    };
    let text = if text.trim().is_empty() {
        "Untitled"
    } else {
        text.trim()
    };
    let expanded = expand(pattern, |token| {
        Some(match token {
            "{name}" => original.to_owned(),
            "{seq}" => format!("{sequence:04}"),
            "{date}" => date.to_owned(),
            "{title}" => title.to_owned(),
            "{text}" => text.to_owned(),
            _ => return None,
        })
    });
    let name = segment(&expanded);
    if name.is_empty() {
        segment(original)
    } else {
        name
    }
}

pub(crate) fn segment(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if matches!(c, '/' | ':' | '\\') || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

pub(crate) fn dated_folder(pattern: &str, date: NaiveDate) -> std::path::PathBuf {
    expand(pattern, |token| {
        Some(match token {
            "{year}" => format!("{:04}", date.year()),
            "{month}" => format!("{:02}", date.month()),
            "{day}" => format!("{:02}", date.day()),
            "{date}" => date.format("%Y-%m-%d").to_string(),
            _ => return None,
        })
    })
    .split('/')
    .collect()
}

pub(crate) fn valid_folder(pattern: &str) -> bool {
    pattern.is_empty()
        || (valid(pattern, DATE_TOKENS)
            && pattern
                .split('/')
                .all(|part| !matches!(part.trim(), "" | "." | "..") && segment(part) == part))
}

pub(crate) fn editor<T: 'static>(
    field: Entity<TextField>,
    tokens: &'static [&'static str],
    cx: &Context<T>,
) -> Div {
    div().child(
        div()
            .id(if tokens == FILE_TOKENS {
                "filename-token-editor"
            } else {
                "date-token-editor"
            })
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(field.clone())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .children(tokens.iter().map(|&token| {
                        let field = field.clone();
                        Button::new(token)
                            .id(crate::ui::id(token))
                            .variant(Variant::Outline)
                            .size(Size::Small)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                field.update(cx, |input, cx| {
                                    let value = format!("{}{token}", input.text());
                                    input.set_value(value, cx);
                                });
                                cx.notify();
                            }))
                    })),
            ),
    )
}
