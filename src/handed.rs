//! Photos handed to the app as bytes rather than found on a disk: in a browser page, the
//! files a visitor picks or drops (webasm/plan.md). There is no file to go back to, so each
//! is taken in as its smart preview ([`crate::smart_preview`]), which is then what it is
//! developed from: at most 2560 pixels on its long side.

// (Where there are disks to import from, only the tests take photos in this way.)
#![cfg_attr(not(target_family = "wasm"), allow(dead_code))]

use std::collections::HashSet;
use std::path::PathBuf;

use gpui_pre::Context;
use sha2::{Digest, Sha256};

use crate::app::{Laika, today};
use crate::capture_time::CaptureTime;
use crate::catalog::{Flag, Origin, Photo, PhotoId, Source};
use crate::imaging::exif::{self, Shot};
use crate::imaging::{Settings, decode};
use crate::smart_preview::{EDGE, Proxies};

/// A file handed over: its name, and what is in it.
pub struct Handed {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// A handed file read and filed: what the catalog needs to know of it.
struct Taken {
    name: String,
    origin: Origin,
    /// The original's size in pixels and in bytes, and the hash of those bytes.
    full: (u32, u32),
    size: u64,
    hash: String,
    as_shot: Option<(f32, f32)>,
    /// What its EXIF says of the shot, when it has any.
    shot: Option<Shot>,
}

/// How long the reading steps aside after each file, where it shares a thread with the
/// interface.
const BREATH: std::time::Duration = std::time::Duration::from_millis(1);

/// Read `file` and file its smart preview with `proxies`. An `Err` is a sentence for the
/// person.
fn take(file: &Handed, proxies: &Proxies) -> Result<Taken, String> {
    let hash = format!("{:x}", Sha256::digest(&file.bytes));
    // There is no folder it came from: its hash keeps two files of one name apart.
    let origin = Origin::File { path: PathBuf::from(format!("handed/{}/{}", &hash[..16], file.name)) };
    let (preview, full) = decode::decode_named(&file.name, &file.bytes, Some(EDGE))?;
    let as_shot = preview.as_shot;
    proxies.put(&origin, preview)?;
    Ok(Taken { name: file.name.clone(), origin, full, size: file.bytes.len() as u64, hash, as_shot, shot: exif::read(&file.bytes) })
}

fn photos(count: usize) -> String {
    if count == 1 { "1 photo".into() } else { format!("{count} photos") }
}

impl Laika {
    /// Take in photos handed to the app: read each, keep its smart preview, and add it to
    /// the catalog. One already in the catalog (the same bytes) is not added again.
    pub fn take_in(&mut self, files: Vec<Handed>, cx: &mut Context<Self>) {
        let Some(proxies) = Proxies::current() else { return };
        if files.is_empty() {
            return;
        }
        self.show_notice(format!("Reading {}…", photos(files.len())), cx);
        let pause = cx.background_executor().clone();
        let job = cx.background_executor().spawn(async move {
            let mut taken = Vec::with_capacity(files.len());
            for file in files {
                taken.push(take(&file, &proxies).map_err(|error| (file.name, error)));
                pause.timer(BREATH).await;
            }
            taken
        });
        cx.spawn(async move |this, cx| {
            let taken = job.await;
            this.update(cx, |this, cx| this.add_taken(taken, cx)).ok();
        })
        .detach();
    }

    fn add_taken(&mut self, taken: Vec<Result<Taken, (String, String)>>, cx: &mut Context<Self>) {
        let mut known: HashSet<String> = self.catalog.photos().iter().filter_map(|photo| photo.content_hash.clone()).collect();
        let (batch, first, day) = (self.catalog.next_batch, self.catalog.next_id(), today());
        let now = chrono::Local::now();
        let folder = now.format("%Y-%m-%d").to_string();
        let (mut added, mut here_already, mut unread) = (Vec::new(), 0, Vec::new());
        for file in taken {
            let file = match file {
                Ok(file) => file,
                Err(failed) => {
                    unread.push(failed);
                    continue;
                }
            };
            if !known.insert(file.hash.clone()) {
                here_already += 1;
                continue;
            }
            let shot = file.shot.unwrap_or_default();
            let capture_time = shot.capture_time;
            let (captured, captured_at) = CaptureTime::display_fields(capture_time);
            let lens = shot.lens_model.clone().unwrap_or_else(|| "Unknown".into());
            let mut exif = crate::ingest::exif_strings(shot.iso, shot.f_number, shot.exposure_time, shot.focal_length, lens, file.full.0, file.full.1);
            exif.camera = crate::ingest::camera_name(shot.camera_make.as_deref(), shot.camera_model.as_deref());
            exif.location = shot.gps;
            added.push(Photo {
                id: first + added.len(),
                name: file.name,
                folder: folder.clone(),
                captured,
                captured_at,
                capture_time,
                exif,
                origin: file.origin,
                settings: Settings::default(),
                before_settings: None,
                rating: 0,
                flag: Flag::Unflagged,
                label: String::new(),
                quick_collection: false,
                keywords: Vec::new(),
                title: String::new(),
                caption: String::new(),
                details: Default::default(),
                plugin_fields: Default::default(),
                clip_edit: Default::default(),
                history: vec![crate::importer::import_entry(day.clone())],
                history_cursor: 0,
                history_limit: 0,
                snapshots: Vec::new(),
                copy_of: None,
                copy_name: String::new(),
                edited_at: None,
                proof: None,
                import_batch: batch,
                file_size: Some(file.size),
                content_hash: Some(file.hash),
                as_shot: file.as_shot,
                people: Vec::new(),
                location_edit: None,
                place_suggestion: None,
                xmp: Default::default(),
            });
        }
        let ids: Vec<PhotoId> = added.iter().map(|photo| photo.id).collect();
        let mut said = Vec::new();
        if !ids.is_empty() {
            said.push(format!("Added {}", photos(ids.len())));
            self.catalog.add_photos(added);
            self.dirty.extend(ids.iter().copied());
            self.catalog.next_batch += 1;
            self.catalog_dirty = true;
            self.save_now(cx);
            self.select(ids[0], cx);
            self.set_source(Source::PreviousImport, cx);
        }
        if here_already > 0 {
            said.push(format!("{} already here", photos(here_already)));
        }
        if let Some((name, error)) = unread.first() {
            said.push(match unread.len() {
                1 => format!("Couldn't read {name}: {error}"),
                more => format!("Couldn't read {name} or {} more: {error}", more - 1),
            });
        }
        self.show_notice(said.join(". "), cx);
        cx.notify();
    }

