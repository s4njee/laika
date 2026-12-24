//! Incremental delivery of a Library collection or an Album.

mod destinations;
mod dialog;

pub(crate) use destinations::{Destination, Destinations, Login, Target, host_key, uri};
pub(crate) use destinations::{keychain_error, keychain_key};
pub(crate) use dialog::open_destination_editor;

use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering::Relaxed},
};

use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    activity::Failure,
    app::Laika,
    catalog::{Origin, Source},
    export::{self, ExportSettings, Item, Progress},
    imaging::encode::MetadataScope,
    network::Network,
    save::{Store, lock},
};

pub(crate) fn object_path(path: &str) -> Option<Vec<&str>> {
    if path.is_empty() || path.len() > 1024 {
        return None;
    }
    path.split('/')
        .map(|segment| {
            (!segment.is_empty()
                && !segment.starts_with('.')
                && segment
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')))
            .then_some(segment)
        })
        .collect()
}

#[derive(Clone)]
enum Content {
    Collection(Arc<[Item]>),
    Album(std::sync::Arc<crate::album::PublishAlbum>),
}

#[derive(Clone)]
struct SourceJob {
    collection: String,
    name: String,
    content: Content,
    store: Store,
}

impl SourceJob {
    fn from_app(app: &Laika) -> Option<Self> {
        let id = match (&app.module, &app.source) {
            (crate::app::Module::Album, _) => &app.active_album()?.collection,
            (_, Source::Collection(id)) => id,
            _ => return None,
        };
        let collection = app.catalog.collection(id)?;
        let store = app.db.as_ref()?.clone();
        if collection.set || app.sample_session.is_some() {
            return None;
        }
        let content = if app.module == crate::app::Module::Album {
            Content::Album(std::sync::Arc::new(crate::album::PublishAlbum::from_app(
                app,
            )?))
        } else {
            let matches = app.catalog.matcher(&app.source);
            let photos = app
                .catalog
                .photos()
                .iter()
                .filter(|photo| {
                    matches(photo)
                        && photo.exif.video.is_none()
                        && !photo.origin.path().is_some_and(crate::video::is_clip)
                })
                .map(Item::of)
                .collect::<Vec<_>>();
            Content::Collection(photos.into())
        };
        Some(Self {
            collection: id.clone(),
            name: collection.name.clone(),
            content,
            store,
        })
    }

    fn key(&self, dest: &Destination) -> String {
        let kind = match self.content {
            Content::Collection(_) => "collection",
            Content::Album(_) => "album",
        };
        format!(
            "publish.v1.{}.{}.{}.{kind}",
            dest.id,
            dest.target.identity(),
            hash(self.collection.as_bytes())
        )
    }

    fn state(&self, dest: &Destination) -> Result<Option<State>, String> {
        let store = lock(&self.store);
        store
            .meta(&self.key(dest))
            .map(|namespace| State::load(&store, namespace))
            .transpose()
    }

    fn reserve(&self, dest: &Destination) -> Result<State, String> {
        let key = self.key(dest);
        let prefix = self
            .name
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        let prefix = prefix
            .get(..prefix.len().min(45))
            .unwrap_or("")
            .trim_end_matches('-');
        let name = if prefix.is_empty() { "laika" } else { prefix };
        let candidate = format!("{name}-{}", Uuid::new_v4().simple());
        let store = lock(&self.store);
        State::load(&store, store.meta_or_insert(&key, &candidate)?)
    }
}

struct State {
    namespace: String,
    files: BTreeMap<String, Published>,
}

struct Published {
    inputs: String,
    sha256: String,
}

impl State {
    fn load(store: &crate::db::Db, namespace: String) -> Result<Self, String> {
        if namespace.contains('/') || object_path(&namespace).is_none() {
            return Err("The publish history contains an invalid output path.".into());
        }
        let mut files = BTreeMap::new();
        for (path, inputs, sha256) in store.publish_outputs(&namespace)? {
            if object_path(&path).is_none() {
                return Err("The publish history contains an invalid output path.".into());
            }
            files.insert(path, Published { inputs, sha256 });
        }
        Ok(Self { namespace, files })
    }
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn photo_key(item: &Item) -> String {
    format!("photo-{}.jpg", item.photo.expect("collection photo"))
}

fn photo_inputs(item: &Item) -> String {
    let source = match &item.origin {
        Origin::Sample(id) => serde_json::json!(["sample", id]),
        origin => {
            let path = origin.path().expect("file-backed origin");
            let stamp = fs::metadata(path).ok().map(|meta| {
                (
                    meta.dev(),
                    meta.ino(),
                    meta.len(),
                    meta.mtime(),
                    meta.mtime_nsec(),
                    meta.ctime(),
                    meta.ctime_nsec(),
                )
            });
            serde_json::json!([path.as_os_str().as_encoded_bytes(), stamp])
        }
    };
    hash(
        serde_json::json!([
            1,
            env!("CARGO_PKG_VERSION"),
            source,
            crate::db::settings_to_json(&item.settings),
            item.white,
        ])
        .to_string()
        .as_bytes(),
    )
}

#[derive(Default)]
struct Changes {
    new: usize,
    modified: usize,
    unchanged: usize,
    names: Vec<String>,
    namespace: Option<String>,
}

fn compare(job: &SourceJob, dest: &Destination) -> Result<Changes, String> {
    let mut changes = Changes::default();
    let state = job.state(dest)?;
    changes.namespace = state.as_ref().map(|state| state.namespace.clone());
    if let Content::Collection(items) = &job.content {
        for item in items.iter() {
            let path = photo_key(item);
            match state.as_ref().and_then(|state| state.files.get(&path)) {
                Some(entry) if entry.inputs == photo_inputs(item) => {
                    changes.unchanged += 1;
                    continue;
                }
                Some(_) => {
                    changes.modified += 1;
                    if changes.names.len() < 6 {
                        changes.names.push(item.name.clone());
                    }
                }
                None => changes.new += 1,
            }
        }
    }
    Ok(changes)
}

#[derive(Default)]
struct Report {
    sent: usize,
    unchanged: usize,
    failures: Vec<Failure>,
    folder: Option<PathBuf>,
}

struct Delivery<'a> {
    job: &'a SourceJob,
    dest: &'a Destination,
    network: &'a Network,
    progress: &'a Progress,
    login: Option<Login>,
    state: State,
}

impl Delivery<'_> {
    fn same(&self, name: &str, inputs: &str) -> bool {
        self.state.files.get(name).is_some_and(|entry| {
            entry.inputs == inputs
                && match &self.dest.target {
                    Target::Folder { folder } => {
                        let path = folder.join(&self.state.namespace).join(name);
                        fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file())
                            && fs::read(path).is_ok_and(|bytes| hash(&bytes) == entry.sha256)
                    }
                    _ => true,
                }
        })
    }

    fn send(&mut self, name: &str, bytes: &[u8], inputs: String) -> Result<(), String> {
        if self.progress.cancelled() {
            return Err("Publish cancelled.".into());
        }
        let digest = hash(bytes);
        let relative = format!("{}/{name}", self.state.namespace);
        match &self.dest.target {
            Target::Folder { folder } => {
                put_file(
                    folder,
                    &relative,
                    bytes,
                    self.state.files.contains_key(name),
                )
                .map_err(|error| error.to_string())?;
            }
            _ => {
                if !self.network.can_publish(self.dest) {
                    return Err(
                        "Network publishing is paused or this destination needs approval.".into(),
                    );
                }
                self.network
                    .upload(
                        self.dest,
                        &relative,
                        bytes,
                        self.login.as_ref().ok_or_else(keychain_error)?,
                        &self.progress.cancel,
                    )
                    .map_err(|error| error.to_string())?;
            }
        }
        // A later error must not make the next run resend objects that already arrived.
        lock(&self.job.store).record_publish(&self.state.namespace, name, &inputs, &digest)?;
        self.state.files.insert(
            name.into(),
            Published {
                inputs,
                sha256: digest,
            },
        );
        Ok(())
    }
}

