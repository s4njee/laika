//! Reproducible fixtures and desktop performance checks.

use crate::settings::{MEMORY_THUMBNAILS};
use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::catalog::{Catalog, Exif, Flag, Origin};
use crate::db::Db;
use crate::imaging::Settings;

pub(crate) const PHOTO_COUNT: usize = 50_000;

/// Populate a new directory so the command cannot overwrite an existing catalog or original.
pub(crate) fn make_catalog(directory: &Path) -> Result<PathBuf, String> {
    make_sized_catalog(directory, PHOTO_COUNT)
}

fn make_sized_catalog(directory: &Path, photo_count: usize) -> Result<PathBuf, String> {
    fs::create_dir(directory).map_err(|e| format!("{}: {e}", directory.display()))?;
    let directory = directory.canonicalize().map_err(|e| e.to_string())?;
    let masters = directory.join("jpeg-sources");
    fs::create_dir(&masters).map_err(|e| e.to_string())?;
    let sources = (0..8)
        .map(|variant| {
            let path = masters.join(format!("{variant}.jpg"));
            let image = image::RgbImage::from_fn(480, 320, |x, y| {
                let tile = ((x / 32 + y / 40 + variant) % 7) as u8;
                image::Rgb([(x / 3) as u8, tile * 30 + 12, (y / 2) as u8])
            });
            image
                .save_with_format(&path, image::ImageFormat::Jpeg)
                .map_err(|e| e.to_string())?;
            Ok((
                path.clone(),
                fs::metadata(path).map_err(|e| e.to_string())?.len(),
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;

    let template = Catalog::sample().photo(0).clone();
    let mut photos = Vec::with_capacity(photo_count);
    for id in 0..photo_count {
        let group = id / 750;
        let folder = directory.join(format!(
            "Archive/{:04}/Shoot-{:02}",
            2021 + group / 12,
            group % 12 + 1
        ));
        if id % 750 == 0 {
            fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        }
        let name = format!("DSC_{id:05}.jpg");
        let path = folder.join(&name);
        let (source, bytes) = &sources[id % sources.len()];
        // Every entry has a distinct, readable original path. Links keep the fixture small.
        fs::hard_link(source, &path)
            .or_else(|_| fs::copy(source, &path).map(|_| ()))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let mut photo = template.clone();
        photo.id = id;
        photo.name = name;
        photo.folder = folder.to_string_lossy().into_owned();
        photo.captured_at = 1_609_459_200 + id as i64 * 3_600;
        photo.capture_time = crate::capture_time::CaptureTime::from_local_seconds(photo.captured_at, None);
        photo.captured = chrono::DateTime::from_timestamp(photo.captured_at, 0)
            .expect("fixture capture times are in range")
            .format("%b %-d, %Y · %H:%M")
            .to_string();
        photo.origin = Origin::File { path };
        photo.exif = Exif {
            iso: format!("ISO {}", [100, 200, 400, 800][id % 4]),
            focal: ["24 mm", "35 mm", "50 mm", "85 mm"][group % 4].into(),
            aperture: "ƒ/5.6".into(),
            shutter: "1/250 s".into(),
            lens: ["24–70mm f/2.8", "35mm f/1.8", "50mm f/1.4"][group % 3].into(),
            dimensions: "480 × 320".into(),
            camera: ["Nikon D750", "Canon EOS R", "Sony ILCE-7M3"][group % 3].into(),
            location: None,
            gps_altitude: None,
            gps_direction: None,
            video: None,
        };
        photo.settings = Settings::default();
        if id % 9 == 0 {
            photo.settings.set(crate::imaging::Param::Exposure, 0.25);
        }
        photo.as_shot = None;
        photo.file_size = Some(*bytes);
        photo.rating = (id % 6) as u8;
        photo.flag = if id % 7 == 0 {
            Flag::Picked
        } else {
            Flag::Unflagged
        };
        photo.keywords = vec![["city", "coast", "portraits", "woods"][group % 4].into()];
        photo.import_batch = group + 1;
        photo.history = vec![crate::catalog::HistoryEntry {
            key: "import".into(),
            label: "Import".into(),
            value: photo.captured.clone(),
            settings: photo.settings,
        }];
        photo.history_cursor = 0;
        photo.edited_at = (id % 9 == 0).then_some(photo.captured_at);
        photos.push(photo);
    }
    let catalog = Catalog::new(
        "50,000-photo performance catalog",
        photos,
        Vec::new(),
        photo_count.div_ceil(750) + 1,
    );
    let path = directory.join("performance.sqlite");
    let mut db = Db::open(&path)?;
    db.save_all(&catalog)?;
    db.set_meta("ui", r#"{"module":"library","view":"grid","selected":0}"#)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui_pre::{
        AppContext, Bounds, InputEvent, Modifiers, Pixels, ScrollDelta, ScrollWheelEvent,
        TestAppContext, TouchPhase, VisualTestContext, WindowBounds, WindowOptions, point, px,
        size,
    };

    use super::*;
    use crate::app::{Laika, LibraryView, Module};
    use crate::timeline::Level;

    const FRAME: Duration = Duration::from_nanos(16_666_667);

    fn budget(name: &str, elapsed: Duration, maximum: Duration) -> bool {
        println!(
            "{{\"benchmark\":\"{name}\",\"ms\":{:.3},\"limit_ms\":{:.3},\"passed\":{}}}",
            elapsed.as_secs_f64() * 1000.0,
            maximum.as_secs_f64() * 1000.0,
            elapsed <= maximum
        );
        elapsed <= maximum
    }

    fn wheel(at: gpui_pre::Point<Pixels>, x: f32, y: f32, cx: &mut VisualTestContext) {
        let event = ScrollWheelEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(x), px(y))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
        };
        cx.update(|window, cx| window.dispatch_event(event.to_platform_input(), cx));
    }

    fn p95(mut frames: Vec<Duration>) -> Duration {
        frames.sort_unstable();
        frames[(frames.len() * 95).div_ceil(100) - 1]
    }

    fn open_fixture(cx: &mut TestAppContext) -> (tempfile::TempDir, gpui_pre::Entity<Laika>, VisualTestContext, Duration) {
        let temp = tempfile::tempdir().unwrap();
        let path = make_catalog(&temp.path().join("fixture")).unwrap();
        let (app, visual, opened) = open_catalog_fixture(path, PHOTO_COUNT, cx);
        (temp, app, visual, opened)
    }

    fn open_catalog_fixture(path: PathBuf, count: usize, cx: &mut TestAppContext) -> (gpui_pre::Entity<Laika>, VisualTestContext, Duration) {
        // Run by itself, with preferences and caches isolated from the user's catalog.
        unsafe { std::env::set_var("LAIKA_CATALOG", path) };
        cx.update(crate::init);
        let began = Instant::now();
        // GPUI draws a dirty test window after each update. Opening the window directly
        // avoids draining the background disk scan and measures through that first draw.
        let window = cx
            .update(|cx| {
                let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(1440.0), px(900.0)));
                cx.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        ..Default::default()
                    },
                    |window, cx| cx.new(|cx| Laika::new(window, cx)),
                )
            })
            .unwrap();
        let opened = began.elapsed();
        let app = window.root(cx).unwrap();
        let cx = VisualTestContext::from_window(*window, cx);
        app.read_with(&cx, |app, _| {
            assert_eq!(app.catalog.photos().len(), count)
        });
        (app, cx, opened)
    }

    #[gpui_pre::test]
    #[ignore = "performance run requires an isolated process and a release build"]
    fn large_catalog_performance(cx: &mut TestAppContext) {
        let (_fixture, app, mut visual, opened) = open_fixture(cx);
        let cx = &mut visual;
        let mut passed = budget("catalog_open", opened, Duration::from_secs(3));
        cx.run_until_parked();

        let grid = cx
            .debug_bounds("grid-viewport")
            .expect("Library grid")
            .center();
        let first_frame = app.read_with(cx, |app, _| app.frame);
        // Use enough frames for the 95th percentile to reflect sustained work on shared runners.
        let mut scroll = Vec::with_capacity(96);
        for _ in 0..96 {
            let began = Instant::now();
            wheel(grid, 0.0, -180.0, cx);
            scroll.push(began.elapsed());
        }
        assert!(app.read_with(
            cx,
            |app, _| app.grid_scroll.0.borrow().base_handle.offset().y < px(-1_000.0)
        ));
        assert!(app.read_with(cx, |app, _| app.frame - first_frame >= scroll.len() as u64));
        let mut buckets = [0; 6];
        for elapsed in &scroll {
            let bucket = [4.0, 8.0, 12.0, 1000.0 / 60.0, 1000.0 / 30.0]
                .iter()
                .position(|ms| elapsed.as_secs_f64() * 1000.0 <= *ms)
                .unwrap_or(5);
            buckets[bucket] += 1;
        }
        println!(
            "{{\"benchmark\":\"grid_scroll_histogram\",\"bucket_upper_ms\":[4,8,12,16.667,33.333,null],\"counts\":{buckets:?}}}"
        );
        passed &= budget("grid_scroll_frame_p95", p95(scroll), FRAME);

        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.toggle_workspace_edge(crate::workspace::Edge::Bottom, window, cx);
            });
        });
        let strip = cx.debug_bounds("filmstrip").expect("filmstrip").center();
        let mut seeks = Vec::with_capacity(80);
        for index in 0..80 {
            let (distance, end) = if index % 2 == 0 {
                (-50_000_000.0, "filmstrip-49999")
            } else {
                (50_000_000.0, "filmstrip-0")
            };
            let began = Instant::now();
            wheel(strip, distance, 0.0, cx);
            seeks.push(began.elapsed());
            assert!(
                cx.debug_bounds(end).is_some(),
                "both ends are reachable by scrolling"
            );
        }
        assert!(
            cx.debug_bounds("filmstrip-20000").is_none(),
            "offscreen cells are virtualized"
        );
        app.read_with(cx, |app, _| {
            assert_eq!(app.selected, 0, "scrolling preserves the selection")
        });
        passed &= budget("filmstrip_seek_frame_p95", p95(seeks), FRAME);

        let filter_start = Instant::now();
        app.update(cx, |app, cx| {
            app.change_filter(cx, |filter| {
                filter.text_on = true;
                filter.text = "DSC_24".into();
            })
        });
        let filtered = filter_start.elapsed();
        app.read_with(cx, |app, _| assert_eq!(app.visible_order().len(), 1_000));
        passed &= budget("filter_change", filtered, Duration::from_millis(100));
        cx.run_until_parked();

        app.update(cx, |app, cx| {
            app.change_filter(cx, |filter| *filter = Default::default());
            app.set_module(Module::Develop, cx);
        });
        cx.run_until_parked();
        let mut switches = Vec::new();
        for id in [2, 17_001, 35_004, 49_999] {
            let began = Instant::now();
            app.update(cx, |app, cx| app.select(id, cx));
            cx.run_until_parked();
            let completed = app.read_with(cx, |app, _| {
                assert_eq!(app.preview.photo, Some(id));
                assert!(app.preview_error.is_none());
                assert!(app.loupe.image.borrow().is_some());
                app.preview.installed.expect("preview installed")
            });
            switches.push(completed.duration_since(began));
        }
        let samples_ms: Vec<_> = switches
            .iter()
            .map(|elapsed| elapsed.as_secs_f64() * 1000.0)
            .collect();
        println!("{{\"benchmark\":\"photo_switch_samples\",\"ms\":{samples_ms:?}}}");
        passed &= budget(
            "photo_switch_first_preview",
            p95(switches),
            Duration::from_millis(150),
        );

        assert!(resident_memory_budget() && passed, "one or more metrics exceeded budget");
    }

    #[gpui_pre::test]
    #[ignore = "performance run requires an isolated process and a release build"]
    fn similarity_large_catalog_performance(cx: &mut TestAppContext) {
        use crate::{catalog::Source, imaging::detect::{IMAGE_DIMENSIONS, ImageDescriptor}};

        let temp = tempfile::tempdir().unwrap();
        let path = make_catalog(&temp.path().join("similarity")).unwrap();
        let mut db = Db::open(&path).unwrap();
        for offset in (0..PHOTO_COUNT).step_by(500) {
            let records: Vec<_> = (offset..offset + 500).map(|id| {
                let salt = if id == 17_001 { 0 } else { id };
                let vector: [u8; IMAGE_DIMENSIONS] = std::array::from_fn(|i| {
                    let x = (salt as u32).wrapping_mul(0x9e37_79b9) ^ (i as u32).wrapping_mul(0xc2b2_ae35);
                    (x ^ (x >> 13)).wrapping_mul(0x85eb_ca6b).rotate_left(11) as u8
                });
                let norm = (vector.iter().map(|&v| u32::from(v).pow(2)).sum::<u32>() as f32).sqrt();
                (id, ImageDescriptor {
                    vector, norm, horizontal: salt as u64, vertical: !(salt as u64),
                    colour: [(salt % 255) as u8; 48], aspect: 1.5, detail: 30.0,
                })
            }).collect();
            db.store_similar_photos(&records).unwrap();
        }
        assert_eq!(db.indexed_similar_photos().unwrap().len(), PHOTO_COUNT);
        drop(db);
        let executor = cx.executor();
        let (app, mut cx, _) = open_catalog_fixture(path, PHOTO_COUNT, cx);
        if let Some(folder) = std::env::var_os("LAIKA_TEST_SIMILAR_MODELS") {
            app.update(&mut cx, |app, cx| {
                app.change_preferences(cx, |prefs| {
                    prefs.set(&crate::settings::MODEL_FOLDER, Some(PathBuf::from(folder)));
                });
            });
        }
        cx.run_until_parked();
        let start = Instant::now();
        app.update(&mut cx, |app, cx| app.find_similar(0, cx));
        let queued = start.elapsed();
        // Draw the first ready result as a native window would. Draining every scheduled task
        // here would run thumbnail/develop work and advance the simulated notice timers.
        while !app.read_with(&cx, |app, _| app.source == Source::Similar) {
            assert!(start.elapsed() < Duration::from_secs(30) && executor.tick(), "similarity search never published its result");
        }
        let published = start.elapsed();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let elapsed = start.elapsed();
        assert!(cx.debug_bounds("similar-results").is_some());
        app.read_with(&cx, |app, _| {
            assert_eq!(app.source, Source::Similar);
            assert_eq!(app.visible_order().first(), Some(&17_001));
            assert_eq!(app.visible_order().len(), 100);
        });
        println!("{{\"benchmark\":\"similarity_search_phases\",\"queued_ms\":{:.3},\"published_ms\":{:.3}}}",
            queued.as_secs_f64() * 1000.0, published.as_secs_f64() * 1000.0);
        assert!(budget("similarity_search_50k", elapsed, Duration::from_secs(1)));
        assert!(resident_memory_budget());
    }

    #[gpui_pre::test]
    #[ignore = "performance run requires an isolated process and a release build"]
    fn timeline_large_catalog_performance(cx: &mut TestAppContext) {
        let (_fixture, app, mut visual, _) = open_fixture(cx);
        let cx = &mut visual;
        cx.run_until_parked();
        let mut passed = true;
        app.update(cx, |app, cx| app.set_library_view(LibraryView::Timeline, cx));
        // V51. The first Days draw has already happened, so force a fresh query at
        // the same geometry. This measures sorting, calendar data and list layout.
        for level in [Level::Days, Level::Months, Level::Years] {
            let built = cx.update(|window, cx| app.update(cx, |app, cx| {
                if level == Level::Days {
                    app.catalog.invalidate_queries();
                }
                app.measure_timeline(level, window, cx)
            }));
            passed &= budget(&format!("timeline_{}_build", level.id()), built, Duration::from_millis(50));
            app.update(cx, |app, cx| {
                app.timeline_list.scroll_to(gpui_pre::ListOffset { item_ix: 0, offset_in_item: px(0.0) });
                cx.notify();
            });
            cx.run_until_parked();
            let at = cx.debug_bounds("timeline-viewport").unwrap().center();
            let first_frame = app.read_with(cx, |app, _| app.frame);
            let mut frames = Vec::new();
            for index in 0..48 {
                let began = Instant::now();
                wheel(at, 0.0, if index % 8 < 4 { -78.0 } else { 78.0 }, cx);
                frames.push(began.elapsed());
            }
            assert!(app.read_with(cx, |app, _| app.frame - first_frame >= 36));
            passed &= budget(&format!("timeline_{}_scroll_p95", level.id()), p95(frames), FRAME);

            cx.run_until_parked();
            app.read_with(cx, |app, _| {
                let visible = app.visible_timeline_thumbnails();
                let requested: Vec<_> = app.thumb_seen.iter().filter_map(|(&id, &frame)| (frame == app.frame).then_some(id)).collect();
                assert!(!requested.is_empty(), "Timeline should request thumbnails for painted rows");
                assert!(requested.iter().all(|id| visible.contains(id)), "Timeline requested a thumbnail outside the viewport");
                println!("{{\"benchmark\":\"timeline_{}_thumbnail_demand\",\"requested\":{},\"visible\":{}}}", level.id(), requested.len(), visible.len());
            });
        }

        let reopened = cx.update(|window, cx| app.update(cx, |app, cx| app.measure_timeline(Level::Days, window, cx)));
        passed &= budget("timeline_days_cached", reopened, FRAME);
        let id = 24_000;
        let (rated, moved) = app.update(cx, |app, _| {
            let order = app.visible_order();
            let before = app.catalog.photo(id).capture_time.unwrap();
            let from = format!("day-{}", before.day(false));
            let counts = |app: &Laika| app.timeline.as_ref().unwrap().header_counts(&from).unwrap();
            let unrated = counts(app).3;
            let rated = app.measure_timeline_edit(id, |photo| photo.rating = 5);
            assert_eq!(rated.1, 1);
            assert_eq!(counts(app).3, unrated - 1);
            assert!(std::rc::Rc::ptr_eq(&order, &app.visible_order()));

            let after = crate::capture_time::CaptureTime::from_local_seconds(before.local_seconds() + 38 * 86_400, None);
            let moved = app.measure_timeline_edit(id, |photo| photo.set_capture_time(after));
            assert_eq!(moved.1, 2);
            assert_eq!(app.visible_order().len(), PHOTO_COUNT);
            let row = app.timeline_item_for_photo(id).expect("corrected photo is indexed");
            assert_eq!(app.timeline.as_ref().unwrap().row_day(row), after.map(|time| time.day(false)));
            (rated.0, moved.0)
        });
        passed &= budget("timeline_rating_update", rated, FRAME);
        passed &= budget("timeline_date_update", moved, FRAME);
        assert!(resident_memory_budget() && passed, "one or more Timeline metrics exceeded budget");
    }

    #[gpui_pre::test]
    #[ignore = "performance run requires an isolated process and a release build"]
    fn map_large_catalog_performance(cx: &mut TestAppContext) {
        let (_fixture, app, mut visual, _) = open_fixture(cx);
        let cx = &mut visual;
        cx.run_until_parked();
        cx.update(|window, cx| app.update(cx, |app, cx| {
            for id in 0..PHOTO_COUNT {
                let photo = app.catalog.photo_mut(id);
                photo.exif.location = Some((35.0 + (id % 500) as f64 * 0.002, -10.0 + (id / 500) as f64 * 0.005));
            }
            app.set_library_view(LibraryView::Map, cx);
            app.show_map_filmstrip(window, cx);
        }));
        cx.run_until_parked();
        let viewport = cx.debug_bounds("map-viewport").expect("Map viewport");
        let at = viewport.center();
        let initial_frame = app.read_with(cx, |app, _| app.frame);
        let mut zoom = Vec::new();
        for i in 0..24 {
            let began = Instant::now();
            wheel(at, 0.0, if i % 12 < 6 { -42.0 } else { 42.0 }, cx);
            zoom.push(began.elapsed());
        }
        let start = point(viewport.left() + px(18.0), viewport.top() + px(18.0));
        let before_pan = app.read_with(cx, |app, _| app.map_view_center());
        let first_pan_frame = app.read_with(cx, |app, _| app.frame);
        cx.simulate_mouse_down(start, gpui_pre::MouseButton::Left, Modifiers::default());
        let mut drag = Vec::new();
        let mut end = start;
        for step in 1..=24 {
            let began = Instant::now();
            end = point(start.x + px(step as f32 * 4.0), start.y + px(step as f32 * 2.0));
            cx.simulate_mouse_move(end, Some(gpui_pre::MouseButton::Left), Modifiers::default());
            drag.push(began.elapsed());
        }
        cx.simulate_mouse_up(end, gpui_pre::MouseButton::Left, Modifiers::default());
        assert!(app.read_with(cx, |app, _| app.frame - first_pan_frame >= 20));
        assert_ne!(app.read_with(cx, |app, _| app.map_view_center()), before_pan);
        assert!(first_pan_frame > initial_frame);
        assert!(budget("map_zoom_p95", p95(zoom), FRAME));
        assert!(budget("map_pan_p95", p95(drag), FRAME));
    }

    #[gpui_pre::test]
    #[ignore = "performance run requires an isolated process and a release build"]
    fn album_canvas_performance(cx: &mut TestAppContext) {
        use crate::album::{canvas::Zoom, layout::Span};
        use crate::workspace::Edge;

        const COUNT: usize = 200;
        let temp = tempfile::tempdir().unwrap();
        let path = make_sized_catalog(&temp.path().join("album"), COUNT).unwrap();
        let mut db = Db::open(&path).unwrap();
        let mut catalog = db.load().unwrap().unwrap();
        let id = catalog.create_album("200-photo album", None, &(0..COUNT).collect::<Vec<_>>());
        let album = catalog.albums.get_mut(&id).unwrap();
        for id in (0..COUNT).step_by(19) {
            album.set_span(id, Span::new(2, 2));
            album.cell_mut(id).unwrap().caption = Some(format!("Album frame {id}"));
        }
        db.save_all(&catalog).unwrap();
        drop(db);

        let (app, mut visual, _) = open_catalog_fixture(path, COUNT, cx);
        let cx = &mut visual;
        cx.update(|window, cx| app.update(cx, |app, cx| {
            app.set_module(Module::Album, cx);
            app.toggle_workspace_sides(window, cx);
            app.toggle_workspace_edge(Edge::Bottom, window, cx);
            app.album_workspace.canvas.zoom = Zoom::Actual;
            app.prefs.set(&MEMORY_THUMBNAILS, COUNT);
        }));
        cx.run_until_parked();
        let at = cx.debug_bounds("album-canvas").expect("Album canvas").center();
        let load_frame = |cx: &mut VisualTestContext| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                cx.run_until_parked();
                if app.read_with(cx, |app, _| {
                    let visible = &app.album_workspace.canvas.visible;
                    !visible.is_empty() && visible.iter().all(|&id| app.current_thumb_image(id).is_some())
                }) {
                    break;
                }
                assert!(Instant::now() < deadline, "visible Album thumbnails finish loading");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        load_frame(cx);
        let before = app.read_with(cx, |app, _| app.album_workspace.canvas.visible.clone());
        assert!(!before.is_empty() && before.len() <= 12, "only the visible first page: {before:?}");
        let frame = app.read_with(cx, |app, _| app.frame);
        let mut times = Vec::new();
        for _ in 0..56 {
            let started = Instant::now();
            wheel(at, 0.0, -520.0, cx);
            times.push(started.elapsed());
        }
        let after = app.read_with(cx, |app, _| app.album_workspace.canvas.visible.clone());
        assert!(!after.is_empty() && after.len() <= 12, "only the visible last page: {after:?}");
        assert!(after.iter().any(|&id| id >= 160) && before.iter().all(|id| !after.contains(id)));
        assert!(app.read_with(cx, |app, _| app.frame - frame >= 50));
        let cold_max = *times.iter().max().unwrap();
        let cold_p95 = p95(times);

        // Visit every row once with normal viewport loading, then measure a second pass
        // when the photos are in the thumbnail cache and previews may still be loading.
        load_frame(cx);
        for _ in 0..8 {
            if cx.debug_bounds("album-page").unwrap().bottom() <= cx.debug_bounds("album-canvas").unwrap().bottom() { break; }
            wheel(at, 0.0, -520.0, cx);
            load_frame(cx);
        }
        for _ in 0..64 {
            if cx.debug_bounds("album-page").unwrap().top() >= cx.debug_bounds("album-canvas").unwrap().top() { break; }
            wheel(at, 0.0, 520.0, cx);
            load_frame(cx);
        }
        assert_eq!(app.read_with(cx, |app, _| app.thumbs.len()), COUNT);
        let mut times = Vec::new();
        for _ in 0..56 {
            let started = Instant::now();
            wheel(at, 0.0, -520.0, cx);
            times.push(started.elapsed());
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            cx.run_until_parked();
            if app.read_with(cx, |app, _| app.thumb_workers == 0 && app.review_idle()) { break; }
            assert!(Instant::now() < deadline, "Album preview work finishes before the fixture is deleted");
            std::thread::sleep(Duration::from_millis(2));
        }
        budget("album_scroll_cold_slowest", cold_max, FRAME);
        budget("album_scroll_cached_slowest", *times.iter().max().unwrap(), FRAME);
        assert!(budget("album_scroll_cold_p95", cold_p95, FRAME));
        assert!(budget("album_scroll_cached_p95", p95(times), FRAME));
    }

    fn resident_memory_budget() -> bool {
        let rss = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .expect("process resident size");
        assert!(rss.status.success());
        let bytes = String::from_utf8_lossy(&rss.stdout)
            .trim()
            .parse::<u64>()
            .unwrap()
            * 1024;
        println!(
            "{{\"benchmark\":\"resident_memory\",\"bytes\":{bytes},\"limit_bytes\":1500000000}}"
        );
        bytes <= 1_500_000_000
    }
}
