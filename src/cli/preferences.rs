use std::ffi::OsString;
use std::path::Path;

use serde_json::{Value, json};

use crate::{
    db::WriteBatch,
    settings::{Definition, Kind, LABEL_NAMES, Prefs, REGISTRY, Scope, Section},
};

use super::{Args, Error, Output, Result, Session};

pub(super) fn run(args: &[OsString], defaults: &Prefs, preferences_path: &Path) -> Result<Output> {
    let (verb, rest) = args
        .split_first()
        .ok_or_else(|| Error::Usage("Expected settings get, set, or list.".into()))?;
    let args = Args::parse(rest, &["--catalog"])?;
    let catalog_path = args.path("--catalog");
    match (verb.to_str(), args.positional.as_slice()) {
        (Some("list"), []) => {
            let session = catalog_path
                .map(|path| Session::open(Some(path), defaults))
                .transpose()?;
            let prefs = session.as_ref().map_or(defaults, |session| &session.prefs);
            let entries: Vec<_> = definitions()
                .map(|entry| {
                    json!({
                        "id": entry.id, "label": entry.label, "section": entry.section.id(),
                        "scope": if entry.scope == Scope::App { "app" } else { "catalog" },
                        "value": entry.json(prefs), "type": entry.kind.expected(),
                        "optional": entry.optional,
                    })
                })
                .collect();
            Ok(json!(entries).into())
        }
        (Some("get"), [id]) => {
            let entry = find(id)?;
            let session = catalog_path
                .map(|path| Session::open(Some(path), defaults))
                .transpose()?;
            Ok(entry
                .json(session.as_ref().map_or(defaults, |session| &session.prefs))
                .into())
        }
        (Some("set"), [id, raw]) => {
            let entry = find(id)?;
            let raw = raw
                .to_str()
                .ok_or_else(|| Error::Usage("The setting value must be UTF-8.".into()))?;
            let value = value(entry, raw)?;
            let result = match (entry.scope, catalog_path) {
                (Scope::App, None) => {
                    let prefs =
                        Prefs::modify_when(preferences_path, |prefs| entry.set_json(prefs, &value))
                            .map_err(|error| format!("Couldn’t save preferences. {error}"))?;
                    entry.json(&prefs)
                }
                (Scope::Catalog, Some(path)) => {
                    let mut session = Session::open(Some(path), defaults)?;
                    session.catalog.settings =
                        session.catalog.settings.edited(defaults, |prefs| {
                            entry.set_json(prefs, &value);
                        })?;
                    let effective = session.catalog.settings.resolve(defaults);
                    let renamed = session
                        .catalog
                        .apply_label_names(effective.get(&LABEL_NAMES).clone());
                    session.relabelled.extend(renamed);
                    session.relabelled.sort_unstable();
                    session.relabelled.dedup();
                    let photos = session
                        .relabelled
                        .into_iter()
                        .map(|id| session.catalog.photo(id).clone())
                        .collect();
                    session.db.write(&WriteBatch {
                        photos,
                        meta: Some(crate::db::CatalogMeta::of(&session.catalog)),
                        ..Default::default()
                    })?;
                    entry.json(&effective)
                }
                (Scope::Catalog, None) => {
                    return Err(Error::Usage(format!(
                        "Use --catalog PATH to set {} for a catalog.",
                        entry.id
                    )));
                }
                _ => {
                    return Err(Error::Usage(format!(
                        "{} is an app setting. Omit --catalog.",
                        entry.id
                    )));
                }
            };
            Ok(result.into())
        }
        _ => Err(Error::Usage(
            "Expected settings list, settings get ID, or settings set ID VALUE.".into(),
        )),
    }
}

fn definitions() -> impl Iterator<Item = &'static Definition> {
    REGISTRY.iter().copied().filter(|entry| {
        entry.available() && entry.section != Section::Internal && entry.scope != Scope::Workspace
    })
}

fn find(id: &OsString) -> Result<&'static Definition> {
    definitions().find(|entry| *id == entry.id).ok_or_else(|| {
        Error::Usage(format!(
            "Unknown setting {}. Use laika settings list for available IDs.",
            id.to_string_lossy()
        ))
    })
}

fn value(entry: &'static Definition, raw: &str) -> Result<Value> {
    let parsed = serde_json::from_str::<Value>(raw);
    let value = match (entry.kind, parsed) {
        (Kind::Text | Kind::Choice(_) | Kind::Path | Kind::TileUrl, Ok(Value::String(text))) => {
            Value::String(text)
        }
        (_, Ok(Value::Null)) if entry.optional => Value::Null,
        (Kind::Text | Kind::Choice(_) | Kind::Path | Kind::TileUrl, _) => Value::String(raw.into()),
        (_, Ok(value)) => value,
        _ => {
            return Err(Error::Usage(format!(
                "{} expects {}.",
                entry.id,
                entry.kind.expected()
            )));
        }
    };
    if !entry.set_json(&mut Prefs::default(), &value) {
        return Err(Error::Usage(format!(
            "{} expects {}.",
            entry.id,
            entry.kind.expected()
        )));
    }
    Ok(value)
}