fn put_file(root: &Path, relative: &str, bytes: &[u8], owned: bool) -> io::Result<()> {
    let mut segments =
        object_path(relative).ok_or_else(|| io::Error::other("Invalid publish filename."))?;
    let name = segments.pop().expect("at least one part");
    let mut folder = fs::canonicalize(root)?;
    if folder != root {
        return Err(io::Error::other("The approved publish folder has moved."));
    }
    for segment in segments {
        folder.push(segment);
        match fs::create_dir(&folder) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        if !fs::symlink_metadata(&folder)?.is_dir() {
            return Err(io::Error::other(
                "A publish folder is blocked by an existing item.",
            ));
        }
    }
    let path = folder.join(name);
    if let Ok(meta) = fs::symlink_metadata(&path) {
        if !meta.is_file() {
            return Err(io::Error::other(
                "A publish filename is blocked by an existing item.",
            ));
        }
        if !owned {
            return if fs::read(&path)? == bytes {
                Ok(())
            } else {
                Err(io::Error::other(
                    "A file with this name already exists at the destination.",
                ))
            };
        }
    }
    let mut stage = tempfile::NamedTempFile::new_in(&folder)?;
    stage.write_all(bytes)?;
    stage.as_file().sync_all()?;
    if owned {
        stage.persist(path)
    } else {
        stage.persist_noclobber(path)
    }
    .map_err(|error| error.error)?;
    Ok(())
}