    /// Start taking what the page is handed: files picked with [`Self::ask_for_photos`], and
    /// files dropped on the page.
    #[cfg(target_family = "wasm")]
    pub fn listen_for_handed(&mut self, cx: &mut Context<Self>) {
        use futures::StreamExt;
        let Some((picker, mut handed)) = crate::page::files() else { return };
        PICKER.with(|slot| *slot.borrow_mut() = Some(picker));
        cx.spawn(async move |this, cx| {
            while let Some(files) = handed.next().await {
                if this.update(cx, |this, cx| this.take_in(files, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Ask whoever is using the app for photos, where that is how photos come
    /// ([`crate::host::HANDS_FILES`]): the browser's file picker.
    pub fn ask_for_photos(&mut self) {
        #[cfg(target_family = "wasm")]
        PICKER.with(|slot| {
            if let Some(picker) = &*slot.borrow() {
                picker.open();
            }
        });
    }
}

#[cfg(target_family = "wasm")]
thread_local! {
    /// The page's file picker, once the app is listening.
    static PICKER: std::cell::RefCell<Option<crate::page::Picker>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A handed file is filed as its smart preview and nothing else: under a path that is
    /// no file, with the original's size and hash noted, and a picture too large for a
    /// smart preview taken down to one.
    #[test]
    fn a_handed_file_becomes_its_smart_preview() {
        let proxies = Proxies::shelved_at("/handed-test/Smart Previews");
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(3000, 1200, |x, y| image::Rgb([(x / 12) as u8, (y / 5) as u8, 90])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let file = Handed { name: "wide.png".into(), bytes: png.into_inner() };
        let taken = take(&file, &proxies).unwrap();
        assert_eq!((taken.name.as_str(), taken.full, taken.size), ("wide.png", (3000, 1200), file.bytes.len() as u64));
        assert_eq!(taken.hash.len(), 64);
        let Origin::File { path } = &taken.origin else { panic!("a handed photo is a file's") };
        assert!(path.ends_with("wide.png") && !path.exists());
        assert!(proxies.has(&taken.origin));
        let preview = proxies.load(&taken.origin, None).unwrap();
        assert_eq!((preview.width, preview.height), (EDGE, EDGE * 1200 / 3000));
        assert!(taken.shot.is_none(), "a picture that says nothing of how it was shot");
        // One that does: the camera and when, for the catalog, and the lens, for its profile.
        let shot = take(&Handed { name: "shot.jpg".into(), bytes: crate::imaging::exif::tests::shot_jpeg() }, &proxies).unwrap();
        assert_eq!(shot.shot.as_ref().and_then(|shot| shot.date_time_original.as_deref()), Some("2026:09:28 19:00:00"));
        assert_eq!(proxies.load(&shot.origin, None).unwrap().shot.map(|shot| shot.lens.clone()).as_deref(), Some("FUJINON 23mm F2"));
        assert!(proxies.discard(&shot.origin));
        // The same bytes under another name are the same photo by their hash, and what is
        // no picture says so.
        let again = take(&Handed { name: "copy.png".into(), bytes: file.bytes.clone() }, &proxies).unwrap();
        assert_eq!(again.hash, taken.hash);
        assert!(take(&Handed { name: "notes.txt".into(), bytes: b"not a picture".to_vec() }, &proxies).is_err());
        assert!(proxies.discard(&taken.origin) && proxies.discard(&again.origin));
    }
}
