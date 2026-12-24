//! Headless commands. Dispatch before startup so no display server or Laika window is needed.

mod actions;
mod files;
mod preferences;
mod plugins;

use std::{
    collections::HashMap,
    ffi::OsString,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use serde_json::{Value, json};

use crate::{
    backup,
    catalog::{Catalog, PhotoId},
    db::Db,
    settings::{self, Prefs},
};

const HELP: &str = "\
Usage:
  laika export [--catalog PATH] [--collection NAME_OR_ID] --preset NAME [--video-preset ID] [--output DIR]
  laika export --preset NAME [--video-preset ID] [--output DIR] [--] FILE...
  laika import [--catalog PATH] [--copy-to DIR] [--] FILE_OR_FOLDER...
  laika backup [--catalog PATH] [--output EXISTING_DIR]
  laika action list
  laika action run NAME [--catalog PATH] [--collection NAME_OR_ID] [--output DIR]
  laika plugin list
  laika plugin inspect PACKAGE
  laika plugin install PACKAGE --approve
  laika plugin revoke ID
  laika plugin run ID [--catalog PATH] [--collection NAME_OR_ID]
  laika catalog info [--catalog PATH]
  laika settings list [--catalog PATH]
  laika settings get ID [--catalog PATH]
  laika settings set ID VALUE [--catalog PATH]

Catalog commands use --catalog, LAIKA_CATALOG, or the catalog selected for startup.
Settings set accepts JSON values and plain text for string settings.
Results are JSON on stdout. Progress and errors go to stderr.
Exit status: 0 complete, 1 operation failed (including a busy catalog or partial result),
2 invalid arguments or setting value.";

#[derive(Debug)]
enum Error {
    Usage(String),
    Operation(String),
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self::Operation(message)
    }
}

type Result<T> = std::result::Result<T, Error>;

struct Output {
    value: Value,
    partial: bool,
}

impl From<Value> for Output {
    fn from(value: Value) -> Self {
        Self {
            value,
            partial: false,
        }
    }
}

/// None means these were desktop open arguments or a maintenance flag.
pub(crate) fn entry(args: impl IntoIterator<Item = OsString>) -> Option<i32> {
    let mut args = args.into_iter();
    let first = args.next()?;
    let command = first.to_str()?;
    if command == "help" || command == "--help" || command == "-h" {
        println!("{HELP}");
        return Some(0);
    }
    if !matches!(
        command,
        "export" | "import" | "catalog" | "settings" | "backup" | "action" | "plugin"
    ) {
        return None;
    }
    let args: Vec<_> = args.collect();
    if args
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "--help" || arg == "-h")
    {
        println!("{HELP}");
        return Some(0);
    }
    Some(
        match dispatch(command, &args, &crate::prefs::default_path()) {
            Ok(output) => {
                let stdout = io::stdout().lock();
                let mut stdout = io::BufWriter::new(stdout);
                let write = serde_json::to_writer(&mut stdout, &output.value)
                    .map_err(io::Error::other)
                    .and_then(|()| writeln!(stdout))
                    .and_then(|()| stdout.flush());
                match write {
                    Ok(()) => i32::from(output.partial),
                    Err(error) => {
                        eprintln!("laika {command}: {error}");
                        1
                    }
                }
            }
            Err(Error::Usage(message)) => {
                eprintln!("laika {command}: {message}\nSee laika --help.");
                2
            }
            Err(Error::Operation(message)) => {
                eprintln!("laika {command}: {message}");
                1
            }
        },
    )
}

fn dispatch(command: &str, args: &[OsString], preferences_path: &Path) -> Result<Output> {
    let defaults = Prefs::load(preferences_path);
    crate::video::configure(&defaults);
    match command {
        "export" => files::export(
            Args::parse(args, &["--catalog", "--preset", "--collection", "--output", "--video-preset"])?,
            &defaults,
        ),
        "import" => files::import(Args::parse(args, &["--catalog", "--copy-to"])?, &defaults),
        "backup" => back_up(Args::parse(args, &["--catalog", "--output"])?, &defaults),
        "settings" => preferences::run(args, &defaults, preferences_path),
        "action" => actions::command(args, &defaults),
        "plugin" => plugins::command(args, &defaults, preferences_path),
        "catalog" => {
            let Some((subcommand, args)) = args.split_first() else {
                return Err(Error::Usage("Expected catalog info.".into()));
            };
            if subcommand != "info" {
                return Err(Error::Usage("Expected catalog info.".into()));
            }
            info(Args::parse(args, &["--catalog"])?, &defaults)
        }
        _ => unreachable!("entry recognises the command first"),
    }
}

struct Args<'a> {
    options: HashMap<&'a str, &'a OsString>,
    positional: Vec<&'a OsString>,
}

