use std::{ffi::OsString, path::Path};

use serde_json::{Value, json};

use crate::{
    actions::{Inputs, Plan, Trigger, Workflow},
    catalog::{PhotoId, Source},
    db::{CatalogMeta, WriteBatch},
    export::{self, Progress},
    presets::{self, PresetStore},
    settings::{ACTION_HOOKS, ACTIONS, Prefs},
};

use super::{Args, Error, Output, Result, Session};

pub(super) fn command(args: &[OsString], defaults: &Prefs) -> Result<Output> {
    let Some((verb, args)) = args.split_first() else {
        return Err(Error::Usage(
            "Expected action list or action run NAME.".into(),
        ));
    };
    match verb.to_str() {
        Some("list") => {
            Args::parse(args, &[])?.no_positional()?;
            Ok(json!(&defaults.get(&ACTIONS).entries).into())
        }
        Some("run") => {
            let args = Args::parse(args, &["--catalog", "--collection", "--output"])?;
            let [name] = args.positional.as_slice() else {
                return Err(Error::Usage("Expected action run NAME.".into()));
            };
            let name = name
                .to_str()
                .ok_or_else(|| Error::Usage("The Action name must be text.".into()))?;
            let action = defaults.get(&ACTIONS).find(name).ok_or_else(|| {
                Error::Usage(format!("No Action named {name:?}. Use laika action list."))
            })?;
            let mut session = Session::open(args.path("--catalog"), defaults)?;
            let source = match args.text("--collection")? {
                Some(name) => {
                    Source::Collection(session.catalog.resolve_collection(name)?.id.clone())
                }
                None => Source::All,
            };
            let include = session.catalog.matcher(&source);
            let ids = session
                .catalog
                .photos()
                .iter()
                .filter(|photo| include(photo))
                .map(|photo| photo.id)
                .collect::<Vec<_>>();
            drop(include);
            let output = args
                .path("--output")
                .map(std::path::absolute)
                .transpose()
                .map_err(|e| e.to_string())?;
            execute(&mut session, action, &source, &ids, output.as_deref())
        }
        _ => Err(Error::Usage(
            "Expected action list or action run NAME.".into(),
        )),
    }
}

pub(super) fn trigger(
    session: &mut Session,
    event: Trigger,
    source: &Source,
    ids: &[PhotoId],
    result: &mut Value,
) -> bool {
    if ids.is_empty() {
        return false;
    }
    let action = session
        .prefs
        .get(&ACTION_HOOKS)
        .get(event)
        .and_then(|id| session.prefs.get(&ACTIONS).get(id))
        .cloned();
    let Some(action) = action else { return false };
    match execute(session, &action, source, ids, None) {
        Ok(output) => {
            result["action"] = output.value;
            output.partial
        }
        Err(Error::Operation(message) | Error::Usage(message)) => {
            eprintln!("Action {}: {message}", action.name);
            result["action_error"] = json!(message);
            true
        }
    }
}

fn execute(
    session: &mut Session,
    action: &Workflow,
    source: &Source,
    ids: &[PhotoId],
    output: Option<&Path>,
) -> Result<Output> {
    let presets = PresetStore::load(&presets::presets_path());
    let exports = export::Presets::load(&export::presets_path());
    let plan = Plan::prepare(
        action,
        Inputs {
            catalog: &session.catalog,
            source,
            ids,
            prefs: &session.prefs,
            develop: &presets,
            export: &exports,
            output,
        },
    )?;
    let count = plan.count();
    eprintln!("Running {} on {count} photos…", action.name);
    let delivered = plan.deliver(Some(&session.proxies()), &Progress::default());
    let written: Vec<_> = delivered
        .written
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    for finding in delivered.warnings.iter().chain(&delivered.failures) {
        if let Some(id) = finding.photo {
            eprintln!("{} (photo {id}): {}", finding.subject, finding.reason);
        } else {
            eprintln!("{}: {}", finding.subject, finding.reason);
        }
    }
    let mut status = json!({
        "name": action.name, "photos": count, "written": written,
        "failed": delivered.failures.len(), "catalog_committed": false,
        "failures": delivered.failures.iter().map(|failure| json!({
            "photo": failure.photo, "name": failure.subject, "reason": failure.reason
        })).collect::<Vec<_>>(),
        "warnings": delivered.warnings.iter().map(|warning| json!({
            "photo": warning.photo, "name": warning.subject, "reason": warning.reason
        })).collect::<Vec<_>>(),
    });
    if !delivered.failures.is_empty() || delivered.cancelled {
        eprintln!("Action {} stopped during export.", action.name);
        return Ok(Output {
            value: status,
            partial: true,
        });
    }
    let applied = plan.apply(&mut session.catalog)?;
    if !applied.photos.is_empty() || applied.collections {
        let mut ids = applied.photos;
        ids.extend(session.relabelled.iter().copied());
        ids.sort_unstable();
        ids.dedup();
        session.db.write(&WriteBatch {
            photos: ids
                .into_iter()
                .map(|id| session.catalog.photo(id).clone())
                .collect(),
            meta: Some(CatalogMeta::of(&session.catalog)),
            ..Default::default()
        })?;
        session.relabelled.clear();
    }
    status["catalog_committed"] = json!(true);
    eprintln!("Completed {} on {count} photos.", action.name);
    Ok(status.into())
}