fn run(
    job: &SourceJob,
    dest: &Destination,
    network: &Network,
    cache: &Path,
    login: Option<Login>,
    progress: &Progress,
) -> Result<Report, Vec<Failure>> {
    let error = |reason: String| {
        vec![Failure {
            photo: None,
            subject: job.name.clone(),
            path: None,
            reason,
        }]
    };
    if !dest.target.valid() || !network.can_publish(dest) {
        return Err(error(
            "Publishing to this destination is paused or needs approval.".into(),
        ));
    }
    let mut state = job.reserve(dest).map_err(error)?;
    let work = cache.join(&state.namespace);
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&work)
        .map_err(|e| error(e.to_string()))?;
    let guard = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(work.join("publish.lock"))
        .map_err(|e| error(e.to_string()))?;
    guard
        .try_lock()
        .map_err(|_| error("This source is already publishing to the destination.".into()))?;
    if let Some(latest) = job.state(dest).map_err(error)? {
        state = latest;
    }
    let folder = match &dest.target {
        Target::Folder { folder } => Some(folder.join(&state.namespace)),
        _ => None,
    };
    let mut delivery = Delivery {
        job,
        dest,
        network,
        progress,
        login,
        state,
    };
    let mut report = Report {
        folder,
        ..Default::default()
    };
    match &job.content {
        Content::Collection(items) => {
            let settings = ExportSettings {
                metadata: MetadataScope::None,
                ..Default::default()
            };
            progress.total.store(items.len(), Relaxed);
            for item in items.iter() {
                if progress.cancelled() || !network.can_publish(dest) {
                    break;
                }
                let name = photo_key(item);
                let inputs = photo_inputs(item);
                if delivery.same(&name, &inputs) {
                    report.unchanged += 1;
                } else {
                    let send = export::produce(item, &settings, &progress.cancel)
                        .and_then(|bytes| delivery.send(&name, &bytes, inputs));
                    match send {
                        Ok(()) => report.sent += 1,
                        Err(reason) if !progress.cancelled() => report.failures.push(Failure {
                            photo: item.photo,
                            subject: item.name.clone(),
                            path: item.origin.path().map(Path::to_owned),
                            reason,
                        }),
                        Err(_) => break,
                    }
                }
                progress.done.fetch_add(1, Relaxed);
            }
        }
        Content::Album(album) => {
            let prepared = album.prepare(work.join("album"), progress)?;
            let Some((folder, files)) = prepared else {
                return Ok(report);
            };
            progress.total.store(files.len(), Relaxed);
            progress.done.store(0, Relaxed);
            // Preparation puts index.html last. Leave the existing page in place if an asset fails.
            for name in files {
                if progress.cancelled() || !network.can_publish(dest) {
                    break;
                }
                let result = (|| {
                    let bytes = fs::read(folder.join(&name)).map_err(|e| e.to_string())?;
                    let inputs = hash(&bytes);
                    if delivery.same(&name, &inputs) {
                        report.unchanged += 1;
                    } else {
                        delivery.send(&name, &bytes, inputs)?;
                        report.sent += 1;
                    }
                    Ok::<_, String>(())
                })();
                progress.done.fetch_add(1, Relaxed);
                if let Err(reason) = result {
                    if !progress.cancelled() {
                        report.failures.push(Failure {
                            photo: None,
                            subject: name,
                            path: None,
                            reason,
                        });
                    }
                    break;
                }
            }
        }
    }
    if !progress.cancelled() && !network.can_publish(dest) {
        report.failures.extend(error(
            "Network publishing was paused or permission changed.".into(),
        ));
    }
    drop(guard);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog::Catalog, settings::Prefs};

    #[test]
    fn one_develop_edit_marks_and_republishes_only_one_photo() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("delivery");
        fs::create_dir(&root).unwrap();
        let dest = Destination {
            id: Uuid::new_v4(),
            name: "Delivery".into(),
            target: Target::Folder {
                folder: root.canonicalize().unwrap(),
            },
            approval: None,
            last_used: None,
        };
        let db_path = temp.path().join("catalog.laika");
        let store = Arc::new(std::sync::Mutex::new(
            crate::db::Db::open(&db_path).unwrap(),
        ));
        let sample = Catalog::sample();
        let photos = (0..2)
            .map(|index| {
                let source = temp.path().join(format!("photo-{index}.png"));
                image::RgbImage::from_pixel(72, 48, image::Rgb([56, 93, 124]))
                    .save(&source)
                    .unwrap();
                let mut photo = sample.photos()[index].clone();
                photo.origin = Origin::File { path: source };
                photo.settings = Default::default();
                Item::of(&photo)
            })
            .collect::<Vec<_>>();
        let paths = photos.iter().map(photo_key).collect::<Vec<_>>();
        let mut job = SourceJob {
            collection: "collection".into(),
            name: "Test collection".into(),
            content: Content::Collection(photos.into()),
            store,
        };
        let mut prefs = Prefs::default();
        prefs.set(&crate::settings::WORK_OFFLINE, true);
        let network = Network::new(&prefs, false, None);
        let cache = temp.path().join("cache");
        assert_eq!(compare(&job, &dest).unwrap().new, 2);
        let first = run(&job, &dest, &network, &cache, None, &Progress::default()).unwrap();
        assert_eq!(
            (first.sent, first.unchanged, first.failures.len()),
            (2, 0, 0)
        );
        let output = first.folder.unwrap();
        let unchanged = output.join(&paths[1]);
        let unchanged_stamp = fs::metadata(&unchanged).unwrap().ino();
        let before = fs::read(output.join(&paths[0])).unwrap();
        let Content::Collection(items) = &mut job.content else {
            unreachable!()
        };
        Arc::make_mut(items)[0]
            .settings
            .set(crate::imaging::Param::Exposure, 1.0);

        let changed = compare(&job, &dest).unwrap();
        assert_eq!(
            (changed.new, changed.modified, changed.unchanged),
            (0, 1, 1)
        );
        let second = run(&job, &dest, &network, &cache, None, &Progress::default()).unwrap();
        assert_eq!(
            (second.sent, second.unchanged, second.failures.len()),
            (1, 1, 0)
        );
        assert_ne!(before, fs::read(output.join(&paths[0])).unwrap());
        assert_eq!(fs::metadata(unchanged).unwrap().ino(), unchanged_stamp);

        drop(job.store);
        job.store = Arc::new(std::sync::Mutex::new(
            crate::db::Db::open(&db_path).unwrap(),
        ));
        let third = run(&job, &dest, &network, &cache, None, &Progress::default()).unwrap();
        assert_eq!((third.sent, third.unchanged), (0, 2));
    }

    #[test]
    fn local_delivery_protects_untracked_files_and_retries_unchanged_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        put_file(&root, "collection/photo-1.jpg", b"first", false).unwrap();
        assert!(put_file(&root, "collection/photo-1.jpg", b"other", false).is_err());
        put_file(&root, "collection/photo-1.jpg", b"first", false).unwrap();
        assert_eq!(
            fs::read(root.join("collection/photo-1.jpg")).unwrap(),
            b"first"
        );
        put_file(&root, "collection/photo-1.jpg", b"new edit", true).unwrap();
        assert_eq!(
            fs::read(root.join("collection/photo-1.jpg")).unwrap(),
            b"new edit"
        );
        assert!(put_file(&root, "../outside.jpg", b"invalid", false).is_err());
    }
}
