use std::{ffi::OsString, path::Path};

use serde_json::json;

use crate::{
    catalog::Source,
    db::{CatalogMeta, WriteBatch},
    export::Progress,
    network::Network,
    plugins::{Job, Package},
    settings::{PLUGINS, Prefs},
};

use super::{Args, Error, Output, Result, Session};

pub(super) fn command(args: &[OsString], defaults: &Prefs, path: &Path) -> Result<Output> {
    match args {
        [verb] if verb == "list" => Ok(json!(defaults.get(&PLUGINS).entries()).into()),
        [verb, directory] if verb == "inspect" => {
            let package = Package::read(Path::new(directory))?;
            Ok(json!({
                "manifest": package.manifest,
                "reads": ["Selected photo file names", "Ratings", "Keywords"],
                "permission": package.manifest.permission.disclosure(),
            }).into())
        }
        [verb, directory, approve] if verb == "install" && approve == "--approve" => {
            let entry = Package::read(Path::new(directory))?.install(path)?;
            let mut approved = false;
            Prefs::modify_when(path, |prefs| {
                approved = prefs.edit(&PLUGINS).approve(entry.clone());
                approved
            }).map_err(|error| error.to_string())?;
            if !approved {
                return Err("The plug-in limit has been reached.".to_owned().into());
            }
            Ok(json!(entry).into())
        }
        [verb, id] if verb == "revoke" => {
            let id = text_id(id)?;
            let mut revoked = false;
            Prefs::modify_when(path, |prefs| {
                revoked = prefs.edit(&PLUGINS).revoke(id);
                revoked
            }).map_err(|error| error.to_string())?;
            if !revoked {
                return Err(format!("No plug-in with ID {id:?}.").into());
            }
            Ok(json!({"id": id, "enabled": false}).into())
        }
        [verb, rest @ ..] if verb == "run" => run(rest, defaults, path),
        _ => Err(Error::Usage(
            "Expected plugin list, inspect PACKAGE, install PACKAGE --approve, revoke ID, or run ID. Use inspect to review a package’s permissions before approval.".into(),
        )),
    }
}

fn text_id(value: &OsString) -> Result<&str> {
    value
        .to_str()
        .ok_or_else(|| Error::Usage("The plug-in ID must be text.".into()))
}

fn run(args: &[OsString], defaults: &Prefs, path: &Path) -> Result<Output> {
    let args = Args::parse(args, &["--catalog", "--collection"])?;
    let [id] = args.positional.as_slice() else {
        return Err(Error::Usage("Expected plugin run ID.".into()));
    };
    let id = text_id(id)?;
    let grant = defaults
        .get(&PLUGINS)
        .get(id)
        .cloned()
        .ok_or_else(|| format!("No plug-in with ID {id:?}. Use laika plugin list."))?;
    let mut session = Session::open(args.path("--catalog"), defaults)?;
    let source = match args.text("--collection")? {
        Some(name) => Source::Collection(session.catalog.resolve_collection(name)?.id.clone()),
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

    let job = Job::prepare(grant, &session.catalog, &ids, &session.prefs)?;
    let count = job.len();
    eprintln!("Running {id} on {count} photos…");
    let network = Network::new(defaults, false, Some(path.to_owned()));
    let run = job.run(path, &network, &session.proxies(), &Progress::default());
    let uploaded = run.uploaded;
    let outcome = if run.error.is_none() && !job.approved(&Prefs::load(path)) {
        Err("The plug-in’s approval changed while it was running.".into())
    } else {
        job.apply(run, &mut session.catalog)
    };
    let ids = match outcome {
        Ok(ids) => ids,
        Err(error) => {
            eprintln!("Plug-in {id}: {error}");
            return Ok(Output {
                value: json!({"id": id, "photos": count, "uploaded": uploaded, "changed": 0, "error": error}),
                partial: true,
            });
        }
    };
    let changed = ids.len();
    if changed != 0 {
        let mut ids = ids;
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
    }
    Ok(json!({"id": id, "photos": count, "uploaded": uploaded, "changed": changed}).into())
}