impl<'a> Args<'a> {
    fn parse(args: &'a [OsString], names: &[&str]) -> Result<Self> {
        let mut parsed = Self {
            options: HashMap::new(),
            positional: Vec::new(),
        };
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if arg == "--" {
                parsed.positional.extend(args);
                break;
            }
            if !arg.as_encoded_bytes().starts_with(b"-") {
                parsed.positional.push(arg);
                continue;
            }
            let option = arg
                .to_str()
                .filter(|option| names.contains(option))
                .ok_or_else(|| {
                    Error::Usage(format!("Unknown option {}.", arg.to_string_lossy()))
                })?;
            let value = args
                .next()
                .filter(|value| !value.is_empty() && !value.as_encoded_bytes().starts_with(b"-"))
                .ok_or_else(|| Error::Usage(format!("{option} expects a value.")))?;
            if parsed.options.insert(option, value).is_some() {
                return Err(Error::Usage(format!("{option} may be used once.")));
            }
        }
        Ok(parsed)
    }

    fn path(&self, name: &str) -> Option<&Path> {
        self.options.get(name).map(Path::new)
    }

    fn text(&self, name: &str) -> Result<Option<&str>> {
        self.options
            .get(name)
            .map(|value| {
                value
                    .to_str()
                    .ok_or_else(|| Error::Usage(format!("{name} expects text.")))
            })
            .transpose()
    }

    fn no_positional(&self) -> Result<()> {
        if let Some(arg) = self.positional.first() {
            return Err(Error::Usage(format!(
                "Unexpected argument {}.",
                arg.to_string_lossy()
            )));
        }
        Ok(())
    }
}

struct Session {
    // The database owns the lock for the full job, including while export workers finish.
    db: Db,
    path: PathBuf,
    catalog: Catalog,
    prefs: Prefs,
    relabelled: Vec<PhotoId>,
}

impl Session {
    fn open(path: Option<&Path>, defaults: &Prefs) -> Result<Self> {
        let path = path
            .map(Path::to_owned)
            .or_else(crate::app_paths::catalog_override)
            .or_else(|| defaults.launch_path().map(Path::to_owned))
            .unwrap_or_else(crate::db::default_path);
        let path = crate::catalog_transfer::package_catalog(&path).unwrap_or(path);
        let path = path
            .canonicalize()
            .map_err(|error| format!("Couldn’t open catalog {}. {error}", path.display()))?;
        let db = Db::open_existing(&path)?;
        let mut catalog = db
            .load()?
            .ok_or_else(|| format!("{} has no catalog.", path.display()))?;
        settings::CatalogSettings::initialize(&mut catalog, Some(&db), defaults);
        let prefs = catalog.settings.resolve(defaults);
        let relabelled = catalog.apply_label_names(prefs.get(&settings::LABEL_NAMES).clone());
        catalog.history_limit = prefs.value(&settings::HISTORY_LIMIT) as usize;
        Ok(Self {
            db,
            path,
            catalog,
            prefs,
            relabelled,
        })
    }

    fn proxies(&self) -> crate::smart_preview::Proxies {
        crate::smart_preview::Proxies::at(self.proxy_folder())
    }

    fn proxy_folder(&self) -> PathBuf {
        crate::smart_preview::catalog_folder(
            &self.path,
            self.prefs.get(&settings::SMART_PREVIEW_FOLDER).as_deref(),
        )
    }
}

fn info(args: Args<'_>, defaults: &Prefs) -> Result<Output> {
    args.no_positional()?;
    let Session {
        catalog, db, path, ..
    } = Session::open(args.path("--catalog"), defaults)?;
    let collections: Vec<_> = catalog.collections.iter().map(|collection| json!({
        "id": collection.id, "name": collection.name, "parent": collection.parent,
        "kind": if collection.set { "set" } else if collection.smart.is_some() { "smart" } else { "collection" },
    })).collect();
    Ok(json!({
        "path": path.display().to_string(), "name": catalog.name, "schema": db.schema_version(),
        "photos": catalog.photos().len(), "collections": collections,
    })
    .into())
}

fn back_up(args: Args<'_>, defaults: &Prefs) -> Result<Output> {
    args.no_positional()?;
    let mut session = Session::open(args.path("--catalog"), defaults)?;
    if let Some(path) = args.path("--output") {
        let path = path
            .canonicalize()
            .map_err(|error| format!("Backup folder {} is unavailable. {error}", path.display()))?;
        session.prefs.set(&settings::BACKUP_FOLDER, Some(path));
    }
    let plan = backup::Plan::from_prefs(&session.path, &session.prefs);
    let presets = crate::presets::PresetStore::load(&crate::presets::presets_path());
    let archive = settings::transfer::Archive::capture_from(
        defaults,
        &presets,
        Some(session.catalog.keyword_book.sets()),
        &settings::transfer::Group::ALL,
    );
    eprintln!("Backing up {}…", session.catalog.name);
    let store = Arc::new(Mutex::new(session.db));
    let completed = backup::perform(&store, &plan.resolved(), archive, crate::save::now_secs())?;
    if let Some(notice) = &completed.retention_notice {
        eprintln!("{notice}");
    }
    eprintln!("Backup verified.");
    Ok(Output {
        value: json!({ "path": completed.path.display().to_string(), "verified": true, "retention_notice": completed.retention_notice }),
        partial: completed.retention_notice.is_some(),
    })
}

#[cfg(test)]
mod tests;
