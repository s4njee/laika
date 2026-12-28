//! Headless tests that drive the whole app in a GPUI test window: the flows that hang off
//! right-click menus, which need a real pointer to try by hand.
//!
//! The menu walkthrough owns `LAIKA_CATALOG` because the environment is shared by every
//! test thread. Focused tests inject a catalog directly. These windows share the current
//! Smart Previews directory, so open them one at a time.

use gpui_pre::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};

use crate::app::{Module, Laika};
use crate::settings::{METADATA_PRESETS, STACK_RAW_JPEG, UI_SCALE};
use crate::history::MenuTarget;
use crate::imaging::Param;
use crate::color_grading::GradingView;
use crate::color_mixer::MixerView;
use crate::imaging::grading::{Part, Zone};
use crate::imaging::curve::{Channel, CurveLut, PointCurve};
use crate::imaging::mixer::{Band, Mix};
use crate::target::TargetTool;
use crate::tone_curve::{CurveView, PANEL};
use crate::presets::{FAVOURITES, USER_FOLDER};

static CATALOG_WINDOW: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn tether_session_imports_numbered_captures_and_can_hold_a_frame(cx: &mut TestAppContext) {
    use std::{fs, path::Path, sync::{Arc, Mutex}, time::Duration};
    use crate::{
        catalog::Catalog, db::Db, imaging::Settings, presets::DevelopPreset,
        settings::TETHER_SESSION, sync_settings::Group, tether::{Capture, Options},
    };

    let _guard = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("Studio");
    fs::create_dir(&inbox).unwrap();
    let inbox = inbox.canonicalize().unwrap();
    let copies = inbox.join("Captures");
    fs::create_dir(&copies).unwrap();
    fs::write(copies.join("Setup-0007.png"), b"earlier delivery").unwrap();
    let path = root.path().join("Tether.laika");
    let catalog = Catalog::new("Shoot", Catalog::sample().photos()[..1].to_vec(), Vec::new(), 1);
    let (mut db, _) = Db::create(&path, "Shoot").unwrap();
    db.save_all(&catalog).unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(Catalog::sample(), path.clone(), window, cx)
    });
    app.update(main, |app, cx| {
        app.replace_catalog(Arc::new(Mutex::new(db)), catalog, path, cx);
        let recipe = Settings::default().with(&[(Param::Exposure, 0.75)]);
        let preset = app.presets.add(DevelopPreset::capture("Studio look", USER_FOLDER, &recipe, None, &[Group::Tone]));
        app.change_catalog_preferences(cx, |prefs| prefs.set(&TETHER_SESSION, Some(Options {
            capture: Capture { folder: inbox.clone(), prefix: Some("Setup".into()), develop: Some(preset) },
            follow: true,
        })));
        app.edit_folder_watches(cx, |settings| settings.paused = true);
    });
    main.update(|window, cx| window.focus(&app.read(cx).focus.clone(), cx));
    settle(main);
    main.dispatch_action(crate::shortcuts::OpenTether);
    settle(main);
    let choose = main.debug_bounds("tether-folder").unwrap().center();
    main.simulate_click(choose, Modifiers::default());
    settle(main);
    main.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files);
        Some(vec![inbox.clone()])
    });
    settle(main);
    let start = main.debug_bounds("tether-start").unwrap().center();
    main.simulate_click(start, Modifiers::default());
    settle(main);
    let handle = app.read_with(main, |app, _| app.tether_window().expect("capture Loupe"));
    let mut loupe = VisualTestContext::from_window(*handle, main);
    let tick = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_millis(750));
        settle(cx);
    };
    let write = |path: &Path, seed| {
        image::RgbImage::from_pixel(64, 40, image::Rgb([seed, 100, 150])).save(path).unwrap();
    };
    let displayed = |cx: &mut VisualTestContext| handle.update(cx, |viewer, _, _| {
        viewer.displayed().map(|(name, ready)| (name.to_owned(), ready))
    }).unwrap();
    let first = inbox.join("IMG-0042.png");
    let second = inbox.join("IMG-0001.png");
    write(&first, 40);
    for _ in 0..3 { tick(&mut loupe); }
    assert_eq!(displayed(&mut loupe), Some(("Setup-0008.png".into(), true)));
    let follow = loupe.debug_bounds("tether-follow").unwrap().center();
    loupe.simulate_click(follow, Modifiers::default());
    settle(&mut loupe);
    write(&second, 75);
    for _ in 0..3 { tick(&mut loupe); }
    assert_eq!(displayed(&mut loupe), Some(("Setup-0008.png".into(), true)));
    assert_eq!(app.read_with(main, |app, _| app.catalog.photos().len()), 3);
    let follow = loupe.debug_bounds("tether-follow").unwrap().center();
    loupe.simulate_click(follow, Modifiers::default());
    settle(&mut loupe);
    assert_eq!(displayed(&mut loupe), Some(("Setup-0009.png".into(), true)));
    app.read_with(main, |app, _| {
        for (photo, number) in app.catalog.photos()[1..].iter().zip([8, 9]) {
            assert_eq!(photo.origin.path(), Some(copies.join(format!("Setup-{number:04}.png")).as_path()));
            assert_eq!(photo.settings.get(Param::Exposure), 0.75);
        }
    });
    assert_eq!(fs::read(&first).unwrap(), fs::read(copies.join("Setup-0008.png")).unwrap());
    assert_eq!(fs::read(&second).unwrap(), fs::read(copies.join("Setup-0009.png")).unwrap());
    let stop = loupe.debug_bounds("tether-stop").unwrap().center();
    loupe.simulate_click(stop, Modifiers::default());
    settle(main);
    assert!(app.read_with(main, |app, _| app.tether_window().is_none()));
    write(&inbox.join("after-session.png"), 100);
    for _ in 0..3 { tick(main); }
    app.update(main, |app, cx| {
        assert_eq!(app.catalog.photos().len(), 3);
        assert!(app.folder_watch_settings().paused);
        app.flush_blocking().unwrap();
        let reopened = crate::save::lock(app.db.as_ref().unwrap()).load().unwrap().unwrap();
        let saved = reopened.settings.override_value(&TETHER_SESSION).flatten().unwrap();
        assert_eq!(saved.capture.folder, inbox);
        assert_eq!(saved.capture.prefix.as_deref(), Some("Setup"));
        assert!(saved.follow);
    });
    assert_eq!(fs::read(copies.join("Setup-0007.png")).unwrap(), b"earlier delivery");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn publish_collection_command_delivers_a_local_jpeg(cx: &mut TestAppContext) {
    use crate::{
        catalog::{Catalog, Origin, Source},
        publish::{Destination, Destinations, Target},
        settings::{PUBLISH_DESTINATIONS, WORK_OFFLINE},
    };

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("scene.png");
    image::RgbImage::from_pixel(64, 48, image::Rgb([75, 114, 190])).save(&file).unwrap();
    let mut photo = Catalog::sample().photos()[0].clone();
    photo.origin = Origin::File { path: file };
    photo.settings = Default::default();
    let photo_id = photo.id;
    let mut catalog = Catalog::new("Publish test", vec![photo], Vec::new(), 1);
    let collection = catalog.create_collection("Delivery", None, false, None);
    catalog.add_to_collection(&collection, &[photo_id]);
    let destination = temp.path().join("output");
    std::fs::create_dir(&destination).unwrap();
    let folder = destination.canonicalize().unwrap();
    let db_path = temp.path().join("catalog.laika");
    let db = crate::db::Db::open(&db_path).unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, db_path, window, cx);
        app.db = Some(std::sync::Arc::new(std::sync::Mutex::new(db)));
        app.prefs.set(&PUBLISH_DESTINATIONS, Destinations { destinations: vec![Destination {
            id: uuid::Uuid::new_v4(),
            name: "Test folder".into(),
            target: Target::Folder { folder },
            approval: None,
            last_used: None,
        }] });
        app.prefs.set(&WORK_OFFLINE, true);
        app.apply_network_preferences(cx);
        app.set_module(Module::Library, cx);
        app.set_source(Source::Collection(collection), cx);
        window.focus(&app.focus, cx);
        app
    });
    settle(main);
    main.dispatch_action(crate::shortcuts::PublishSource);
    settle(main);
    assert!(app.read_with(main, |app, _| app.publish_dialog.is_some()));
    let publish = main.debug_bounds("publish-now").expect("Publish button");
    main.simulate_click(publish.center(), Modifiers::default());
    settle(main);
    assert!(app.read_with(main, |app, _| app.publish_dialog.is_none() && app.publish_progress.is_none()));
    let output = std::fs::read_dir(destination).unwrap().next().unwrap().unwrap().path();
    assert_eq!(image::image_dimensions(output.join(format!("photo-{photo_id}.jpg"))).unwrap(), (64, 48));
}

#[cfg(not(target_family = "wasm"))]
#[gpui::test]
fn slideshow_plays_filtered_stills_in_order_and_loops_after_a_pause(cx: &mut TestAppContext) {
    use std::time::Duration;

    use crate::{
        app::Sort,
        catalog::{Catalog, Origin, Source},
        filter::{LibraryFilter, TextField},
        settings::{SLIDESHOW_CAPTION, SLIDESHOW_DURATION, SLIDESHOW_LOOP},
    };

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let names = ["03-show.png", "other.png", "02-show.png", "01-show.png", "00-show.mp4", "00-show.png"];
    let sample = Catalog::sample();
    let photos = names.into_iter().enumerate().map(|(id, name)| {
        let path = dir.path().join(name);
        if !matches!(name, "02-show.png" | "00-show.mp4") {
            image::RgbImage::from_pixel(48, 32, image::Rgb([80, 134, 183])).save(&path).unwrap();
        }
        let mut photo = sample.photos()[0].clone();
        photo.id = id;
        photo.name = name.into();
        photo.origin = Origin::File { path };
        photo.settings = Default::default();
        photo
    }).collect();
    let mut catalog = Catalog::new("Slideshow test", photos, Vec::new(), 1);
    let collection = catalog.create_collection("Slideshow", None, false, None);
    catalog.add_to_collection(&collection, &[0, 1, 2, 3, 4]);
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("catalog.sqlite"), window, cx);
        app.set_module(Module::Library, cx);
        app.sort = Sort::FileName;
        app.set_source(Source::Collection(collection), cx);
        app.set_filter(LibraryFilter {
            text_on: true,
            text: "show".into(),
            field: TextField::Filename,
            ..Default::default()
        }, cx);
        app.prefs.set(&SLIDESHOW_DURATION, 1);
        app.prefs.set(&SLIDESHOW_CAPTION, "filename".into());
        app.prefs.set(&SLIDESHOW_LOOP, true);
        window.focus(&app.focus, cx);
        app
    });
    settle(main);
    main.simulate_keystrokes("secondary-shift-p");
    settle(main);
    let play = main.debug_bounds("slideshow-play").expect("Play Slideshow button");
    main.simulate_click(play.center(), Modifiers::default());
    settle(main);
    let handle = app.read_with(main, |app, _| {
        assert!(app.slideshow_dialog.is_none());
        assert_eq!(app.prefs.get(&SLIDESHOW_CAPTION), "filename");
        assert!(app.prefs.value(&SLIDESHOW_LOOP));
        app.slideshow_window.expect("playback window")
    });
    let player = &mut VisualTestContext::from_window(*handle, main);
    assert!(player.update(|window, _| window.is_fullscreen()));
    let displayed = |cx: &mut VisualTestContext| {
        handle.update(cx, |player, _, _| {
            let (name, ready) = player.displayed_slide().expect("a displayed slide");
            (name.to_owned(), ready)
        }).unwrap()
    };
    settle(player);
    assert_eq!(displayed(player), ("01-show.png".into(), true));
    player.executor().advance_clock(Duration::from_millis(500));
    player.simulate_keystrokes("space");
    player.executor().advance_clock(Duration::from_secs(2));
    settle(player);
    assert_eq!(displayed(player), ("01-show.png".into(), true));
    player.simulate_keystrokes("space");
    player.executor().advance_clock(Duration::from_millis(510));
    settle(player);
    assert_eq!(displayed(player), ("02-show.png".into(), false));
    player.simulate_keystrokes("right");
    settle(player);
    assert_eq!(displayed(player), ("03-show.png".into(), true));
    player.executor().advance_clock(Duration::from_secs(1));
    settle(player);
    assert_eq!(displayed(player), ("01-show.png".into(), true));
    player.simulate_keystrokes("escape");
    main.run_until_parked();
    assert!(handle.update(main, |_, _, _| ()).is_err());
}

/// A photo's eight values for one of the mixer's sets, Red to Magenta.
fn mixes_of(app: &Laika, mix: Mix) -> [f32; 8] {
    Band::ALL.map(|band| app.photo().settings.get(Param::Mix(mix, band)))
}

/// A photo's hue, saturation and luminance for one of the grade's zones.
fn grade_of(app: &Laika, zone: Zone) -> [f32; 3] {
    Part::ALL.map(|part| app.photo().settings.get(Param::Grade(zone, part)))
}

/// `debug_bounds` wants a static name; test names are few, so leaking them is fine.
fn name(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
}

/// Right-click the element with this test selector.
fn right_click(selector: String, cx: &mut VisualTestContext) {
    settle(cx);
    let bounds = cx.debug_bounds(name(selector.clone())).unwrap_or_else(|| panic!("no element {selector}"));
    cx.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(bounds.center(), MouseButton::Right, Modifiers::default());
    settle(cx);
}

/// Click the open context menu's item `index` in pane `depth`.
fn choose(depth: usize, index: usize, cx: &mut VisualTestContext) {
    settle(cx);
    let selector = format!("menu-item-{depth}-{index}");
    let bounds = cx.debug_bounds(name(selector.clone())).unwrap_or_else(|| panic!("no menu item {selector}"));
    cx.simulate_click(bounds.center(), Modifiers::default());
    settle(cx);
}

/// The Presets panel row showing the preset called `preset`, by its place in the list.
fn preset_row(app: &Entity<Laika>, preset: &str, folder: &str, cx: &mut VisualTestContext) -> String {
    let index = app.read_with(cx, |app, _| {
        let mut index = 0;
        for f in app.presets.folders() {
            if app.presets.collapsed.contains(&f.name) {
                continue;
            }
            for p in f.presets {
                if p.name == preset && f.name == folder {
                    return Some(index);
                }
                index += 1;
            }
        }
        None
    });
    format!("preset-row-{}", index.unwrap_or_else(|| panic!("{preset} isn't listed under {folder}")))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn quick_develop_and_export(app: &Entity<Laika>, cx: &mut VisualTestContext, dir: &std::path::Path) {
    let click = |selector, cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    let header = "workspace-develop_right-quick";
    assert!(cx.debug_bounds(header).unwrap().origin.y
        < cx.debug_bounds("workspace-develop_right-histogram").unwrap().origin.y);
    let (original, workspace) = app.update(cx, |app, cx| {
        let workspace = app.workspace_to_json();
        assert_eq!(workspace["quick_open"], true);
        app.toggle_adjustment(crate::workspace::Section::Basic, cx);
        (app.photo().clone(), workspace)
    });
    for _ in 0..3 {
        settle(cx);
    }
    for selector in ["quick-preset-warm-preview", "quick-preset-matte-preview", "quick-preset-bwhc-preview"] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector} shows the current photo");
    }

    click("quick-crop", cx);
    assert!(cx.debug_bounds("crop-tool").is_some());
    cx.simulate_keystrokes("escape");
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.crop_tool.is_none()));

    let (tone, temp, tint) = app.read_with(cx, |app, _| {
        let prepared = app.preview.prepared.as_ref().unwrap();
        let white = prepared.source.as_shot.unwrap_or(original.white());
        let (temp, tint) = crate::imaging::white::auto(prepared, &original.settings, white).unwrap();
        (crate::imaging::auto_tone(prepared, &original.settings), temp, tint)
    });
    click("quick-auto", cx);
    app.read_with(cx, |app, _| {
        let photo = app.photo();
        assert_ne!(photo.settings, original.settings);
        assert_eq!(photo.settings.with(&[(Param::Temp, original.settings.get(Param::Temp)),
            (Param::Tint, original.settings.get(Param::Tint))]), tone);
        assert_eq!((photo.settings.get(Param::Temp), photo.settings.get(Param::Tint)), (temp, tint));
        assert_eq!(photo.history.len(), original.history.len() + 1);
        assert_eq!(photo.history[0].label, "Auto tone and white balance");
    });
    app.update(cx, |app, cx| app.undo(cx));
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.photo().settings), original.settings);

    click("quick-preset-warm", cx);
    let amount = cx.debug_bounds("quick-amount").expect("Amount for the applied preset");
    cx.simulate_click(point(amount.origin.x + amount.size.width / 4.0, amount.center().y), Modifiers::default());
    settle(cx);
    let after_preset = app.read_with(cx, |app, cx| {
        let applied = app.applied_preset().unwrap();
        assert_eq!(applied.preset.id, "warm");
        assert!((0.0..1.0).contains(&applied.amount));
        assert_eq!(app.preset_amount.read(cx).value(), (applied.amount * 100.0).round() as f64);
        assert_eq!(app.photo().history.len(), original.history.len() + 1);
        assert_eq!(app.photo().settings, applied.preset.apply_amount(&original.settings, original.as_shot, applied.amount));
        app.photo().settings
    });

    let light = cx.debug_bounds("quick-exposure").unwrap();
    cx.simulate_click(point(light.origin.x + light.size.width * 0.68, light.center().y), Modifiers::default());
    settle(cx);
    app.read_with(cx, |app, cx| {
        let exposure = app.photo().settings.get(Param::Exposure);
        assert!(exposure > after_preset.get(Param::Exposure));
        let detailed = &app.sliders.iter().find(|(p, _)| *p == Param::Exposure).unwrap().1;
        assert!((detailed.read(cx).value() - exposure as f64).abs() < 1e-5);
        assert_eq!(app.photo().history[0].label, "Exposure");
        assert!(!app.basic_open && app.open_panels.is_empty());
    });

    click("quick-export", cx);
    assert!(app.read_with(cx, |app, _| app.export_dialog.is_some()));
    click("export-choose-folder", cx);
    assert!(cx.did_prompt_for_paths());
    let out = dir.join("quick-export");
    std::fs::create_dir_all(&out).unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![out.clone()]));
    settle(cx);
    click("export-confirm", cx);
    for _ in 0..200 {
        cx.executor().advance_clock(std::time::Duration::from_millis(200));
        cx.run_until_parked();
        if app.read_with(cx, |app, _| app.export_run.is_none()) {
            break;
        }
    }
    let files: Vec<_> = std::fs::read_dir(out.join("Web 2048")).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(files.len(), 1);
    assert!(image::open(&files[0]).is_ok());
    std::fs::remove_file(crate::export::presets_path()).unwrap();

    click(header, cx);
    assert!(cx.debug_bounds("quick-auto").is_none());
    cx.update(|window, cx| app.update(cx, |app, cx| {
        app.flush_blocking().unwrap();
        let saved = crate::save::lock(app.db.as_ref().unwrap()).load_ui().unwrap();
        assert_eq!(saved["workspace"]["quick_open"], false);
        app.restore_workspace(&workspace);
        assert!(app.quick.open);
        app.restore_workspace(&saved["workspace"]);
        assert!(!app.quick.open);
        app.basic_open = true;
        app.edit(cx, |photo| *photo = original);
        app.undo_log = Default::default();
        window.focus(&app.focus, cx);
    }));
    settle(cx);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_validation_appears_once_in_activity(cx: &mut TestAppContext) {
    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preferences.json");
    std::fs::write(&path, r#"{"ui_scale":999,"gpu":false}"#).unwrap();
    let (prefs, issues) = crate::settings::Prefs::load_for_app(&path);
    assert_eq!(prefs.value(&UI_SCALE), 100.0);
    assert!(!prefs.value(&crate::settings::GPU));

    cx.update(crate::init);
    let (app, cx) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(crate::catalog::Catalog::sample(), dir.path().join("catalog.sqlite"), window, cx)
    });
    let job = app.update(cx, |app, cx| {
        crate::settings::report_rejected(app, issues, cx);
        let job = app.activity.latest_completed("Settings validation").unwrap();
        let failures = app.activity.failures(job);
        assert_eq!(failures.len(), 1);
        assert!(failures[0].subject.contains("appearance.ui_scale"));
        assert!(failures[0].reason.contains("Laika used the default"));
        job
    });
    let (_, subsequent) = crate::settings::Prefs::load_for_app(&path);
    app.update(cx, |app, cx| {
        crate::settings::report_rejected(app, subsequent, cx);
        assert_eq!(app.activity.latest_completed("Settings validation"), Some(job));
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_window_opens_searches_and_applies_changes_without_blocking_the_catalog(cx: &mut TestAppContext) {
    use crate::settings::{Section, DISPLAY, SETTINGS_WINDOW, THUMBNAIL_CACHE_MB, UPDATE_AUTOMATIC};
    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(crate::catalog::Catalog::sample(), dir.path().join("catalog.sqlite"), window, cx)
    });
    settle(main);
    main.simulate_keystrokes("secondary-,");
    settle(main);
    let handle = app.read_with(main, |app, _| app.preferences.expect("Settings window"));
    let mut visual = VisualTestContext::from_window(*handle, main);
    let settings = &mut visual;
    let click = |selector, cx: &mut VisualTestContext| {
        settle(cx);
        let target = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(target.center(), Modifiers::default());
        settle(cx);
    };
    click("settings-search", settings);
    settings.simulate_input("thumbnail disk cache");
    settle(settings);
    assert!(settings.debug_bounds("settings-row-performance.thumbnail_cache_mb").is_some());
    assert!(settings.debug_bounds("settings-row-performance.gpu").is_none());
    click("settings-number-performance.thumbnail_cache_mb", settings);
    settings.simulate_keystrokes("secondary-a");
    settings.simulate_input("7");
    settings.simulate_keystrokes("enter");
    settle(settings);
    assert_eq!(app.read_with(settings, |app, _| app.prefs.value(&THUMBNAIL_CACHE_MB)), 7168);
    assert!(settings.debug_bounds("settings-changed-performance.thumbnail_cache_mb").is_some());

    app.update(settings, |app, cx| app.open_settings_at(UI_SCALE.definition.id, cx));
    settle(settings);
    click("settings-number-appearance.ui_scale", settings);
    settings.simulate_keystrokes("secondary-a");
    settings.simulate_input("120");
    settings.simulate_keystrokes("enter");
    settle(settings);
    assert_eq!(settings.update(|window, _| window.rem_size()), px(16.0 * 1.2));
    assert_eq!(app.read_with(settings, |app, _| app.prefs.value(&UI_SCALE)), 120.0);

    app.update(settings, |app, cx| app.open_settings_at(crate::settings::EDITORS.definition.id, cx));
    settle(settings);
    let editor = dir.path().join("Example Editor");
    std::fs::write(&editor, b"test editor").unwrap();
    click("settings-editor-add", settings);
    settings.simulate_path_prompt_response(|_| Some(vec![editor.clone()]));
    settle(settings);
    assert_eq!(app.read_with(settings, |app, _| app.prefs.get(&crate::settings::EDITORS).clone()), [editor.clone()]);
    click("settings-editor-default-0", settings);
    assert_eq!(app.read_with(settings, |app, _| app.prefs.get(&crate::settings::EDITOR).clone()), Some(editor));
    click("settings-editor-remove-0", settings);
    assert!(app.read_with(settings, |app, _| app.prefs.get(&crate::settings::EDITORS).is_empty()));
    assert!(app.read_with(settings, |app, _| app.prefs.get(&crate::settings::EDITOR).is_none()));

    app.update(settings, |app, cx| app.open_settings_at(DISPLAY.definition.id, cx));
    settle(settings);
    assert!(settings.debug_bounds("settings-row-display.profile").is_some());
    app.update(settings, |app, cx| app.open_settings_at(UPDATE_AUTOMATIC.definition.id, cx));
    settle(settings);
    assert!(settings.debug_bounds("settings-row-privacy.automatic_updates").is_some());
    let _ = settings;
    drop(visual);
    assert_eq!(main.update(|window, _| window.rem_size()), px(16.0 * 1.2));
    main.simulate_keystrokes("secondary-k");
    settle(main);
    assert!(main.debug_bounds("command-palette-search").is_some());
    main.simulate_keystrokes("escape");
    settle(main);

    let mut visual = VisualTestContext::from_window(*handle, main);
    visual.simulate_resize(gpui_pre::size(px(910.0), px(680.0)));
    settle(&mut visual);
    visual.simulate_keystrokes("secondary-w");
    drop(visual);
    settle(main);
    assert!(app.read_with(main, |app, _| app.preferences.is_none()));
    let stored = app.read_with(main, |app, _| app.prefs.value(&SETTINGS_WINDOW));
    assert_eq!(stored.section, Section::Privacy);
    assert_eq!((stored.width, stored.height), (910, 680));
    app.update(main, |app, cx| app.open_preferences(cx));
    settle(main);
    let reopened = app.read_with(main, |app, _| app.preferences.unwrap());
    assert_ne!(reopened.window_id(), handle.window_id());
    let mut reopened = VisualTestContext::from_window(*reopened, main);
    settle(&mut reopened);
    assert!(reopened.debug_bounds("settings-row-privacy.automatic_updates").is_some());
    assert_eq!(reopened.update(|window, _| window.viewport_size()), gpui_pre::size(px(stored.width as f32), px(stored.height as f32)));
    reopened.simulate_keystrokes("secondary-w");
    crate::thumbs::disk::set_limit(THUMBNAIL_CACHE_MB.default_value());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_privacy_offline_and_diagnostics_preview(cx: &mut TestAppContext) {
    use crate::settings::{UPDATE_AUTOMATIC, WORK_OFFLINE};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(crate::catalog::Catalog::sample(), dir.path().join("catalog.sqlite"), window, cx)
    });
    app.update(main, |app, cx| {
        app.change_preferences(cx, |prefs| prefs.set(&UPDATE_AUTOMATIC, true));
        app.set_work_offline(true, cx);
        app.request_update_check(cx);
        app.open_external_link("https://example.com", cx);
        app.open_settings_at(WORK_OFFLINE.definition.id, cx);
    });
    settle(main);
    assert!(app.read_with(main, |app, _| {
        app.automatic_updates() && app.network.work_offline() && !app.update_check_running()
    }));
    assert!(main.opened_url().is_none());
    let handle = app.read_with(main, |app, _| app.preferences.expect("Privacy settings"));
    {
        let mut settings = VisualTestContext::from_window(*handle, main);
        settle(&mut settings);
        assert!(settings.debug_bounds("settings-row-privacy.work_offline").is_some());
        settings.simulate_keystrokes("secondary-w");
    }

    let diagnostics = dir.path().join("previewed-support.zip");
    settle(main);
    main.dispatch_action(crate::app::SaveDiagnostics);
    settle(main);
    assert!(main.debug_bounds("diagnostics-preview-content").is_some());
    assert!(!main.did_prompt_for_new_path());
    let save = main.debug_bounds("diagnostics-save-previewed").unwrap().center();
    main.simulate_click(save, Modifiers::default());
    settle(main);
    assert!(main.did_prompt_for_new_path());
    main.simulate_new_path_selection(|_| Some(diagnostics.clone()));
    settle(main);
    let mut archive = zip::ZipArchive::new(std::fs::File::open(diagnostics).unwrap()).unwrap();
    for name in ["README.txt", "system.json", "catalog-meta.json", "preferences.json"] {
        assert!(archive.by_name(name).is_ok());
    }
    assert!(main.opened_url().is_none());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_update_notes_and_skip_work_offline(cx: &mut TestAppContext) {
    use crate::settings::{Prefs, UPDATE_AUTOMATIC, UPDATE_CHANNEL, UPDATE_CHECKED_AT, UPDATE_RELEASE, UPDATE_RESULT, UPDATE_SKIPPED_NIGHTLY, WORK_OFFLINE};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let preferences = dir.path().join("preferences.json");
    let version = "99.0.0-nightly.20261220.1ab2cd3";
    Prefs::modify(&preferences, |prefs| {
        prefs.set(&WORK_OFFLINE, true);
        prefs.set(&UPDATE_AUTOMATIC, true);
        prefs.set(&UPDATE_CHANNEL, "nightly".into());
        prefs.set(&UPDATE_CHECKED_AT, Some(1_797_724_800));
        prefs.set(&UPDATE_RESULT, Some("Nightly available.".into()));
        prefs.set(&UPDATE_RELEASE, Some(crate::updates::Release {
            tag: "nightly".into(), version: version.into(), notes: "New lens profiles".into(), asset: None,
        }));
    }).unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| Laika::with_test_preference_file(
        crate::catalog::Catalog::sample(), dir.path().join("catalog.sqlite"), preferences.clone(), window, cx,
    ));
    settle(main);
    assert!(app.read_with(main, |app, _| app.update_check_summary().contains("Nightly available.")));
    app.update(main, |app, cx| {
        assert!(app.update_offer());
        app.open_release_notes(cx);
    });
    settle(main);
    assert!(main.debug_bounds("release-notes-content").is_some());
    let skip = main.debug_bounds("updates-skip-version").unwrap().center();
    main.simulate_click(skip, Modifiers::default());
    settle(main);
    assert!(app.read_with(main, |app, _| !app.update_offer()));
    assert!(main.debug_bounds("release-notes-content").is_none());
    assert_eq!(Prefs::load(&preferences).get(&UPDATE_SKIPPED_NIGHTLY).as_deref(), Some(version));
    assert!(main.opened_url().is_none());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn backups_restore_a_verified_copy_through_catalogs(cx: &mut TestAppContext) {
    use std::sync::{Arc, Mutex};
    use crate::{catalog::Catalog, db::Db};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("Trip.laika");
    let restored = dir.path().join("Trip Restored.laika");
    let (mut db, mut catalog) = Db::create(&original, "Trip").unwrap();
    catalog.add_photos(Catalog::sample().photos().to_vec());
    db.save_all(&catalog).unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(Catalog::sample(), original.clone(), window, cx)
    });
    app.update(main, |app, cx| {
        app.replace_catalog(Arc::new(Mutex::new(db)), catalog, original.clone(), cx);
        app.select(1, cx);
        app.set_rating(5, false, cx);
        app.back_up_now(cx);
    });
    settle(main);
    let backups = app.read_with(main, |app, _| app.catalog_backups());
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].details.kind, crate::backup::BackupKind::VerifiedArchive);
    assert_eq!(backups[0].details.photos, Some(Catalog::sample().photos().len() as u64));
    let settings = dir.path().join("Recovered.laika-settings");
    crate::backup::export_settings(&backups[0].path, &settings).unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(settings).unwrap()).unwrap();
    let groups: serde_json::Value = serde_json::from_reader(zip.by_name("settings.json").unwrap()).unwrap();
    for key in ["app", "shortcuts", "develop", "export", "metadata", "keywords", "editors"] {
        assert!(groups.get(key).is_some(), "missing {key}");
    }
    app.update(main, |app, cx| {
        app.set_rating(2, false, cx);
        app.flush_blocking().unwrap();
    });
    main.dispatch_action(crate::app::RestoreFromBackup);
    settle(main);
    let restore = main.debug_bounds("restore-backup-copy-0").unwrap().center();
    main.simulate_click(restore, Modifiers::default());
    settle(main);
    assert!(main.did_prompt_for_new_path());
    main.simulate_new_path_selection(|_| Some(restored.clone()));
    settle(main);
    assert!(app.read_with(main, |app, _| app.catalog_path == restored && app.catalog.photo(1).rating == 5));
    assert_eq!(Db::open(&original).unwrap().load().unwrap().unwrap().photo(1).rating, 2);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_advanced_rows_show_environment_precedence_and_saved_controls(cx: &mut TestAppContext) {
    use crate::{runtime_options::{self, EnvSwitch}, settings::*};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let prefs = dir.path().join("preferences.json");
    let saved_logs = dir.path().join("Saved logs");
    let default_editor = dir.path().join("Saved editor");
    std::fs::write(&default_editor, "example").unwrap();
    Prefs::modify(&prefs, |prefs| {
        prefs.set(&LOG_FOLDER, Some(saved_logs.clone()));
        prefs.set(&EDITOR, Some(default_editor.clone()));
        prefs.set(&DEVELOP_HINTS, crate::develop_help::Hint::ALL[0].bit());
    }).unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_preference_file(crate::catalog::Catalog::sample(), dir.path().join("catalog.sqlite"), prefs.clone(), window, cx)
    });
    app.update(main, |app, cx| app.open_settings_at(LOG_LEVEL.definition.id, cx));
    settle(main);
    let handle = app.read_with(main, |app, _| app.preferences.expect("Advanced settings"));
    let mut settings = VisualTestContext::from_window(*handle, main);
    settings.simulate_resize(gpui_pre::size(px(920.0), px(1600.0)));
    settle(&mut settings);

    let lens_env = EnvSwitch::Lensfun.path().is_some_and(|path| path.is_dir());
    for (def, overridden) in [
        (GPU.definition, runtime_options::gpu_forced_off()),
        (DISPLAY.definition, runtime_options::display_forced_srgb()),
        (EDITOR.definition, crate::external::override_editor().is_some()),
        (LAUNCH_CATALOG.definition, runtime_options::catalog_override().is_some()),
        (LENSFUN_FOLDER.definition, lens_env),
        (LOG_FOLDER.definition, EnvSwitch::Logs.value().is_some()),
        (FRAME_TIMING.definition, EnvSwitch::Timing.value().is_some()),
        (TILE_TRACING.definition, EnvSwitch::TileTrace.value().is_some()),
    ] {
        let selector = name(format!("settings-runtime-{}-{}", def.id, if overridden { "overridden" } else { "default" }));
        assert!(settings.debug_bounds(selector).is_some(), "missing {selector}");
    }
    assert!(settings.debug_bounds("settings-experiments").is_some());
    assert!(settings.debug_bounds("settings-open-log-folder").is_some());
    assert!(settings.debug_bounds("settings-open-settings-file").is_some());
    assert_eq!(crate::storage::Store::Logs.app_dir(), EnvSwitch::Logs.path().unwrap_or(saved_logs));
    let overridden_editor = crate::external::override_editor().map(|editor| editor.path);
    let editor = app.read_with(&mut settings, |app, _| app.edit_in.usual().unwrap().path);
    assert_eq!(editor, overridden_editor.unwrap_or(default_editor));

    let click = |selector, settings: &mut VisualTestContext| {
        let bounds = settings.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        settings.simulate_click(bounds.center(), Modifiers::default());
        settle(settings);
    };
    click("settings-switch-advanced.frame_timing", &mut settings);
    click("settings-switch-advanced.tile_tracing", &mut settings);
    click("settings-advanced-reset-warnings", &mut settings);
    let saved = Prefs::load(&prefs);
    assert!(saved.value(&FRAME_TIMING));
    assert!(saved.value(&TILE_TRACING));
    assert_eq!(saved.value(&DEVELOP_HINTS), 0);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_palette_applies_choices_switches_and_requires_map_consent(cx: &mut TestAppContext) {
    use crate::settings::{Appearance, APPEARANCE, GPU, MAP_CONSENTED_SOURCE, MAP_ONLINE};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| Laika::with_test_catalog(
        crate::catalog::Catalog::sample(), dir.path().join("Trip.laika"), window, cx,
    ));
    app.update(main, |app, cx| app.set_work_offline(true, cx));
    settle(main);
    let command = |query, main: &mut VisualTestContext| {
        main.simulate_keystrokes("secondary-k");
        settle(main);
        assert!(main.debug_bounds("command-palette-search").is_some());
        main.simulate_input(query);
        settle(main);
        main.simulate_keystrokes("enter");
        settle(main);
    };
    command("theme: light", main);
    assert_eq!(app.read_with(main, |app, _| app.prefs.value(&APPEARANCE)), Appearance::Light);
    command("turn off GPU acceleration", main);
    assert!(!app.read_with(main, |app, _| app.prefs.value(&GPU)));
    command("turn on online map tiles", main);
    let (title, detail) = main.pending_prompt().expect("map source consent");
    assert!(title.contains("online map detail") && detail.contains("tile.openstreetmap.org"));
    assert!(!app.read_with(main, |app, _| app.prefs.value(&MAP_ONLINE)));
    main.simulate_prompt_answer("Cancel");
    settle(main);
    assert!(!app.read_with(main, |app, _| app.prefs.value(&MAP_ONLINE)));
    command("turn on online map tiles", main);
    main.simulate_prompt_answer("Enable Online Detail");
    settle(main);
    assert!(app.read_with(main, |app, _| app.prefs.value(&MAP_ONLINE) && !app.online_map_tiles()));
    assert_eq!(app.read_with(main, |app, _| app.prefs.get(&MAP_CONSENTED_SOURCE).clone()), Some(crate::tiles_net::OSM.into()));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_help_and_notices_open_the_exact_destination(cx: &mut TestAppContext) {
    use crate::settings::{LENSFUN_FOLDER, SETTINGS_WINDOW, Section};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| Laika::with_test_catalog(
        crate::catalog::Catalog::sample(), dir.path().join("Trip.laika"), window, cx,
    ));
    app.update(main, |app, cx| {
        app.change_preferences(cx, |prefs| prefs.edit(&SETTINGS_WINDOW).section = Section::Privacy);
        app.open_preferences(cx);
    });
    settle(main);
    let handle = app.read_with(main, |app, _| app.preferences.expect("Settings"));
    let mut settings = VisualTestContext::from_window(*handle, main);
    settle(&mut settings);
    let help = settings.debug_bounds("settings-help-privacy").expect("Privacy help");
    settings.simulate_click(help.center(), Modifiers::default());
    drop(settings);
    settle(main);
    assert!(main.debug_bounds("help-topic-settings/privacy").is_some());
    main.simulate_keystrokes("escape");
    settle(main);
    assert!(main.debug_bounds("help-topic-settings/privacy").is_none());
    app.update(main, |app, cx| app.show_settings_notice("Lens profiles are unavailable.", LENSFUN_FOLDER.definition, cx));
    settle(main);
    let action = main.debug_bounds("notice-open-setting").expect("settings link on the notice");
    main.simulate_click(action.center(), Modifiers::default());
    settle(main);
    let mut settings = VisualTestContext::from_window(*handle, main);
    settle(&mut settings);
    assert!(settings.debug_bounds("settings-row-advanced.lensfun_folder").is_some());
    assert!(settings.debug_bounds("settings-help-advanced").is_some());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_search_changed_and_reset_confirmations(cx: &mut TestAppContext) {
    use crate::settings::{APPEARANCE, Appearance, MAP_CACHE_MB, THUMBNAIL_CACHE_MB};
    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(crate::catalog::Catalog::sample(), dir.path().join("catalog.sqlite"), window, cx)
    });
    app.update(main, |app, cx| {
        app.change_preferences(cx, |prefs| {
            prefs.set(&THUMBNAIL_CACHE_MB, 7168);
            prefs.set(&MAP_CACHE_MB, 515);
            prefs.set(&APPEARANCE, Appearance::Dark);
        });
        app.open_preferences(cx);
    });
    settle(main);
    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    let click = |selector, cx: &mut VisualTestContext| {
        settle(cx);
        let target = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(target.center(), Modifiers::default());
        settle(cx);
    };
    let search = |query, cx: &mut VisualTestContext| {
        click("settings-search", cx);
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(query);
        settle(cx);
    };
    search("cache", &mut settings);
    for id in [
        "settings-row-performance.thumbnail_cache_mb",
        "settings-row-performance.map_cache_mb",
        "settings-row-performance.memory_thumbnails",
    ] {
        assert!(settings.debug_bounds(id).is_some(), "missing cache setting {id}");
    }
    click("settings-changed-only", &mut settings);
    assert!(settings.debug_bounds("settings-row-performance.map_cache_mb").is_some());
    assert!(settings.debug_bounds("settings-row-performance.memory_thumbnails").is_none());
    search("Thumbnail disk cache", &mut settings);
    click("settings-reset-performance.thumbnail_cache_mb", &mut settings);
    assert!(settings.debug_bounds("settings-reset-change-performance.thumbnail_cache_mb").is_some());
    assert!(settings.debug_bounds("settings-reset-change-performance.map_cache_mb").is_none());
    click("settings-confirmation-cancel", &mut settings);
    assert_eq!(app.read_with(&mut settings, |app, _| app.prefs.value(&THUMBNAIL_CACHE_MB)), 7168);
    click("settings-reset-performance.thumbnail_cache_mb", &mut settings);
    click("settings-confirmation-apply", &mut settings);
    assert_eq!(app.read_with(&mut settings, |app, _| app.prefs.value(&THUMBNAIL_CACHE_MB)), 3072);
    assert!(settings.debug_bounds("settings-row-performance.thumbnail_cache_mb").is_none());

    click("settings-section-performance", &mut settings);
    click("settings-reset-section-performance", &mut settings);
    assert!(settings.debug_bounds("settings-reset-change-performance.map_cache_mb").is_some());
    assert!(settings.debug_bounds("settings-reset-change-appearance.theme").is_none());
    click("settings-confirmation-apply", &mut settings);
    assert_eq!(app.read_with(&mut settings, |app, _| app.prefs.value(&MAP_CACHE_MB)), 256);
    click("settings-reset-all", &mut settings);
    assert!(settings.debug_bounds("settings-reset-change-appearance.theme").is_some());
    click("settings-confirmation-apply", &mut settings);
    assert_eq!(app.read_with(&mut settings, |app, _| app.prefs.value(&APPEARANCE)), Appearance::System);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_transfer_reviews_changes_before_importing(cx: &mut TestAppContext) {
    use crate::{catalog::Catalog, db::Db};
    use std::{collections::BTreeMap, sync::{Arc, Mutex}};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let catalog_path = dir.path().join("Studio.sqlite");
    let (db, catalog) = Db::create(&catalog_path, "Studio").unwrap();
    let keywords = BTreeMap::from([("Travel".into(), vec!["Japan|Kyoto".into()])]);
    let requested_path = dir.path().join("Studio settings");
    let archive = dir.path().join("Studio settings.laikasettings");
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(Catalog::sample(), catalog_path.clone(), window, cx)
    });
    app.update(main, |app, cx| {
        app.replace_catalog(Arc::new(Mutex::new(db)), catalog, catalog_path.clone(), cx);
        app.prefs.set(&UI_SCALE, 118.0);
        app.catalog.keyword_book.replace_sets(keywords.clone());
        app.catalog_dirty = true;
        app.flush_blocking().unwrap();
        app.open_preferences(cx);
    });
    settle(main);
    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    let click = |selector, cx: &mut VisualTestContext| {
        settle(cx);
        let target = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(target.center(), Modifiers::default());
        settle(cx);
    };
    click("settings-locations", &mut settings);
    assert!(settings.debug_bounds("settings-location-reveal-3").is_some());
    click("settings-transfer-close", &mut settings);
    click("settings-export", &mut settings);
    for button in ["settings-export-group-export", "settings-export-group-develop",
                   "settings-export-group-metadata", "settings-export-group-editors"] {
        click(button, &mut settings);
    }
    click("settings-export-save", &mut settings);
    settings.simulate_new_path_selection(|_| Some(requested_path.clone()));
    settle(&mut settings);
    assert!(archive.is_file(), "export adds the archive extension");

    app.update(&mut settings, |app, _| {
        app.prefs.set(&UI_SCALE, 100.0);
        app.catalog.keyword_book.replace_sets(BTreeMap::new());
        app.catalog_dirty = true;
        app.flush_blocking().unwrap();
    });
    let review = |settings: &mut VisualTestContext| {
        click("settings-import", settings);
        settings.simulate_path_prompt_response(|_| Some(vec![archive.clone()]));
        settle(settings);
        assert!(settings.debug_bounds("settings-import-apply").is_some());
    };
    review(&mut settings);
    app.read_with(&mut settings, |app, _| {
        assert_eq!(app.prefs.value(&UI_SCALE), 100.0);
        assert!(app.catalog.keyword_book.sets().is_empty());
    });
    click("settings-transfer-close", &mut settings);
    review(&mut settings);
    click("settings-import-apply", &mut settings);
    app.read_with(&mut settings, |app, _| {
        assert_eq!(app.prefs.value(&UI_SCALE), 118.0);
        let saved = crate::save::lock(app.db.as_ref().unwrap()).load().unwrap().unwrap();
        assert_eq!(saved.keyword_book.sets(), &keywords);
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn keyboard_editor_rebinds_pick_in_grid_menu_and_sheet(cx: &mut TestAppContext) {
    use crate::{app::LibraryView, catalog::{Catalog, Flag}, shortcuts::{self, Command, Platform}};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(Catalog::sample(), dir.path().join("Studio.sqlite"), window, cx)
    });
    app.update(main, |app, cx| {
        app.set_module(Module::Library, cx);
        app.set_library_view(LibraryView::Grid, cx);
        app.set_flag(Flag::Unflagged, cx);
        app.open_preferences(cx);
    });
    settle(main);
    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    let click = |selector, cx: &mut VisualTestContext| {
        settle(cx);
        let target = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(target.center(), Modifiers::default());
        settle(cx);
    };

    click("settings-section-keyboard", &mut settings);
    click("settings-search", &mut settings);
    settings.simulate_input("Toggle Pick Flag");
    click("settings-keyboard-binding-TogglePick-0", &mut settings);
    assert!(settings.debug_bounds("settings-keyboard-dialog").is_some());
    settings.simulate_keystrokes("h");
    settle(&mut settings);
    assert!(settings.debug_bounds("settings-keyboard-dialog").is_none());
    assert_eq!(settings.update(|_, cx| Command::TogglePick.label(cx)), "H");

    click("settings-keyboard-find-key", &mut settings);
    settings.simulate_keystrokes("h");
    settle(&mut settings);
    assert!(settings.debug_bounds("settings-keyboard-clear-key").is_some());
    assert!(settings.debug_bounds("settings-keyboard-command-TogglePick").is_some());
    click("settings-keyboard-clear-key", &mut settings);

    for accept in [false, true] {
        click("settings-keyboard-add-TogglePick", &mut settings);
        settings.simulate_keystrokes("x");
        settle(&mut settings);
        assert!(settings.debug_bounds("settings-keyboard-reassign").is_some());
        click(if accept { "settings-keyboard-reassign" } else { "settings-keyboard-cancel" }, &mut settings);
        assert_eq!(settings.update(|_, cx| Command::Reject.label(cx)), if accept { "" } else { "X" });
    }
    let keys = settings.update(|_, cx| Command::TogglePick.shortcut_for(shortcuts::active(cx), Platform::CURRENT).unwrap());
    assert!(keys.contains('H') && keys.contains('X'));
    settings.simulate_keystrokes("secondary-w");
    drop(settings);
    settle(main);

    let focus = app.read_with(main, |app, _| app.focus.clone());
    main.update(|window, cx| window.focus(&focus, cx));
    assert_eq!(app.read_with(main, |app, _| app.photo().flag), Flag::Unflagged);
    main.simulate_keystrokes("p");
    settle(main);
    assert_eq!(app.read_with(main, |app, _| app.photo().flag), Flag::Unflagged);
    main.simulate_keystrokes("h");
    settle(main);
    assert_eq!(app.read_with(main, |app, _| app.photo().flag), Flag::Picked);

    main.simulate_keystrokes("?");
    settle(main);
    assert!(main.debug_bounds(name(format!("shortcut-sheet-key-TogglePick-{keys}"))).is_some());
    main.simulate_keystrokes("escape");
    settle(main);

    #[cfg(target_os = "linux")]
    {
        click("menu-header-2", main);
        assert!(main.debug_bounds(name(format!("menu-command-shortcut-TogglePick-{keys}"))).is_some());
    }
    #[cfg(target_os = "macos")]
    assert!(main.update(|_, cx| cx.get_menus().unwrap().into_iter()
        .find(|menu| menu.name.as_ref() == "Photo").unwrap().items.into_iter()
        .any(|item| matches!(item, gpui_pre::OwnedMenuItem::Action { name, .. }
            if name == format!("Toggle Pick Flag    ({keys})")))));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn safe_mode_opens_an_empty_recovery_workspace(cx: &mut TestAppContext) {
    use crate::settings::{DISPLAY, DisplayPreference, GPU, UI_SCALE};
    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let was_enabled = !crate::imaging::gpu::disabled();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(Laika::new_safe);
    settle(main);
    assert!(main.debug_bounds("safe-mode-banner").is_some());
    app.read_with(main, |app, _| {
        assert!(app.safe_mode);
        assert!(!app.prefs_enabled && app.db.is_none() && !app.has_photos());
        assert!(!app.prefs.value(&GPU));
        assert_eq!(app.prefs.value(&UI_SCALE), UI_SCALE.default_value());
        assert_eq!(app.prefs.get(&DISPLAY), &DisplayPreference::Srgb);
    });
    assert!(crate::imaging::gpu::disabled());
    app.update(main, |app, cx| app.open_preferences(cx));
    settle(main);
    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    settle(&mut settings);
    assert!(settings.debug_bounds("settings-reset-skipped").is_some());
    assert!(settings.debug_bounds("settings-keep-gpu-off").is_some());
    crate::imaging::gpu::set_enabled(was_enabled);
}

#[gpui::test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn catalog_settings_follow_the_catalog_through_xmp_writes_and_backup(cx: &mut TestAppContext) {
    use crate::catalog::{Catalog, Origin};
    use crate::db::Db;
    use crate::settings::{AUTO_WRITE_XMP, CATALOG_META_KEY, LABEL_NAMES};
    use std::sync::{Arc, Mutex};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("Client.sqlite");
    let second = dir.path().join("Family.sqlite");
    let backup = dir.path().join("Client.laika-backup");
    let photo_path = |catalog: &std::path::Path| catalog.with_extension("jpg");
    for (path, name) in [(&first, "Client"), (&second, "Family")] {
        let (mut db, mut catalog) = Db::create(path, name).unwrap();
        let jpeg = photo_path(path);
        image::RgbImage::from_pixel(24, 16, image::Rgb([80, 100, 120])).save(&jpeg).unwrap();
        let mut photo = Catalog::sample().photos()[0].clone();
        photo.origin = Origin::File { path: jpeg };
        photo.rating = 0;
        photo.label = "Red".into();
        photo.xmp = Default::default();
        catalog.add_photos([photo]);
        db.save_all(&catalog).unwrap();
    }

    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(Catalog::sample(), first.clone(), window, cx)
    });
    let open = |path: &std::path::Path, cx: &mut VisualTestContext| {
        let db = Db::open(path).unwrap();
        let catalog = db.load().unwrap().unwrap();
        app.update(cx, |app, cx| {
            app.flush_blocking().unwrap();
            app.replace_catalog(Arc::new(Mutex::new(db)), catalog, path.to_path_buf(), cx);
        });
        settle(cx);
    };
    let rate = |rating, cx: &mut VisualTestContext| {
        app.update(cx, |app, cx| app.set_rating(rating, false, cx));
        settle(cx);
    };
    let click = |selector, cx: &mut VisualTestContext| {
        settle(cx);
        let target = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(target.center(), Modifiers::default());
        settle(cx);
    };
    let written_rating = |path: &std::path::Path| {
        crate::metadata::read(&photo_path(path), None).unwrap().0.rating
    };
    let search_xmp = |settings: &mut VisualTestContext| {
        click("settings-search", settings);
        settings.simulate_input("Write XMP");
        settle(settings);
    };

    open(&first, main);
    app.update(main, |app, cx| app.open_preferences(cx));
    settle(main);
    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    click("settings-section-this-catalog", &mut settings);
    search_xmp(&mut settings);
    assert!(settings.debug_bounds("settings-source-files.auto_write_xmp").is_some());
    assert!(settings.debug_bounds("settings-inherit-files.auto_write_xmp").is_none());
    click("settings-switch-files.auto_write_xmp", &mut settings);
    assert!(settings.debug_bounds("settings-inherit-files.auto_write_xmp").is_some());
    app.read_with(&mut settings, |app, _| {
        assert!(app.auto_write_xmp);
        assert_eq!(app.prefs.value(&AUTO_WRITE_XMP), None);
    });
    rate(4, &mut settings);
    assert_eq!(written_rating(&first), 4);
    app.update(&mut settings, |app, _| {
        app.flush_blocking().unwrap();
        let db = crate::save::lock(app.db.as_ref().unwrap());
        let stored: serde_json::Value = serde_json::from_str(&db.meta(CATALOG_META_KEY).unwrap()).unwrap();
        assert_eq!(stored, serde_json::json!({ "files.auto_write_xmp": true }));
        db.backup_to(&backup).unwrap();
    });

    open(&second, &mut settings);
    assert!(settings.debug_bounds("settings-inherit-files.auto_write_xmp").is_none());
    rate(3, &mut settings);
    assert_eq!(written_rating(&second), 0);

    click("settings-section-metadata", &mut settings);
    search_xmp(&mut settings);
    click("settings-switch-files.auto_write_xmp", &mut settings);
    assert_eq!(written_rating(&second), 3);
    app.read_with(&mut settings, |app, _| {
        assert_eq!(app.prefs.value(&AUTO_WRITE_XMP), Some(true));
        assert!(!app.catalog.settings.contains(AUTO_WRITE_XMP.definition.id));
    });
    click("settings-switch-files.auto_write_xmp", &mut settings);

    open(&first, &mut settings);
    click("settings-section-this-catalog", &mut settings);
    search_xmp(&mut settings);
    click("settings-inherit-files.auto_write_xmp", &mut settings);
    click("settings-confirmation-apply", &mut settings);
    assert!(settings.debug_bounds("settings-inherit-files.auto_write_xmp").is_none());
    assert!(!app.read_with(&mut settings, |app, _| app.auto_write_xmp));
    rate(2, &mut settings);
    assert_eq!(written_rating(&first), 4);
    app.update(&mut settings, |app, _| {
        app.flush_blocking().unwrap();
        let db = crate::save::lock(app.db.as_ref().unwrap());
        assert_eq!(db.meta(CATALOG_META_KEY).as_deref(), Some("{}"));
    });
    let (_, restored) = Db::recover_to(&backup, &dir.path().join("Restored.sqlite")).unwrap();
    assert_eq!(restored.settings.value(&Default::default(), &AUTO_WRITE_XMP), Some(true));

    app.update(&mut settings, |app, cx| {
        app.rename_label(0, "Client", cx);
        app.rename_label(0, "Client pick", cx);
        assert_eq!(app.photo().label, "Client pick");
        app.undo(cx);
        assert_eq!(app.photo().label, "Red");
        assert!(!app.catalog.settings.contains(LABEL_NAMES.definition.id));
        app.redo(cx);
        assert_eq!(app.photo().label, "Client pick");
        assert_eq!(app.catalog.settings.override_value(&LABEL_NAMES).unwrap()[0], "Client pick");
    });
}

#[gpui::test]
fn panels_and_their_right_click_menus(cx: &mut TestAppContext) {
    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = std::env::temp_dir().join(format!("laika-app-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: this is the only test that reads or writes this variable.
    unsafe { std::env::set_var("LAIKA_CATALOG", dir.join("catalog.sqlite")) };
    cx.update(crate::init);
    let (app, cx) = cx.add_window_view(|window, cx| Laika::new(window, cx));
    settle(cx);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use crate::shortcuts::Command;
        let palette_key = if cfg!(target_os = "macos") { "cmd-k" } else { "ctrl-k" };
        cx.update(|window, cx| {
            assert!(window.is_action_available(Command::OpenFiles.menu_action().as_ref(), cx));
            assert!(!window.is_action_available(Command::Export.menu_action().as_ref(), cx));
        });
        cx.simulate_keystrokes(palette_key);
        settle(cx);
        assert!(cx.debug_bounds("command-palette-search").is_some());
        cx.simulate_input("export");
        cx.simulate_keystrokes("enter");
        settle(cx);
        assert!(app.read_with(cx, |app, _| app.command_tools.palette_open() && app.export_dialog.is_none()));
        cx.simulate_keystrokes("escape");
        settle(cx);
        cx.simulate_keystrokes("?");
        settle(cx);
        assert!(cx.debug_bounds("shortcut-sheet-scroll").is_some());
        cx.simulate_keystrokes("escape");
        settle(cx);
        let focus = app.read_with(cx, |app, _| app.focus.clone());
        assert!(cx.update(|window, _| focus.is_focused(window)));


    }

    #[cfg(not(target_family = "wasm"))]
    {
        // The Help command previews what will be exported, then saves only after a second choice.
        let diagnostics = dir.join("support.zip");
        cx.dispatch_action(crate::app::SaveDiagnostics);
        settle(cx);
        assert!(cx.debug_bounds("diagnostics-preview-content").is_some());
        assert!(cx.debug_bounds("diagnostics-file-selector").is_some());
        assert!(!cx.did_prompt_for_new_path());
        let cancel = cx.debug_bounds("diagnostics-cancel").unwrap().center();
        cx.simulate_click(cancel, Modifiers::default());
        settle(cx);
        assert!(!cx.did_prompt_for_new_path() && !diagnostics.exists());
        cx.dispatch_action(crate::app::SaveDiagnostics);
        settle(cx);
        let save = cx.debug_bounds("diagnostics-save-previewed").unwrap().center();
        cx.simulate_click(save, Modifiers::default());
        settle(cx);
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| Some(diagnostics.clone()));
        cx.run_until_parked();
        let mut bundle = zip::ZipArchive::new(std::fs::File::open(diagnostics).unwrap()).unwrap();
        assert!(bundle.by_name("README.txt").is_ok());
        assert!(bundle.by_name("system.json").is_ok());
        assert!(bundle.by_name("catalog-meta.json").is_ok());
        assert!(cx.opened_url().is_none());
    }

    app.update(cx, |app, cx| {
        app.add_sample_shoot(cx);
        app.set_module(Module::Develop, cx);
    });
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.has_photos()));

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    quick_develop_and_export(&app, cx, &dir);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    stacks_and_keywords(&app, cx);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    albums_in_the_catalog(&app, cx);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    rotate_a_selection_in_library_and_develop(&app, cx);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use crate::app::LibraryView;
        use crate::catalog::{Flag, Source};
        let undo = if cfg!(target_os = "macos") { "cmd-z" } else { "ctrl-z" };
        let redo = if cfg!(target_os = "macos") { "cmd-shift-z" } else { "ctrl-shift-z" };
        let sync = if cfg!(target_os = "macos") { "cmd-alt-shift-s" } else { "ctrl-alt-shift-s" };
        let ratings = |app: &Laika| app.catalog.photos().iter().map(|p| p.rating).collect::<Vec<_>>();
        let original = app.read_with(cx, |app, _| ratings(app));
        let selected = app.read_with(cx, |app, _| app.selected);
        app.update(cx, |app, cx| {
            app.set_library_view(LibraryView::Grid, cx);
            app.select_all(cx);
            app.set_rating(4, false, cx);
        });
        settle(cx);
        assert!(app.read_with(cx, |app, _| ratings(app).iter().all(|&r| r == 4)));
        cx.simulate_keystrokes(undo);
        settle(cx);
        assert_eq!(app.read_with(cx, |app, _| ratings(app)), original);
        cx.simulate_keystrokes(redo);
        settle(cx);
        assert!(app.read_with(cx, |app, _| ratings(app).iter().all(|&r| r == 4)));
        cx.simulate_keystrokes(undo);
        settle(cx);

        app.update(cx, |app, cx| {
            app.set_module(Module::Develop, cx);
            app.select(selected, cx);
            let before = app.photo().settings.get(Param::Exposure);
            let flag = app.photo().flag;
            app.edit(cx, |photo| photo.set_param(Param::Exposure, before + 0.5));
            app.set_flag(if flag == Flag::Picked { Flag::Rejected } else { Flag::Picked }, cx);
            app.undo(cx);
            assert_eq!(app.photo().flag, flag);
            assert_eq!(app.photo().settings.get(Param::Exposure), before + 0.5);
            app.undo(cx);
            assert_eq!(app.photo().settings.get(Param::Exposure), before);
            app.set_source(Source::All, cx);
            let original_count = app.catalog.photos().len();
            let pending = app.selected;
            app.finish_remove(vec![pending], 0, Vec::new(), cx);
            assert!(!app.catalog.contains(pending));
            app.undo(cx);
            assert_eq!(app.catalog.photos().len(), original_count);
            assert_eq!(app.selected, pending);
            app.flush_blocking().unwrap();
            let saved = crate::save::lock(app.db.as_ref().unwrap()).load().unwrap().unwrap();
            assert!(saved.contains(pending), "undo restores the row even when removal was still saving");
            app.request_develop(cx);
            let remaining = app.catalog.photos().iter().map(|photo| photo.id).collect();
            app.finish_remove(remaining, 0, Vec::new(), cx);
        });
        settle(cx);
        app.update(cx, |app, cx| {
            assert!(!app.has_photos());
            app.undo(cx);
            assert_eq!(app.catalog.photos().len(), original.len());
            app.undo_log = Default::default();
            cx.notify();
        });
        settle(cx);

        let (targets, exposures) = app.update(cx, |app, cx| {
            let targets = app.visible_photos().into_iter().filter(|&id| id != selected).take(2).collect::<Vec<_>>();
            assert_eq!(targets.len(), 2);
            let exposures = targets.iter().map(|&id| app.catalog.photo(id).settings.get(Param::Exposure)).collect::<Vec<_>>();
            app.select(selected, cx);
            app.selection.select_all(&targets);
            app.edit(cx, |photo| photo.set_param(Param::Exposure, 2.0));
            (targets, exposures)
        });
        let current_exposures = |app: &Laika| targets.iter().map(|&id| app.catalog.photo(id).settings.get(Param::Exposure)).collect::<Vec<_>>();
        settle(cx);
        cx.simulate_keystrokes(sync);
        settle(cx);
        let confirm = cx.debug_bounds("sync-confirm").expect("the Sync dialog's confirmation");
        cx.simulate_click(confirm.center(), Modifiers::default());
        settle(cx);
        assert_eq!(app.read_with(cx, |app, _| current_exposures(app)), vec![2.0; 2]);
        cx.simulate_keystrokes(undo);
        settle(cx);
        assert_eq!(app.read_with(cx, |app, _| current_exposures(app)), exposures);
        cx.simulate_keystrokes(redo);
        settle(cx);
        assert_eq!(app.read_with(cx, |app, _| current_exposures(app)), vec![2.0; 2]);
        cx.simulate_keystrokes(undo);
        settle(cx);
        app.update(cx, |app, cx| {
            app.select(selected, cx);
            app.revert_history(1, cx);
            app.undo_log = Default::default();
        });
        settle(cx);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let incoming = dir.join("activity-import.jpg");
        image::RgbImage::from_pixel(80, 60, image::Rgb([155, 95, 35])).save(&incoming).unwrap();
        let output = dir.join("activity-exports");
        app.update(cx, |app, cx| app.open_import_with(vec![incoming], cx));
        settle(cx);
        let sheet = app.read_with(cx, |app, _| app.import_dialog.as_ref().unwrap().1.clone());
        app.update(cx, |app, cx| app.start_export(crate::export::ExportSettings {
            folder: output.clone(), subfolder: String::new(), ..Default::default()
        }, cx));
        sheet.update(cx, |sheet, cx| sheet.start(cx));
        let (import, export) = app.update(cx, |app, cx| {
            let import = app.activity.running_id("Import").expect("the import is running");
            let export = app.activity.running_id("Export").expect("the export is running independently");
            app.cancel_activity(import, cx);
            app.cancel_activity(export, cx);
            (import, export)
        });
        settle(cx);
        for _ in 0..4 {
            cx.executor().advance_clock(std::time::Duration::from_millis(150));
            settle(cx);
        }
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                assert!(app.activity.summary(import).unwrap().starts_with("Import cancelled"));
                assert!(app.activity.summary(export).unwrap().starts_with("Export cancelled"));
                assert!(!app.catalog.photos().iter().any(|photo| photo.name == "activity-import.jpg"));
                app.close_import(cx);
                window.focus(&app.focus, cx);
            });
        });
        assert!(std::fs::read_dir(output).unwrap().next().is_none());
        settle(cx);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use crate::shortcuts::Command;
        let palette_key = if cfg!(target_os = "macos") { "cmd-k" } else { "ctrl-k" };
        cx.update(|window, cx| {
            assert!(window.is_action_available(Command::Export.menu_action().as_ref(), cx));
            assert!(window.is_action_available(Command::ToggleCropTool.menu_action().as_ref(), cx));
        });
        cx.simulate_keystrokes(palette_key);
        settle(cx);
        cx.simulate_input("gri");
        cx.simulate_keystrokes("enter");
        settle(cx);
        assert_eq!(app.read_with(cx, |app, _| app.module), Module::Library);
        cx.simulate_keystrokes(palette_key);
        settle(cx);
        let recent = cx.debug_bounds("command-ShowLibrary").expect("the command just used");
        let open = cx.debug_bounds("command-OpenFiles").expect("the first command in registry order");
        assert!(recent.top() < open.top());
        cx.simulate_keystrokes("escape");
        settle(cx);
        cx.update(|window, cx| {
            assert!(!window.is_action_available(Command::ToggleCropTool.menu_action().as_ref(), cx));
            window.dispatch_action(Command::ShowDevelop.menu_action(), cx);
        });
        settle(cx);
        assert_eq!(app.read_with(cx, |app, _| app.module), Module::Develop);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use crate::workspace::{Section, Side};

        let viewport = cx.update(|window, _| window.viewport_size());
        cx.simulate_resize(gpui_pre::size(px(1100.0), px(700.0)));
        settle(cx);
        let original = app.read_with(cx, |app, _| app.workspace_to_json());

        for (selector, x, y) in [
            ("workspace-divider-left", 32.0, 0.0),
            ("workspace-divider-bottom", 0.0, -38.0),
        ] {
            let start = cx.debug_bounds(selector).expect(selector).center();
            let end = point(start.x + px(x), start.y + px(y));
            cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
            cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
            settle(cx);
        }
        let resized = app.read_with(cx, |app, _| app.workspace_to_json());
        for field in ["left", "filmstrip"] {
            assert!(resized["develop"][field].as_f64().unwrap() > original["develop"][field].as_f64().unwrap());
        }
        assert_eq!(resized["library"], original["library"]);

        cx.simulate_keystrokes("tab");
        settle(cx);
        assert!(cx.debug_bounds("workspace-left").is_none() && cx.debug_bounds("workspace-right").is_none());
        assert!(cx.debug_bounds("workspace-filmstrip").is_some());
        cx.simulate_keystrokes("shift-tab");
        settle(cx);
        assert!(cx.debug_bounds("workspace-top").is_none() && cx.debug_bounds("workspace-filmstrip").is_none());
        assert!(cx.debug_bounds("mkit-viewport").is_some());
        cx.simulate_keystrokes("shift-tab");
        settle(cx);
        assert!(cx.debug_bounds("workspace-left").is_none() && cx.debug_bounds("workspace-top").is_some());
        cx.simulate_keystrokes("tab");
        settle(cx);
        assert!(cx.debug_bounds("workspace-left").is_some() && cx.debug_bounds("workspace-right").is_some());

        app.update(cx, |app, cx| app.toggle_adjustment(Section::Basic, cx));
        settle(cx);
        right_click("workspace-develop_right-basic".into(), cx);
        choose(0, 1, cx);
        let order = app.read_with(cx, |app, _| app.workspace.visible(Side::DevelopRight));
        assert_eq!(order[..4], [Section::Quick, Section::Histogram, Section::ToneCurve, Section::Basic]);
        right_click("workspace-develop_right-basic".into(), cx);
        choose(0, 2, cx);
        assert!(cx.debug_bounds("workspace-develop_right-basic").is_none());
        cx.dispatch_action(crate::app::ShowWorkspaceSections);
        settle(cx);
        assert!(cx.debug_bounds("workspace-develop_right-basic").is_some());

        app.update(cx, |app, cx| {
            app.show_adjustment(Section::Basic, cx);
            app.toggle_solo(cx);
            app.show_adjustment(Section::ToneCurve, cx);
            assert!(!app.basic_open && app.open_panels.contains(&crate::tone_curve::PANEL));
            app.save_ui_state();
            app.flush_blocking().unwrap();
            let ui = crate::save::lock(app.db.as_ref().unwrap()).load_ui().unwrap();
            assert_eq!(ui["workspace"], app.workspace_to_json());
            app.restore_workspace(&original);
            cx.notify();
        });
        cx.simulate_resize(viewport);
        settle(cx);
    }

    // ------------------------------------------------------------ presets (L14)

    // A preset of two groups, made through the dialog (typed name, Enter).
    app.update(cx, |app, cx| {
        app.presets.last_groups = Some(vec![crate::sync_settings::Group::Tone, crate::sync_settings::Group::Vignette]);
        // Keep the rows under test inside the list's visible part in the small test window.
        app.presets.collapsed.extend(["Color".to_string(), "Black & white".to_string()]);
        app.edit(cx, |photo| {
            photo.set_param(Param::Exposure, 0.8);
            photo.set_param(Param::Vibrance, 30.0);
        });
        app.new_preset(cx);
    });
    settle(cx);
    cx.simulate_input("Mine");
    cx.simulate_keystrokes("enter");
    settle(cx);
    let id = app.read_with(cx, |app, _| {
        assert!(app.preset_dialog.is_none(), "Enter confirms the dialog");
        let preset = app.presets.user.first().expect("a preset was saved").clone();
        assert_eq!((preset.name.as_str(), preset.folder.as_str()), ("Mine", USER_FOLDER));
        assert!(preset.values.contains(&(Param::Exposure, 0.8)));
        assert!(!preset.values.iter().any(|(p, _)| *p == Param::Vibrance), "presence wasn't ticked");
        preset.id
    });

    // Right-click the row: the menu opens, and its first item makes it a favourite.
    right_click(preset_row(&app, "Mine", USER_FOLDER, cx), cx);
    assert_eq!(
        app.read_with(cx, |app, _| app.context_menu.as_ref().map(|_| ())),
        Some(()),
        "a right-click opens the menu"
    );
    choose(0, 0, cx);
    app.read_with(cx, |app, _| {
        assert!(app.context_menu.is_none(), "choosing closes the menu");
        assert!(app.presets.is_favourite(&id));
        assert_eq!(app.presets.folders()[0].name, FAVOURITES);
    });

    // Rename…
    right_click(preset_row(&app, "Mine", USER_FOLDER, cx), cx);
    choose(0, 1, cx);
    assert!(app.read_with(cx, |app, _| app.preset_dialog.is_some()));
    cx.simulate_input("Evening");
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.presets.get(&id).unwrap().name), "Evening");

    // Update with current settings: the same parameters, the photo's new values.
    app.update(cx, |app, cx| app.edit(cx, |photo| photo.set_param(Param::Exposure, -1.2)));
    right_click(preset_row(&app, "Evening", USER_FOLDER, cx), cx);
    choose(0, 2, cx);
    app.read_with(cx, |app, _| {
        let preset = app.presets.get(&id).unwrap();
        assert!(preset.values.contains(&(Param::Exposure, -1.2)));
        assert!(!preset.values.iter().any(|(p, _)| *p == Param::Vibrance));
    });

    // Move to group → New group…
    right_click(preset_row(&app, "Evening", USER_FOLDER, cx), cx);
    choose(0, 3, cx);
    choose(1, 0, cx);
    assert!(app.read_with(cx, |app, _| app.preset_dialog.is_some()));
    cx.simulate_input("Looks");
    cx.simulate_keystrokes("enter");
    settle(cx);
    app.read_with(cx, |app, _| {
        assert_eq!(app.presets.get(&id).unwrap().folder, "Looks");
        assert_eq!(app.presets.folders, [USER_FOLDER, "Looks"]);
    });

    // Applying it to another photo changes only its groups, as one undoable step with Amount.
    app.update(cx, |app, cx| {
        let other = app.catalog.photos()[3].id;
        app.select(other, cx);
        app.edit(cx, |photo| photo.set_param(Param::Vibrance, 44.0));
    });
    settle(cx);
    let row = preset_row(&app, "Evening", "Looks", cx);
    let bounds = cx.debug_bounds(name(row)).unwrap();
    cx.simulate_click(bounds.center(), Modifiers::default());
    settle(cx);
    app.read_with(cx, |app, _| {
        let photo = app.photo();
        assert_eq!((photo.settings.get(Param::Exposure), photo.settings.get(Param::Vibrance)), (-1.2, 44.0));
        assert_eq!(photo.history[0].label, "Preset: Evening");
        let applied = app.applied_preset().expect("the step is a preset step");
        assert_eq!((applied.preset.name.as_str(), applied.amount), ("Evening", 1.0));
    });
    let steps = app.read_with(cx, |app, _| app.photo().history.len());
    app.update(cx, |app, cx| app.set_preset_amount(0.5, cx));
    app.read_with(cx, |app, _| {
        let photo = app.photo();
        assert_eq!(photo.history.len(), steps, "Amount rewrites the step");
        assert_eq!(photo.history[0].value, "50%");
        let before = photo.history[1].settings.get(Param::Exposure);
        assert!((photo.settings.get(Param::Exposure) - (before + (-1.2 - before) * 0.5)).abs() < 0.006);
    });

    // The person's group: right-click its header to rename it.
    right_click("preset-group-Looks".into(), cx);
    choose(0, 0, cx);
    cx.simulate_input("Film");
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.presets.get(&id).unwrap().folder), "Film");

    // Presets are saved beside the catalog, and come back.
    let saved = crate::presets::PresetStore::load(&crate::presets::presets_path());
    assert_eq!(app.read_with(cx, |app, _| app.presets.clone()), saved);

    // Delete (the last item).
    right_click(preset_row(&app, "Evening", "Film", cx), cx);
    choose(0, 5, cx);
    app.read_with(cx, |app, _| {
        assert!(app.presets.user.is_empty() && !app.presets.is_favourite(&id));
        // The step that applied it stays; only its Amount control goes.
        assert_eq!(app.photo().history[0].label, "Preset: Evening");
        assert!(app.applied_preset().is_none());
    });

    // A built-in preset offers favourites and export only.
    let items = app.read_with(cx, |app, _| app.preset_menu("warm").len());
    assert_eq!(items, 2);

    // ------------------------------------------------------------ snapshots and history (L13)

    app.update(cx, |app, cx| app.new_snapshot(cx));
    settle(cx);
    cx.simulate_input("First");
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.photo().snapshots.len()), 1);

    // Rename…
    right_click("snapshot-0".into(), cx);
    choose(0, 0, cx);
    cx.simulate_input("Renamed");
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.photo().snapshots[0].name.clone()), "Renamed");

    // Update with current settings.
    app.update(cx, |app, cx| app.edit(cx, |photo| photo.set_param(Param::Contrast, 33.0)));
    right_click("snapshot-0".into(), cx);
    choose(0, 1, cx);
    app.read_with(cx, |app, _| assert_eq!(app.photo().snapshots[0].settings, app.photo().settings));

    // A snapshot from an older history step.
    let older = app.read_with(cx, |app, _| app.photo().history[2].settings);
    right_click("history-2".into(), cx);
    choose(0, 0, cx);
    cx.simulate_input("Earlier");
    cx.simulate_keystrokes("enter");
    settle(cx);
    app.read_with(cx, |app, _| {
        let photo = app.photo();
        assert_eq!(photo.snapshots.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Earlier", "Renamed"]);
        assert_eq!(photo.snapshots[0].settings, older);
    });

    // Clear history above a step.
    let steps = app.read_with(cx, |app, _| app.photo().history.len());
    right_click("history-1".into(), cx);
    choose(0, 1, cx);
    assert_eq!(app.read_with(cx, |app, _| app.photo().history.len()), steps - 1);

    // Delete a snapshot.
    right_click("snapshot-0".into(), cx);
    choose(0, 2, cx);
    assert_eq!(app.read_with(cx, |app, _| app.photo().snapshots.len()), 1);

    // The menu target type is what the rows pass: opening one on something gone does nothing.
    cx.update(|window, cx| {
        app.update(cx, |app, cx| app.open_menu(MenuTarget::Preset("no-such-preset".into()), point(px(10.0), px(10.0)), window, cx))
    });
    assert!(app.read_with(cx, |app, _| app.context_menu.is_none()));

    // ------------------------------------------------------------ virtual copies (L15)

    // ⌘' on the first photo of the grid: a copy appears beside it and becomes the selection.
    app.update(cx, |app, cx| app.set_module(Module::Library, cx));
    let master = app.read_with(cx, |app, _| app.visible_photos()[0]);
    app.update(cx, |app, cx| app.select(master, cx));
    cx.update(|window, cx| {
        let focus = app.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    settle(cx);
    let photos = app.read_with(cx, |app, _| app.catalog.photos().len());
    cx.simulate_keystrokes("secondary-'");
    settle(cx);
    let copy = app.read_with(cx, |app, _| {
        assert_eq!(app.catalog.photos().len(), photos + 1);
        let copy = app.selected;
        let photo = app.catalog.photo(copy);
        assert_eq!((photo.copy_of, photo.copy_name.as_str()), (Some(master), "Copy 1"));
        let visible = app.visible_photos();
        let (a, b) = (visible.iter().position(|&id| id == master).unwrap(), visible.iter().position(|&id| id == copy).unwrap());
        assert_eq!(a.abs_diff(b), 1, "the copy sits beside its master");
        copy
    });

    // Different treatments on the two versions, then both export as two files.
    app.update(cx, |app, cx| {
        app.edit(cx, |photo| {
            photo.settings.bw = true;
            photo.record("treatment", "Treatment", "Black & white");
        });
        app.click_photo(master, Modifiers::secondary_key(), cx);
    });
    assert!(app.read_with(cx, |app, _| {
        app.is_selected(master) && app.is_selected(copy) && !app.catalog.photo(master).settings.bw
    }));
    let out = dir.join("out");
    let settings = crate::export::ExportSettings {
        folder: out.clone(),
        subfolder: String::new(),
        resize: Some(crate::imaging::output::Resize::LongEdge(200)),
        ..Default::default()
    };
    app.update(cx, |app, cx| app.start_export(settings, cx));
    for _ in 0..200 {
        cx.executor().advance_clock(std::time::Duration::from_millis(200));
        cx.run_until_parked();
        if app.read_with(cx, |app, _| app.export_run.is_none()) {
            break;
        }
    }
    let mut files: Vec<_> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    assert_eq!(files.len(), 2, "two versions, two files: {files:?}");
    // One file is colour and the other grey.
    let colourful = |path: &std::path::Path| {
        let image = image::open(path).unwrap().to_rgb8();
        image.pixels().map(|p| p[0].abs_diff(p[1]).max(p[1].abs_diff(p[2])) as u64).sum::<u64>() / (image.width() * image.height()) as u64
    };
    let spread: Vec<u64> = files.iter().map(|f| colourful(f)).collect();
    assert!(spread.iter().any(|&s| s <= 2) && spread.iter().any(|&s| s > 8), "one grey, one colour: {spread:?}");

    // Right-click the copy's thumbnail: Set copy as master swaps the roles.
    app.update(cx, |app, cx| app.select(master, cx));
    right_click(format!("grid-cell-{copy}"), cx);
    assert_eq!(app.read_with(cx, |app, _| app.selected), copy, "a right-click outside the selection selects");
    choose(0, 1, cx);
    app.read_with(cx, |app, _| {
        assert_eq!(app.catalog.photo(copy).copy_of, None);
        assert_eq!((app.catalog.photo(master).copy_of, app.catalog.photo(master).copy_name.as_str()), (Some(copy), "Copy 1"));
        assert!(app.catalog.photo(copy).settings.bw && !app.catalog.photo(master).settings.bw);
    });
    // The two stay where they were in the grid, the master first.
    app.read_with(cx, |app, _| {
        let visible = app.visible_photos();
        assert_eq!((visible[0], visible[1]), (copy, master), "the family keeps its place, master first");
    });
    // Remove virtual copy (the old master is the copy now).
    right_click(format!("grid-cell-{master}"), cx);
    choose(0, 2, cx);
    app.read_with(cx, |app, _| {
        assert!(!app.catalog.contains(master) && app.catalog.contains(copy));
        assert_eq!(app.catalog.photos().len(), photos);
    });
    // A master's menu has Create virtual copy and nothing else about copies.
    let items: Vec<String> = app.read_with(cx, |app, _| app.photo_menu(copy).iter().map(|item| item.id.to_string()).collect());
    if crate::stacks::SUPPORTED {
        assert_eq!(items, ["copy", "edit-in", "reference", "stack-group", "stack-auto", "edit-capture-time", "show-map", "copy-location", "paste-location", "remove-location"]);
    } else {
        assert_eq!(items, ["copy", "edit-in", "reference", "edit-capture-time"]);
    }

    // A copy of a real file: rejecting and deleting it, even with Move to Trash, leaves the
    // file where it is. Rejecting the master too is what lets the file go.
    let file = dir.join("original.jpg");
    image::RgbImage::from_pixel(60, 40, image::Rgb([200, 120, 40])).save(&file).unwrap();
    let (real, real_copy) = app.update(cx, |app, cx| {
        let mut photo = app.catalog.photo(copy).clone();
        photo.id = app.catalog.next_id();
        photo.name = "original.jpg".into();
        photo.origin = crate::catalog::Origin::File { path: file.clone() };
        photo.copy_of = None;
        photo.flag = crate::catalog::Flag::Unflagged;
        let real = photo.id;
        app.catalog.add_photos([photo]);
        app.dirty.insert(real);
        app.select(real, cx);
        app.create_virtual_copies(cx);
        (real, app.selected)
    });
    settle(cx);
    // The real file is in a folder of its own, not in the sample shoot's: look at everything.
    let shown_before = app.read_with(cx, |app, _| app.source.clone());
    app.update(cx, |app, cx| {
        app.set_source(crate::catalog::Source::All, cx);
        assert_eq!(app.catalog.photo(real_copy).copy_of, Some(real));
        // The copy has no XMP of its own to write.
        assert_eq!(crate::metadata::status(app.catalog.photo(real_copy)), crate::metadata::Status::CatalogOnly);
        app.catalog.photo_mut(real_copy).flag = crate::catalog::Flag::Rejected;
        let rejected = app.rejected_in_source();
        assert_eq!((rejected.ids.clone(), rejected.files.len(), rejected.shared), (vec![real_copy], 0, 1));
        app.remove_rejected(rejected, true, cx);
    });
    settle(cx);
    assert!(file.exists(), "deleting a copy never touches the original file");
    app.read_with(cx, |app, _| assert!(!app.catalog.contains(real_copy) && app.catalog.contains(real)));
    app.update(cx, |app, cx| app.set_source(shown_before, cx));
    settle(cx);

    // ------------------------------------------------------------ histogram and clipping (L16)

    app.update(cx, |app, cx| {
        let first = app.visible_photos()[0];
        app.select(first, cx);
        app.set_module(Module::Develop, cx);
        app.reset(cx);
    });
    settle(cx);
    // Dragging the Highlights region a tenth of the histogram to the left: −20, one step.
    let (plot, region) = (
        cx.debug_bounds("mkit-histogram-plot").expect("the histogram"),
        cx.debug_bounds("mkit-histogram-region-highlights").expect("the Highlights region"),
    );
    let steps = app.read_with(cx, |app, _| app.photo().history.len());
    let y = region.center().y;
    let travel = px(f32::from(plot.size.width) * 0.1);
    cx.simulate_mouse_down(region.center(), MouseButton::Left, Modifiers::default());
    for fraction in [0.3, 0.6, 1.0] {
        cx.simulate_mouse_move(point(region.center().x - travel * fraction, y), Some(MouseButton::Left), Modifiers::default());
    }
    cx.simulate_mouse_up(point(region.center().x - travel, y), MouseButton::Left, Modifiers::default());
    settle(cx);
    app.read_with(cx, |app, _| {
        let photo = app.photo();
        assert_eq!(photo.settings.get(Param::Highlights), -20.0);
        assert_eq!(photo.history.len(), steps + 1, "one history step for the whole drag");
        assert_eq!((photo.history[0].label.as_str(), photo.history[0].value.as_str()), ("Highlights", "-20"));
        assert!(app.histogram_drag.is_none());
    });
    // The readout names the region and its value while the pointer is over it.
    cx.simulate_mouse_move(region.center(), None, Modifiers::default());
    settle(cx);
    assert_eq!(
        app.read_with(cx, |app, cx| app.histogram_view.read(cx).hovered_region().map(|r| (r.label.clone(), r.value_text.clone()))),
        Some(("Highlights".to_string(), "-20".to_string()))
    );
    // A double-click puts it back.
    cx.simulate_event(gpui_pre::MouseDownEvent {
        position: region.center(),
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    cx.simulate_mouse_up(region.center(), MouseButton::Left, Modifiers::default());
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.photo().settings.get(Param::Highlights)), 0.0);

    // J paints clipped pixels in the loupe, and they follow Exposure as it changes.
    let marks = |app: &Entity<Laika>, cx: &mut VisualTestContext| {
        app.read_with(cx, |app, _| {
            let image = app.loupe.image.borrow().clone().expect("a developed photo");
            let bytes = image.as_bytes(0).unwrap();
            let count = |bgr: [u8; 3]| bytes.chunks_exact(4).filter(|p| p[..3] == bgr).count();
            (count([0, 0, 255]), count([255, 0, 0]))
        })
    };
    cx.update(|window, cx| {
        let focus = app.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    let (red_before, _) = marks(&app, cx);
    cx.simulate_keystrokes("j");
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.clip_overlay.shadows && app.clip_overlay.highlights));
    let mut reds = Vec::new();
    for exposure in [1.0, 2.5, 4.0] {
        // What a slider drag does: set the value and ask for a develop.
        app.update(cx, |app, cx| {
            app.photo_mut().set_param(Param::Exposure, exposure);
            app.request_develop(cx);
        });
        settle(cx);
        reds.push(marks(&app, cx).0);
    }
    assert!(reds[2] > reds[1] && reds[1] > reds[0] && reds[2] > red_before + 1000, "more blown pixels as Exposure rises: {reds:?}");
    app.read_with(cx, |app, cx| {
        assert!(app.preview.histogram.clipped_highlights);
        assert!(app.preview.clean.is_some(), "the unmarked pixels are kept for the readout");
        let view = app.histogram_view.read(cx);
        assert_eq!(view.regions()[2].value_text, "+4.00");
    });
    // The RGB readout reads the photo, not the marks.
    let centre = app.read_with(cx, |app, _| app.loupe.bounds.get().expect("the loupe").center());
    cx.simulate_mouse_move(centre, None, Modifiers::default());
    settle(cx);
    let pixel = app.read_with(cx, |app, _| app.pixel_readout).expect("a pixel under the pointer");
    assert!(pixel != [255, 0, 0] && pixel.iter().any(|&c| c == 255), "a blown pixel's own values: {pixel:?}");
    // Off the photo, the readout goes.
    cx.simulate_mouse_move(plot.center(), None, Modifiers::default());
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.pixel_readout), None);
    // Dark the other way: blue marks, and J again takes every mark off.
    app.update(cx, |app, cx| {
        app.photo_mut().set_param(Param::Exposure, -5.0);
        app.photo_mut().set_param(Param::Blacks, -100.0);
        app.request_develop(cx);
    });
    settle(cx);
    let (red, blue) = marks(&app, cx);
    assert!(blue > 1000 && red < reds[0].max(50), "crushed shadows are blue: {red} red, {blue} blue");
    // The corner indicator toggles one end only.
    let toggle = cx.debug_bounds("mkit-histogram-clip-shadows").unwrap();
    cx.simulate_click(toggle.center(), Modifiers::default());
    settle(cx);
    assert!(app.read_with(cx, |app, _| !app.clip_overlay.shadows && app.clip_overlay.highlights));
    assert_eq!(marks(&app, cx).1, 0);
    cx.update(|window, cx| {
        let focus = app.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.simulate_keystrokes("j");
    settle(cx);
    assert!(app.read_with(cx, |app, _| !app.clip_overlay.any() && app.preview.clean.is_none()));

    // ------------------------------------------------------------ buttons inside tooltips (K1)

    // A real click on a button wrapped in a tooltip lands, although the app redraws between the
    // press and the release. (It didn't while the tooltip took a new id every frame.)
    let button = cx.debug_bounds("before-after").expect("the Before / after button");
    for expected in [true, false] {
        cx.simulate_click(button.center(), Modifiers::default());
        settle(cx);
        assert_eq!(app.read_with(cx, |app, _| app.before), expected, "a click toggles Before / after");
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use crate::app::Zoom;
        let options = |cx: &mut VisualTestContext| {
            let button = cx.debug_bounds("before-after-options").expect("comparison options");
            cx.simulate_click(button.center(), Modifiers::default());
            settle(cx);
        };
        for (index, horizontal) in [(0, false), (1, true), (3, true), (2, false)] {
            options(cx);
            choose(0, index, cx);
            let divider = cx.debug_bounds("comparison-divider").expect("divider");
            assert_eq!(divider.size.width > divider.size.height, horizontal);
        }
        app.update(cx, |app, cx| app.set_zoom(Zoom::Ratio(3), cx));
        settle(cx);
        let (camera, before_image, after_image) = app.read_with(cx, |app, cx| {
            (app.viewport.read(cx).transform(), app.loupe.before.borrow().clone().unwrap(), app.loupe.image.borrow().clone().unwrap())
        });
        let start = cx.debug_bounds("comparison-divider").unwrap().center();
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        for dx in [24.0, 52.0, -30.0] {
            let at = point(start.x + px(dx), start.y);
            cx.simulate_mouse_move(at, Some(MouseButton::Left), Modifiers::default());
            // One draw is enough to put the split at the pointer.
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let actual = cx.debug_bounds("comparison-divider").unwrap().center().x;
            assert!((actual - at.x).as_f32().abs() <= 1.0, "divider at {actual:?}, pointer at {:?}", at.x);
        }
        cx.simulate_mouse_up(point(start.x - px(30.0), start.y), MouseButton::Left, Modifiers::default());
        settle(cx);
        app.read_with(cx, |app, cx| {
            assert_eq!(app.viewport.read(cx).transform(), camera);
            assert!(std::sync::Arc::ptr_eq(app.loupe.before.borrow().as_ref().unwrap(), &before_image));
            assert!(std::sync::Arc::ptr_eq(app.loupe.image.borrow().as_ref().unwrap(), &after_image));
            assert!(app.comparison_grab.is_none());
        });
        options(cx);
        choose(0, 5, cx);
        let baseline = app.read_with(cx, |app, _| {
            assert_eq!(app.photo().before_settings.as_deref(), Some(&app.photo().settings));
            app.photo().settings
        });
        app.update(cx, |app, cx| {
            app.photo_mut().set_param(Param::Exposure, 1.25);
            app.request_develop(cx);
        });
        settle(cx);
        options(cx);
        choose(0, 4, cx);
        app.read_with(cx, |app, _| {
            assert_eq!(app.photo().settings, baseline);
            assert_eq!(app.photo().history[0].label, "Copy Before to After");
        });
        app.update(cx, |app, cx| {
            app.toggle_before(cx);
            app.set_zoom(Zoom::Fit, cx);
        });
        settle(cx);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        app.update(cx, |app, cx| app.show_adjustment(crate::workspace::Section::Basic, cx));
        settle(cx);
        let trigger = cx.debug_bounds("panel-help-basic").expect("Basic panel help");
        cx.simulate_click(trigger.center(), Modifiers::default());
        settle(cx);
        assert!(cx.debug_bounds("laika-help").is_some());
        cx.simulate_keystrokes("escape");
        settle(cx);
        assert!(app.read_with(cx, |app, _| app.help_dialog.is_none()));
        let slider = cx.debug_bounds("develop-slider-exposure").expect("the Exposure slider");
        cx.simulate_mouse_move(slider.center(), None, Modifiers::default());
        settle(cx);
        cx.executor().advance_clock(std::time::Duration::from_millis(600));
        settle(cx);
        assert!(cx.debug_bounds("mkit-tooltip-label").is_some(), "hovering a Develop slider shows help");
        let focus = app.read_with(cx, |app, _| app.focus.clone());
        cx.update(|window, cx| window.focus(&focus, cx));
    }

    // ------------------------------------------------------------ tone curve (L17)

    app.update(cx, |app, cx| {
        app.reset(cx);
        // Room for the panel in the test window.
        app.basic_open = false;
        app.open_panels.push(PANEL);
        cx.notify();
    });
    settle(cx);
    let graph = cx.debug_bounds("mkit-curve-graph").expect("the curve graph");
    let at = |x: f32, y: f32| point(graph.origin.x + graph.size.width * x, graph.origin.y + graph.size.height * y);
    let drag = |from: gpui_pre::Point<gpui_pre::Pixels>, to: gpui_pre::Point<gpui_pre::Pixels>, cx: &mut VisualTestContext| {
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        for fraction in [0.3, 0.7, 1.0] {
            let step = point(from.x + (to.x - from.x) * fraction, from.y + (to.y - from.y) * fraction);
            cx.simulate_mouse_move(step, Some(MouseButton::Left), Modifiers::default());
        }
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        settle(cx);
    };
    let steps = |app: &Entity<Laika>, cx: &mut VisualTestContext| app.read_with(cx, |app, _| app.photo().history.len());

    // Regions: dragging the curve up over the Lights region raises Lights, as one step.
    let before = steps(&app, cx);
    drag(at(0.62, 0.4), at(0.62, 0.34), cx);
    app.read_with(cx, |app, _| {
        let photo = app.photo();
        let lights = photo.settings.get(Param::CurveLights);
        assert!((35.0..=70.0).contains(&lights), "Lights follows the pointer: {lights}");
        assert_eq!(Param::CURVE.map(|p| photo.settings.get(p) != 0.0), [false, true, false, false]);
        assert_eq!(photo.history.len(), before + 1, "one history step for the drag");
        assert_eq!(photo.history[0].label, "Curve lights");
        assert!(app.curve.drag.is_none());
    });
    // The first handle under the graph moves where Shadows meets Darks.
    let handle = cx.debug_bounds("mkit-curve-split-0").expect("the shadow split handle");
    let before = steps(&app, cx);
    drag(handle.center(), point(handle.center().x + graph.size.width * 0.1, handle.center().y), cx);
    app.read_with(cx, |app, _| {
        let photo = app.photo();
        let split = photo.settings.curve.splits()[0];
        assert!((33.0..=37.0).contains(&split), "the split moved a tenth of the scale: {split}");
        assert_eq!((photo.history.len(), photo.history[0].label.as_str()), (before + 1, "Shadow split"));
    });

    // The header switch turns the curve off without closing the panel or losing the curve.
    let switch = cx.debug_bounds("tone-curve-switch").expect("the panel switch");
    cx.simulate_click(switch.center(), Modifiers::default());
    settle(cx);
    app.read_with(cx, |app, _| {
        let settings = app.photo().settings;
        assert!(!settings.curve.enabled && settings.get(Param::CurveLights) != 0.0);
        assert!(CurveLut::new(&settings).is_none(), "off: nothing is applied");
        assert!(app.open_panels.contains(&PANEL), "the switch isn't the disclosure");
        assert_eq!((app.photo().history[0].label.as_str(), app.photo().history[0].value.as_str()), ("Tone curve", "Off"));
    });
    cx.simulate_click(switch.center(), Modifiers::default());
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.photo().settings.curve.enabled));

    // Point curve: a press adds a point and the drag moves it, as one step.
    app.update(cx, |app, cx| app.set_curve_view(CurveView::Point(Channel::Rgb), cx));
    settle(cx);
    let before = steps(&app, cx);
    drag(at(0.5, 0.45), at(0.5, 0.3), cx);
    let middle = app.read_with(cx, |app, _| {
        let photo = app.photo();
        let points = photo.settings.curve.point(Channel::Rgb).points().to_vec();
        assert_eq!(points.len(), 3, "{points:?}");
        assert!(points[1].0.abs_diff(128) <= 3 && points[1].1 > 160, "the point went where the pointer did: {points:?}");
        assert_eq!(photo.history.len(), before + 1);
        assert_eq!((photo.history[0].label.as_str(), photo.history[0].value.as_str()), ("Point curve", "3 points"));
        assert_eq!(photo.settings.curve.point_curve_name(), "Custom");
        points[1]
    });
    // The red curve is its own; the RGB one stays.
    app.update(cx, |app, cx| app.set_curve_view(CurveView::Point(Channel::Red), cx));
    settle(cx);
    drag(at(0.3, 0.7), at(0.3, 0.8), cx);
    app.read_with(cx, |app, _| {
        let curve = app.photo().settings.curve;
        assert_eq!(curve.point(Channel::Red).points().len(), 3);
        assert_eq!(curve.point(Channel::Rgb).points()[1], middle);
        assert!(curve.point(Channel::Green).is_linear());
        assert_eq!(app.photo().history[0].label, "Red curve");
    });
    // A right-click on a point removes it.
    app.update(cx, |app, cx| app.set_curve_view(CurveView::Point(Channel::Rgb), cx));
    settle(cx);
    cx.simulate_mouse_down(at(0.5, 0.3), MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(at(0.5, 0.3), MouseButton::Right, Modifiers::default());
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.photo().settings.curve.point(Channel::Rgb).is_linear()));
    // The Point curve menu's presets.
    app.update(cx, |app, cx| app.apply_point_preset("strong", cx));
    settle(cx);
    app.read_with(cx, |app, _| {
        assert_eq!(*app.photo().settings.curve.point(Channel::Rgb), PointCurve::STRONG_CONTRAST);
        assert_eq!((app.photo().history[0].label.as_str(), app.photo().history[0].value.as_str()), ("Point curve", "Strong Contrast"));
    });

    // The targeted adjustment tool: a drag up on the photo brightens the tone under it.
    app.update(cx, |app, cx| app.set_curve_view(CurveView::Parametric, cx));
    settle(cx);
    let button = cx.debug_bounds("curve-target-button").expect("the tool's button");
    cx.simulate_click(button.center(), Modifiers::default());
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.target), Some(TargetTool::Curve), "the button turns the tool on");
    let photo_area = cx.debug_bounds("target-tool").expect("the tool covers the loupe");
    let spot = photo_area.center();
    let before = steps(&app, cx);
    let amounts = app.read_with(cx, |app, _| Param::CURVE.map(|p| app.photo().settings.get(p)));
    drag(spot, point(spot.x, spot.y - px(40.0)), cx);
    app.read_with(cx, |app, _| {
        let photo = app.photo();
        let now = Param::CURVE.map(|p| photo.settings.get(p));
        let moved: Vec<f32> = now.iter().zip(amounts).map(|(a, b)| a - b).filter(|d| *d != 0.0).collect();
        assert_eq!(moved, [20.0], "one region, 40 px up: {amounts:?} to {now:?}");
        assert_eq!(photo.history.len(), before + 1);
        assert!(photo.history[0].label.starts_with("Curve "));
        assert_eq!(app.zoom, crate::app::Zoom::Fit, "the press didn't zoom");
    });
    // In a point curve it puts a point at that tone and lifts it.
    app.update(cx, |app, cx| app.set_curve_view(CurveView::Point(Channel::Rgb), cx));
    settle(cx);
    cx.simulate_mouse_move(spot, None, Modifiers::default());
    settle(cx);
    let (pixel_before, curve_before, before) =
        app.read_with(cx, |app, _| (app.pixel_readout.expect("a pixel"), *app.photo().settings.curve.point(Channel::Rgb), app.photo().history.len()));
    drag(spot, point(spot.x, spot.y - px(50.0)), cx);
    cx.simulate_mouse_move(spot, None, Modifiers::default());
    settle(cx);
    app.read_with(cx, |app, _| {
        let photo = app.photo();
        let curve = photo.settings.curve.point(Channel::Rgb);
        assert!(*curve != curve_before && curve.points().len() >= curve_before.points().len());
        assert_eq!((photo.history.len(), photo.history[0].label.as_str()), (before + 1, "Point curve"));
        let pixel = app.pixel_readout.expect("a pixel");
        let sum = |p: [u8; 3]| p.iter().map(|&c| c as u32).sum::<u32>();
        assert!(sum(pixel) > sum(pixel_before), "the tone under the pointer got brighter: {pixel_before:?} to {pixel:?}");
    });
    // History holds every one of those states: one step back is the curve before that drag.
    app.update(cx, |app, cx| {
        app.toggle_curve_target(cx);
        app.revert_history(1, cx);
    });
    settle(cx);
    app.read_with(cx, |app, _| {
        assert_eq!(*app.photo().settings.curve.point(Channel::Rgb), curve_before);
        assert!(app.target.is_none());
    });
    assert!(cx.debug_bounds("target-tool").is_none(), "the tool is off again");

    // ------------------------------------------------------------ colour mixer and B&W mix (L18)

    let mixes = |app: &Entity<Laika>, mix: Mix, cx: &mut VisualTestContext| {
        app.read_with(cx, |app, _| Band::ALL.map(|band| app.photo().settings.get(Param::Mix(mix, band))))
    };
    app.update(cx, |app, cx| {
        app.reset(cx);
        app.open_panels.retain(|panel| *panel != PANEL);
        app.open_panels.push(crate::color_mixer::PANEL);
        app.set_mixer_view(MixerView::One(Mix::Luminance), cx);
    });
    settle(cx);
    // The Luminance set's tool, turned on with a real click: the photo is developed once more
    // without the mixer, for the tool to read colours from.
    let button = cx.debug_bounds("mixer-target-Luminance").expect("the Luminance tool's button");
    cx.simulate_click(button.center(), Modifiers::default());
    settle(cx);
    app.read_with(cx, |app, _| {
        assert_eq!(app.target, Some(TargetTool::Mixer(Mix::Luminance)));
        assert!(app.preview.mixer_reference.is_some());
    });
    // A drag down on the sky darkens that colour: its band by 30 units, the neighbours it shades
    // into by less.
    let photo_area = cx.debug_bounds("target-tool").expect("the tool covers the loupe");
    let sky = point(photo_area.center().x, photo_area.origin.y + photo_area.size.height * 0.3);
    cx.simulate_mouse_move(sky, None, Modifiers::default());
    settle(cx);
    let (pixel_before, before) = app.read_with(cx, |app, _| (app.pixel_readout.expect("a pixel"), app.photo().history.len()));
    drag(sky, point(sky.x, sky.y + px(60.0)), cx);
    cx.simulate_mouse_move(sky, None, Modifiers::default());
    settle(cx);
    let sum = |p: [u8; 3]| p.iter().map(|&c| c as u32).sum::<u32>();
    let luminance = mixes(&app, Mix::Luminance, cx);
    app.read_with(cx, |app, _| {
        let moved: Vec<f32> = luminance.iter().copied().filter(|v| *v != 0.0).collect();
        assert!((1..=3).contains(&moved.len()) && moved.iter().all(|v| *v < 0.0), "{luminance:?}");
        let most = moved.iter().copied().fold(0.0, f32::min);
        assert!((most + 30.0).abs() <= 1.0, "60 px down is 30 units for the colour's own band: {luminance:?}");
        let photo = app.photo();
        assert_eq!(photo.history.len(), before + 1, "one history step for the drag");
        assert!(photo.history[0].label.ends_with(" luminance"), "{}", photo.history[0].label);
        assert!(sum(app.pixel_readout.expect("a pixel")) < sum(pixel_before), "the sky got darker");
        assert!(app.mixer.drag.is_none());
        // Hue and saturation weren't touched, and the reference wasn't developed again for it.
        assert!(Param::COLOUR_MIX.iter().filter(|p| !matches!(p, Param::Mix(Mix::Luminance, _))).all(|&p| photo.settings.get(p) == 0.0));
        let reference = app.preview.mixer_reference.as_ref().expect("the reference");
        assert!(reference.settings == crate::color_mixer::reference_settings(photo.settings));
    });

    // Black & white: the panel is the B&W mix. Auto sets it from the photo's colours.
    app.update(cx, |app, cx| app.edit(cx, |photo| photo.settings.bw = true));
    settle(cx);
    let auto = cx.debug_bounds("mixer-auto").expect("Auto, in black & white");
    cx.simulate_click(auto.center(), Modifiers::default());
    settle(cx);
    let auto_mix = mixes(&app, Mix::Grey, cx);
    app.read_with(cx, |app, _| {
        assert!(auto_mix.iter().any(|v| *v != 0.0), "{auto_mix:?}");
        assert_eq!((app.photo().history[0].label.as_str(), app.photo().history[0].value.as_str()), ("B&W mix", "Auto"));
    });
    // The tool now moves the grey mix: the sky's colour, read from under the black & white.
    cx.simulate_mouse_move(sky, None, Modifiers::default());
    settle(cx);
    let (pixel_before, before) = app.read_with(cx, |app, _| (app.pixel_readout.expect("a pixel"), app.photo().history.len()));
    assert!(pixel_before[0] == pixel_before[1] && pixel_before[1] == pixel_before[2], "the photo is grey");
    drag(sky, point(sky.x, sky.y - px(40.0)), cx);
    cx.simulate_mouse_move(sky, None, Modifiers::default());
    settle(cx);
    let grey = mixes(&app, Mix::Grey, cx);
    app.read_with(cx, |app, _| {
        let raised = grey.iter().zip(auto_mix).map(|(now, was)| now - was).fold(0.0, f32::max);
        assert!((raised - 20.0).abs() <= 1.0, "40 px up is 20 units: {auto_mix:?} to {grey:?}");
        assert_eq!(app.photo().history.len(), before + 1);
        assert!(app.photo().history[0].label.starts_with("B&W "), "{}", app.photo().history[0].label);
        let pixel = app.pixel_readout.expect("a pixel");
        assert!(pixel[0] == pixel[1] && pixel[1] == pixel[2] && pixel[0] > pixel_before[0], "a lighter grey: {pixel_before:?} to {pixel:?}");
        assert_eq!(mixes_of(app, Mix::Luminance), luminance, "the colour mix is kept for when the photo is colour again");
    });
    // The header switch turns the mix off and leaves the panel open and the values in place.
    let switch = cx.debug_bounds("color-mixer-switch").expect("the panel switch");
    cx.simulate_click(switch.center(), Modifiers::default());
    settle(cx);
    app.read_with(cx, |app, _| {
        let settings = app.photo().settings;
        assert!(!settings.mixer_on && app.open_panels.contains(&crate::color_mixer::PANEL));
        assert_eq!(mixes_of(app, Mix::Grey), grey);
        assert_eq!((app.photo().history[0].label.as_str(), app.photo().history[0].value.as_str()), ("B&W mix", "Off"));
    });
    // Back in colour, the Color view shows one colour at a time; Reset clears what's showing.
    app.update(cx, |app, cx| {
        app.set_mixer_on(true, cx);
        app.edit(cx, |photo| photo.settings.bw = false);
        app.toggle_target(TargetTool::Mixer(Mix::Luminance), cx);
        app.set_mixer_view(MixerView::Color, cx);
    });
    settle(cx);
    assert!(cx.debug_bounds("target-tool").is_none(), "the tool is off again");
    let swatch = cx.debug_bounds("mixer-swatch-Blue").expect("the Blue swatch");
    cx.simulate_click(swatch.center(), Modifiers::default());
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.mixer.band), Band::Blue);
    app.update(cx, |app, cx| {
        app.edit(cx, |photo| photo.set_param(Param::Mix(Mix::Saturation, Band::Blue), 40.0));
        app.edit(cx, |photo| photo.set_param(Param::Mix(Mix::Saturation, Band::Red), 15.0));
        app.reset_mixer_view(cx);
    });
    settle(cx);
    app.read_with(cx, |app, _| {
        let settings = app.photo().settings;
        assert!(Mix::COLOUR.iter().all(|&mix| settings.get(Param::Mix(mix, Band::Blue)) == 0.0), "Blue is reset");
        assert_eq!(settings.get(Param::Mix(Mix::Saturation, Band::Red)), 15.0, "Red isn't showing, so it stays");
        assert_eq!((app.photo().history[0].label.as_str(), app.photo().history[0].value.as_str()), ("Blue", "Reset"));
    });

    // ------------------------------------------------------------ colour grading (L19)

    let grade = |app: &Entity<Laika>, zone: Zone, cx: &mut VisualTestContext| {
        app.read_with(cx, |app, _| Part::ALL.map(|part| app.photo().settings.get(Param::Grade(zone, part))))
    };
    let shown = |app: &Entity<Laika>, cx: &mut VisualTestContext| {
        app.read_with(cx, |app, _| app.loupe.image.borrow().as_ref().expect("a developed photo").as_bytes(0).unwrap().to_vec())
    };
    app.update(cx, |app, cx| {
        app.reset(cx);
        app.open_panels.retain(|panel| *panel != crate::color_mixer::PANEL);
        app.open_panels.push(crate::color_grading::PANEL);
        cx.notify();
    });
    settle(cx);
    // The Shadows wheel: a press to the right of the centre and a drag outwards. On the wheel
    // right is hue 90°, and three quarters of the way out is saturation 75.
    let wheel = cx.debug_bounds("grade-wheel-Shadows").expect("the Shadows wheel");
    let on_wheel = |wheel: gpui_pre::Bounds<gpui_pre::Pixels>, x: f32, y: f32| {
        point(wheel.center().x + wheel.size.width * x / 2.0, wheel.center().y + wheel.size.height * y / 2.0)
    };
    let (before, plain) = (steps(&app, cx), shown(&app, cx));
    drag(on_wheel(wheel, 0.5, 0.0), on_wheel(wheel, 0.75, 0.0), cx);
    let [hue, saturation, luminance] = grade(&app, Zone::Shadows, cx);
    assert!((88.0..=92.0).contains(&hue) && (70.0..=80.0).contains(&saturation) && luminance == 0.0, "{hue}° {saturation}");
    app.read_with(cx, |app, _| {
        let photo = app.photo();
        assert_eq!(photo.history.len(), before + 1, "one history step for the drag");
        assert_eq!(photo.history[0].label, "Shadows color");
        assert!(app.grading.drag.is_none());
        assert_eq!(grade_of(app, Zone::Highlights), [0.0; 3], "the other wheels stay put");
    });
    assert_ne!(shown(&app, cx), plain, "the photo is tinted");
    // A double-click on a wheel takes its colour away again.
    cx.simulate_event(gpui_pre::MouseDownEvent {
        position: on_wheel(wheel, 0.3, 0.3),
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    cx.simulate_mouse_up(on_wheel(wheel, 0.3, 0.3), MouseButton::Left, Modifiers::default());
    settle(cx);
    assert_eq!(grade(&app, Zone::Shadows, cx), [0.0; 3]);
    app.read_with(cx, |app, _| {
        assert_eq!((app.photo().history[0].label.as_str(), app.photo().history[0].value.as_str()), ("Shadows color", "Reset"));
    });
    assert_eq!(shown(&app, cx), plain);
    // Global has a large wheel of its own: a click straight up from the centre is hue 0.
    app.update(cx, |app, cx| app.set_grading_view(GradingView::One(Zone::Global), cx));
    settle(cx);
    let large = cx.debug_bounds("grade-wheel-large").expect("the Global wheel");
    cx.simulate_click(on_wheel(large, 0.0, -0.5), Modifiers::default());
    settle(cx);
    let [hue, saturation, _] = grade(&app, Zone::Global, cx);
    assert!((hue <= 2.0 || hue >= 358.0) && (45.0..=55.0).contains(&saturation), "{hue}° {saturation}");
    // Reset clears the zone on show and leaves Blending; in All it clears the whole grade.
    app.update(cx, |app, cx| {
        app.edit(cx, |photo| photo.set_param(Param::GradeBlending, 80.0));
        app.edit(cx, |photo| photo.set_param(Param::Grade(Zone::Midtones, Part::Luminance), -20.0));
        app.reset_grading_view(cx);
    });
    settle(cx);
    app.read_with(cx, |app, _| {
        let settings = app.photo().settings;
        assert_eq!(grade_of(app, Zone::Global), [0.0; 3]);
        assert_eq!((settings.get(Param::GradeBlending), settings.get(Param::Grade(Zone::Midtones, Part::Luminance))), (80.0, -20.0));
        assert_eq!((app.photo().history[0].label.as_str(), app.photo().history[0].value.as_str()), ("Global", "Reset"));
    });
    app.update(cx, |app, cx| {
        app.set_grading_view(GradingView::All, cx);
        app.reset_grading_view(cx);
    });
    settle(cx);
    app.read_with(cx, |app, _| {
        let settings = app.photo().settings;
        assert!(Param::GRADE.iter().all(|&p| settings.get(p) == p.default_value()), "Blending is back at 50, the rest at 0");
        assert!(settings.is_default());
    });
    // The header switch turns the grade off and leaves the panel open.
    app.update(cx, |app, cx| app.edit(cx, |photo| photo.set_param(Param::Grade(Zone::Global, Part::Saturation), 40.0)));
    settle(cx);
    let graded = shown(&app, cx);
    let switch = cx.debug_bounds("color-grading-switch").expect("the panel switch");
    cx.simulate_click(switch.center(), Modifiers::default());
    settle(cx);
    app.read_with(cx, |app, _| {
        let settings = app.photo().settings;
        assert!(!settings.grade_on && settings.get(Param::Grade(Zone::Global, Part::Saturation)) == 40.0);
        assert!(app.open_panels.contains(&crate::color_grading::PANEL));
        assert_eq!((app.photo().history[0].label.as_str(), app.photo().history[0].value.as_str()), ("Color grading", "Off"));
    });
    assert!(shown(&app, cx) == plain && graded != plain, "off: the photo is as it was before the grade");

    // ------------------------------------------------------------ detail (L20)

    // The 1:1 preview takes a frame to learn its size, one to develop and one to show.
    let settle_pane = |cx: &mut VisualTestContext| (0..4).for_each(|_| settle(cx));
    let pane_shown = |app: &Entity<Laika>, cx: &mut VisualTestContext| {
        app.read_with(cx, |app, _| {
            let (image, region) = app.detail.pane.shown().expect("the 1:1 preview");
            (image.as_bytes(0).unwrap().to_vec(), region, image.size(0))
        })
    };
    let differing = |a: &[u8], b: &[u8]| a.chunks_exact(4).zip(b.chunks_exact(4)).filter(|(a, b)| a != b).count();
    let grey = |bgra: &[u8]| bgra.chunks_exact(4).all(|p| p[0] == p[1] && p[1] == p[2]);
    let last_step = |app: &Entity<Laika>, cx: &mut VisualTestContext| {
        app.read_with(cx, |app, _| (app.photo().history[0].label.clone(), app.photo().history[0].value.clone()))
    };
    app.update(cx, |app, cx| {
        app.reset(cx);
        app.open_panels.retain(|panel| *panel != crate::color_grading::PANEL);
        app.open_panels.push(crate::detail_panel::PANEL);
        cx.notify();
    });
    settle_pane(cx);
    // The preview is the middle of the original, one of its pixels to a screen pixel.
    let pane = cx.debug_bounds("detail-pane").expect("the 1:1 preview pane");
    let (plain_pane, region, size) = pane_shown(&app, cx);
    app.read_with(cx, |app, cx| {
        let scale_factor = app.detail.pane.scale_factor();
        assert_eq!(app.detail.pane.full, Some((4800, 3200)), "a sample's original");
        assert_eq!((size.width.0 as u32, size.height.0 as u32), (region.w, region.h));
        let visible = crate::detail_panel::visible_region(app.detail.pane.focus, (4800, 3200), ((f32::from(pane.size.width) * scale_factor) as u32 - 4, 100));
        assert!(region.x <= visible.x && region.x + region.w as i64 >= visible.x + visible.w as i64, "{region:?} holds {visible:?}");
        assert_eq!(app.detail.pane.focus, (0.5, 0.5));
        assert_eq!(app.detail.pane.viewport.read(cx).transform().scale, 1.0 / scale_factor);
    });
    // Sharpening shows there; Masking keeps it to the edges.
    let plain = shown(&app, cx);
    let sharpen = |masking: f32, app: &Entity<Laika>, cx: &mut VisualTestContext| {
        app.update(cx, |app, cx| {
            app.edit(cx, |photo| {
                photo.set_param(Param::SharpenAmount, 150.0);
                photo.set_param(Param::SharpenDetail, 100.0);
                photo.set_param(Param::SharpenMasking, masking);
            })
        });
    };
    sharpen(0.0, &app, cx);
    settle_pane(cx);
    let everywhere = differing(&pane_shown(&app, cx).0, &plain_pane);
    sharpen(100.0, &app, cx);
    settle_pane(cx);
    let (masked_pane, ..) = pane_shown(&app, cx);
    let edges = differing(&masked_pane, &plain_pane);
    assert!(edges > 0 && edges * 2 < everywhere, "masked: {edges} pixels sharpened, unmasked: {everywhere}");
    // The header switch turns the panel's work off and keeps its settings.
    let switch = cx.debug_bounds("detail-switch").expect("the panel switch");
    cx.simulate_click(switch.center(), Modifiers::default());
    settle_pane(cx);
    app.read_with(cx, |app, _| {
        let settings = app.photo().settings;
        assert!(!settings.detail_on && settings.get(Param::SharpenAmount) == 150.0);
        assert!(app.open_panels.contains(&crate::detail_panel::PANEL));
    });
    assert_eq!(last_step(&app, cx), ("Detail".to_string(), "Off".to_string()));
    assert!(pane_shown(&app, cx).0 == plain_pane && shown(&app, cx) == plain, "off: the photo is as it was");
    cx.simulate_click(switch.center(), Modifiers::default());
    settle_pane(cx);
    assert!(pane_shown(&app, cx).0 == masked_pane && app.read_with(cx, |app, _| app.photo().settings.detail_on));

    // ⌥ held while Masking moves: the photo and the preview show the mask instead.
    let masking = cx.debug_bounds("detail-masking").expect("the Masking slider");
    let alt = Modifiers { alt: true, ..Default::default() };
    cx.simulate_mouse_down(masking.center(), MouseButton::Left, Modifiers::default());
    settle(cx);
    assert!(!app.read_with(cx, |app, _| app.detail.mask_preview), "without ⌥ the photo stays");
    cx.simulate_modifiers_change(alt);
    assert!(app.read_with(cx, |app, _| app.alt_down));
    cx.simulate_mouse_move(point(masking.center().x + px(12.0), masking.center().y), Some(MouseButton::Left), alt);
    settle_pane(cx);
    let masking_value = app.read_with(cx, |app, _| {
        assert!(app.detail.mask_preview);
        app.photo().settings.get(Param::SharpenMasking)
    });
    assert!(masking_value > 0.0 && masking_value < 100.0, "the slider followed the pointer: {masking_value}");
    let mask = shown(&app, cx);
    assert!(grey(&mask) && grey(&pane_shown(&app, cx).0), "the mask is black and white");
    let (dark, light) = (mask.chunks_exact(4).filter(|p| p[1] < 40).count(), mask.chunks_exact(4).filter(|p| p[1] > 215).count());
    assert!(dark > 0 && light > 0, "held back in places ({dark}) and let through in others ({light})");
    // Letting go of ⌥ brings the photo back, with the slider still held.
    cx.simulate_modifiers_change(Modifiers::default());
    settle_pane(cx);
    assert!(!app.read_with(cx, |app, _| app.detail.mask_preview || app.alt_down));
    assert!(!grey(&shown(&app, cx)) && !grey(&pane_shown(&app, cx).0));
    cx.simulate_mouse_up(masking.center(), MouseButton::Left, Modifiers::default());
    settle(cx);

    // A drag in the preview looks elsewhere, still at 1:1; a scroll passing over it doesn't.
    let pane = cx.debug_bounds("detail-pane").expect("the 1:1 preview pane");
    drag(pane.center(), point(pane.center().x - px(80.0), pane.center().y - px(30.0)), cx);
    settle_pane(cx);
    let focus = app.read_with(cx, |app, cx| {
        let (focus, scale_factor) = (app.detail.pane.focus, app.detail.pane.scale_factor());
        // 80 points to the left is 80 screen points of the original further right.
        assert!(((focus.0 - 0.5) * 4800.0 - 80.0 * scale_factor).abs() <= 2.0, "{focus:?}");
        assert!(((focus.1 - 0.5) * 3200.0 - 30.0 * scale_factor).abs() <= 2.0, "{focus:?}");
        assert_eq!(app.detail.pane.viewport.read(cx).transform().scale, 1.0 / scale_factor);
        focus
    });
    let (_, moved, _) = pane_shown(&app, cx);
    assert!(moved.x as f32 <= focus.0 * 4800.0 && (moved.x + moved.w as i64) as f32 >= focus.0 * 4800.0);
    cx.simulate_event(gpui_pre::ScrollWheelEvent {
        position: pane.center(),
        delta: gpui_pre::ScrollDelta::Pixels(point(px(0.0), px(-12.0))),
        ..Default::default()
    });
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.detail.pane.focus), focus);
    // Reset puts the panel's sliders back.
    app.update(cx, |app, cx| {
        app.open_panels.retain(|panel| *panel != crate::detail_panel::PANEL);
        app.open_panels.push(crate::detail_panel::PANEL);
        app.reset_detail(cx);
    });
    settle(cx);
    assert!(app.read_with(cx, |app, _| Param::DETAIL.iter().all(|&p| app.photo().settings.get(p) == p.default_value())));
    assert_eq!(last_step(&app, cx), ("Detail".to_string(), "Reset".to_string()));

    // ------------------------------------------------------------ lens corrections and transform (L21)

    use crate::imaging::lens::UprightMode;
    let settings_of = |app: &Entity<Laika>, cx: &mut VisualTestContext| app.read_with(cx, |app, _| app.photo().settings);
    app.update(cx, |app, cx| {
        app.reset(cx);
        app.open_panels.retain(|panel| *panel != crate::detail_panel::PANEL);
        app.open_panels.push(crate::lens_panel::LENS_PANEL);
        cx.notify();
    });
    settle(cx);
    settle(cx);
    let plain = shown(&app, cx);
    // The boxes are real controls: a click turns profile corrections and chromatic aberration on.
    for (selector, label) in [("lens-profile", "Profile corrections"), ("lens-ca", "Remove chromatic aberration")] {
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no {selector}"));
        // The box itself is at the row's left end.
        cx.simulate_click(point(bounds.origin.x + px(8.0), bounds.center().y), Modifiers::default());
        settle(cx);
        assert_eq!(last_step(&app, cx), (label.to_string(), "On".to_string()));
    }
    let lens = settings_of(&app, cx).lens;
    assert!(lens.profile && lens.remove_ca && lens.on && lens.lens == 0);
    // A sample has no lens to look up, and says so.
    app.read_with(cx, |app, _| {
        let prepared = app.preview.prepared.as_ref().expect("a developed photo");
        assert!(prepared.profile(0).is_none() && prepared.source.shot.is_none());
    });
    // The manual sliders work on any photo; the header switch takes them away again.
    app.update(cx, |app, cx| {
        app.edit(cx, |photo| {
            photo.set_param(Param::LensDistortion, 60.0);
            photo.set_param(Param::LensVignetting, 80.0);
        })
    });
    settle(cx);
    let corrected = shown(&app, cx);
    assert_ne!(corrected, plain, "distortion and vignetting show");
    let switch = cx.debug_bounds("lens-switch").expect("the panel switch");
    cx.simulate_click(switch.center(), Modifiers::default());
    settle(cx);
    assert_eq!(last_step(&app, cx), ("Lens corrections".to_string(), "Off".to_string()));
    assert!(shown(&app, cx) == plain && !settings_of(&app, cx).lens.on);
    app.update(cx, |app, cx| {
        app.set_lens_on(true, cx);
        app.reset_lens(cx);
    });
    settle(cx);
    assert_eq!(last_step(&app, cx), ("Lens corrections".to_string(), "Reset".to_string()));
    let rested = settings_of(&app, cx);
    assert!(rested.lens == crate::imaging::lens::LensSettings::default() && rested.is_default());

    // Transform. Guided Upright: its tool takes drags on the photo as lines.
    app.update(cx, |app, cx| {
        app.open_panels.retain(|panel| *panel != crate::lens_panel::LENS_PANEL);
        app.open_panels.push(crate::lens_panel::TRANSFORM_PANEL);
        app.set_upright(UprightMode::Guided, cx);
    });
    settle(cx);
    let tool = cx.debug_bounds("guided-tool").expect("the Guided tool over the photo");
    let on_photo = |x: f32, y: f32| point(tool.origin.x + tool.size.width * x, tool.origin.y + tool.size.height * y);
    assert!(app.read_with(cx, |app, _| app.lens_panel.guided && app.photo().settings.transform.guides().is_empty()));
    // Two lines that lean together towards the top, as a building's sides do from below.
    let before = steps(&app, cx);
    drag(on_photo(0.30, 0.8), on_photo(0.36, 0.2), cx);
    assert_eq!(last_step(&app, cx), ("Guided Upright".to_string(), "1 line".to_string()));
    assert!(settings_of(&app, cx).transform.rectify.is_none(), "one line corrects nothing yet");
    assert_eq!(shown(&app, cx), plain);
    drag(on_photo(0.70, 0.8), on_photo(0.64, 0.2), cx);
    settle(cx);
    let transform = settings_of(&app, cx).transform;
    assert_eq!((transform.upright, transform.guides().len()), (UprightMode::Guided, 2));
    assert!(transform.rectify.pitch > 2.0 && transform.rectify.roll.abs() < 0.5, "{:?}", transform.rectify);
    assert_eq!((steps(&app, cx), last_step(&app, cx)), (before + 2, ("Guided Upright".to_string(), "2 lines".to_string())));
    assert_ne!(shown(&app, cx), plain, "the photo is stood up");
    // Stood up, the two lines are upright on the screen.
    let lines = app.read_with(cx, |app, cx| app.guides_on_screen(cx));
    for (a, b) in &lines {
        assert!(f32::from(a.x - b.x).abs() < 1.5 && f32::from(a.y - b.y).abs() > 50.0, "{a:?} to {b:?}");
    }
    // A short slip of the pointer is no line; a double-click on a line's end removes the line.
    drag(on_photo(0.5, 0.5), on_photo(0.505, 0.505), cx);
    assert_eq!(settings_of(&app, cx).transform.guides().len(), 2);
    let end = lines[1].0;
    cx.simulate_event(gpui_pre::MouseDownEvent { position: end, button: MouseButton::Left, click_count: 2, ..Default::default() });
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    settle(cx);
    let transform = settings_of(&app, cx).transform;
    assert!(transform.guides().len() == 1 && transform.rectify.is_none());
    assert_eq!(shown(&app, cx), plain);
    // Dragging an end of the line that is left moves it, without adding one.
    let line = app.read_with(cx, |app, cx| app.guides_on_screen(cx))[0];
    drag(line.1, point(line.1.x + px(20.0), line.1.y), cx);
    assert_eq!(settings_of(&app, cx).transform.guides().len(), 1);
    let moved = app.read_with(cx, |app, cx| app.guides_on_screen(cx))[0];
    assert!(f32::from(moved.1.x - line.1.x - px(20.0)).abs() < 1.5 && moved.0 == line.0, "{moved:?} from {line:?}");
    drag(on_photo(0.70, 0.8), on_photo(0.64, 0.2), cx);
    settle(cx);
    assert!(!settings_of(&app, cx).transform.rectify.is_none());

    // Constrain crop: a click pulls the crop in to what the correction leaves of the canvas.
    let panel = cx.debug_bounds("develop-panels").expect("scrollable Develop controls");
    let check_bounds = |cx: &mut VisualTestContext| cx.debug_bounds("transform-constrain").expect("Constrain crop");
    let check = check_bounds(cx);
    let delta = (panel.bottom() - check.center().y - px(12.0)).min(px(0.0));
    let scroll_panels = |cx: &mut VisualTestContext, delta| {
        cx.simulate_event(gpui_pre::ScrollWheelEvent {
            position: point(panel.right() - px(3.0), panel.center().y),
            delta: gpui_pre::ScrollDelta::Pixels(point(px(0.0), delta)),
            modifiers: Modifiers::default(),
            touch_phase: gpui_pre::TouchPhase::Moved,
        });
        settle(cx);
    };
    if delta != px(0.0) {
        scroll_panels(cx, delta);
    }
    let check = check_bounds(cx);
    let click = point(check.origin.x + px(8.0), check.center().y);
    assert!(panel.contains(&click), "the Constrain crop control is visible");
    assert!(settings_of(&app, cx).crop.is_full());
    cx.simulate_click(click, Modifiers::default());
    settle(cx);
    if delta != px(0.0) {
        scroll_panels(cx, -delta);
    }
    assert_eq!(last_step(&app, cx), ("Constrain crop".to_string(), "On".to_string()));
    let constrained = app.read_with(cx, |app, _| {
        let settings = app.photo().settings;
        assert!(settings.transform.constrain && !settings.crop.is_full() && settings.crop.is_inside(&app.crop_warp()));
        settings.crop
    });
    // A slider that shrinks the photo on its canvas takes the crop in with it.
    app.update(cx, |app, cx| {
        let (_, slider) = app.sliders.iter().find(|(param, _)| *param == Param::PerspScale).expect("the Scale slider").clone();
        slider.update(cx, |_, cx| cx.emit(mkit::precision_slider::ChangeRequested(70.0)));
    });
    settle(cx);
    app.read_with(cx, |app, _| {
        let settings = app.photo().settings;
        assert_eq!(settings.get(Param::PerspScale), 70.0);
        assert!(settings.crop.is_inside(&app.crop_warp()) && settings.crop.width() < constrained.width() * 0.8, "{:?}", settings.crop);
    });
    // Through all of that the loupe stayed fitted: the canvas changing shape under it (a
    // constrained crop is a smaller picture) is no zoom of the user's.
    assert!(app.read_with(cx, |app, _| app.zoom == crate::app::Zoom::Fit), "the loupe is still at Fit");
    // The header switch turns the transform off; the crop it constrained stays the photo's.
    let switch = cx.debug_bounds("transform-switch").expect("the panel switch");
    cx.simulate_click(switch.center(), Modifiers::default());
    settle(cx);
    assert_eq!(last_step(&app, cx), ("Transform".to_string(), "Off".to_string()));
    assert!(!settings_of(&app, cx).transform.on);

    // Upright from the photo runs in the background; a press on a mode starts it. A sample
    // either has lines to go by or says it hasn't: either way the panel comes to rest.
    app.update(cx, |app, cx| {
        app.set_transform_on(true, cx);
        app.reset_transform(cx);
        app.edit(cx, |photo| photo.settings.crop = crate::imaging::Crop::default());
    });
    settle(cx);
    assert_eq!(settings_of(&app, cx).transform, crate::imaging::lens::TransformSettings::default());
    assert!(cx.debug_bounds("guided-tool").is_none(), "Reset puts the Guided tool away");
    let row = cx.debug_bounds("upright-row-1").expect("Level, Vertical, Full");
    cx.simulate_click(point(row.origin.x + row.size.width * 0.5, row.center().y), Modifiers::default());
    settle(cx);
    settle(cx);
    app.read_with(cx, |app, _| {
        let transform = app.photo().settings.transform;
        assert!(app.lens_panel.analysing.is_none());
        if transform.upright == UprightMode::Vertical {
            assert_eq!((app.photo().history[0].label.as_str(), app.photo().history[0].value.as_str()), ("Upright", "Vertical"));
        } else {
            assert_eq!(transform.upright, UprightMode::Off);
        }
    });
    app.update(cx, |app, cx| app.reset_transform(cx));
    settle(cx);

    // ------------------------------------------------------------ profiles, effects, calibration (L22)

    use crate::imaging::effects::VignetteStyle;
    use crate::imaging::profile;
    app.update(cx, |app, cx| {
        app.reset(cx);
        app.open_panels.retain(|panel| *panel != crate::lens_panel::TRANSFORM_PANEL);
        app.basic_open = true;
        cx.notify();
    });
    settle(cx);
    settle(cx);
    let plain = shown(&app, cx);
    // Browse opens the browser, and the photo is drawn under every profile it can have.
    assert!(cx.debug_bounds("profile-name").is_some() && cx.debug_bounds("profile-browser").is_none());
    let browse = cx.debug_bounds("profile-browse").expect("Browse, in the Profile row of Basic");
    cx.simulate_click(browse.center(), Modifiers::default());
    for _ in 0..4 {
        settle(cx);
    }
    assert!(cx.debug_bounds("profile-browser").is_some());
    app.read_with(cx, |app, _| {
        assert!(!app.look.thumbs.camera, "a sample has no camera rendering");
        assert_eq!(app.photo().settings.profile, profile::DEFAULT);
    });
    assert!(cx.debug_bounds("profile-camera-note").is_some() && cx.debug_bounds("profile-all-camera").is_none());
    let tile = |id: &str, cx: &mut VisualTestContext| cx.debug_bounds(name(format!("profile-all-{id}"))).unwrap_or_else(|| panic!("no tile for {id}"));
    for info in profile::PROFILES.iter().filter(|info| info.id != profile::CAMERA) {
        tile(info.id, cx);
    }
    // Pointing at a profile shows it on the photo; moving off puts the photo back.
    let vivid = tile("vivid", cx);
    cx.simulate_mouse_move(point(vivid.center().x, vivid.origin.y + px(20.0)), None, Modifiers::default());
    settle(cx);
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.look.hover), Some("vivid"));
    let previewed = shown(&app, cx);
    assert_ne!(previewed, plain);
    assert_eq!(settings_of(&app, cx).profile, profile::DEFAULT, "pointing takes nothing");
    cx.simulate_mouse_move(point(px(300.0), px(300.0)), None, Modifiers::default());
    settle(cx);
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.look.hover.is_none()) && shown(&app, cx) == plain);
    // A click takes it: the look changes and not one slider moves.
    let before = steps(&app, cx);
    cx.simulate_click(point(vivid.center().x, vivid.origin.y + px(20.0)), Modifiers::default());
    cx.simulate_mouse_move(point(px(300.0), px(300.0)), None, Modifiers::default());
    settle(cx);
    settle(cx);
    let taken = settings_of(&app, cx);
    assert_eq!(taken.profile, "vivid");
    assert!(Param::ALL.iter().all(|&p| taken.get(p) == p.default_value()), "every slider is where it was");
    assert_eq!((steps(&app, cx), last_step(&app, cx)), (before + 1, ("Profile".to_string(), "Vivid".to_string())));
    assert_eq!(shown(&app, cx), previewed);
    // Amount fades it: half way is between the two.
    app.update(cx, |app, cx| {
        let (_, slider) = app.sliders.iter().find(|(param, _)| *param == Param::ProfileAmount).expect("the Amount slider").clone();
        slider.update(cx, |_, cx| cx.emit(mkit::precision_slider::ChangeRequested(50.0)));
    });
    settle(cx);
    let half = shown(&app, cx);
    assert!(half != plain && half != previewed && settings_of(&app, cx).get(Param::ProfileAmount) == 50.0);
    // The star keeps a profile as a favourite without taking it; favourites are listed first.
    let mono = tile("bw-red", cx);
    cx.simulate_click(point(mono.right() - px(12.0), mono.top() + px(12.0)), Modifiers::default());
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.presets.favourite_profiles.contains("bw-red")));
    assert_eq!(settings_of(&app, cx).profile, "vivid", "the star is not the thumbnail");
    assert!(cx.debug_bounds("profile-favourite-bw-red").is_some());
    // Taking another profile starts its Amount at 100 again.
    app.update(cx, |app, cx| app.set_profile("bw-red", cx));
    settle(cx);
    let mono = settings_of(&app, cx);
    assert!(mono.profile == "bw-red" && mono.get(Param::ProfileAmount) == 100.0 && !mono.bw);
    assert!(grey(&shown(&app, cx)), "a black & white profile, with the Treatment still Color");
    app.update(cx, |app, cx| {
        app.toggle_favourite_profile("bw-red", cx);
        app.toggle_profile_browser(cx);
        app.reset(cx);
    });
    settle(cx);
    assert!(cx.debug_bounds("profile-browser").is_none() && shown(&app, cx) == plain);

    // Effects: the vignette's style and shape, grain, and the header switch.
    app.update(cx, |app, cx| {
        app.basic_open = false;
        app.effects_open = true;
        app.edit(cx, |photo| photo.set_param(Param::Vignette, -60.0));
    });
    settle(cx);
    let painted = shown(&app, cx);
    assert_ne!(painted, plain);
    app.update(cx, |app, cx| app.set_vignette_style(VignetteStyle::HighlightPriority, cx));
    settle(cx);
    assert_eq!(last_step(&app, cx), ("Vignette style".to_string(), "Highlight priority".to_string()));
    let exposed = shown(&app, cx);
    assert!(exposed != painted && cx.debug_bounds("vignette-style").is_some());
    app.update(cx, |app, cx| {
        app.edit(cx, |photo| {
            photo.set_param(Param::VignetteFeather, 10.0);
            photo.set_param(Param::GrainAmount, 60.0);
        })
    });
    settle(cx);
    assert_ne!(shown(&app, cx), exposed);
    let switch = cx.debug_bounds("effects-switch").expect("the panel switch");
    cx.simulate_click(switch.center(), Modifiers::default());
    settle(cx);
    assert_eq!(last_step(&app, cx), ("Effects".to_string(), "Off".to_string()));
    assert!(shown(&app, cx) == plain && settings_of(&app, cx).get(Param::GrainAmount) == 60.0);
    app.update(cx, |app, cx| {
        app.set_effects_on(true, cx);
        app.reset_effects(cx);
    });
    settle(cx);
    let rested = settings_of(&app, cx);
    assert!(rested.is_default() && rested.effects.style == VignetteStyle::default());
    assert_eq!(last_step(&app, cx), ("Effects".to_string(), "Reset".to_string()));

    // Calibration: the primaries move colour, the switch takes it away, Reset puts it back.
    app.update(cx, |app, cx| {
        app.effects_open = false;
        app.open_panels.push(crate::look_panels::CALIBRATION_PANEL);
        app.edit(cx, |photo| {
            photo.set_param(Param::CalBlueHue, 70.0);
            photo.set_param(Param::CalShadowTint, 40.0);
        });
    });
    settle(cx);
    assert!(cx.debug_bounds("process-version").is_some());
    assert_ne!(shown(&app, cx), plain);
    let switch = cx.debug_bounds("calibration-switch").expect("the panel switch");
    cx.simulate_click(switch.center(), Modifiers::default());
    settle(cx);
    assert_eq!(last_step(&app, cx), ("Calibration".to_string(), "Off".to_string()));
    assert_eq!(shown(&app, cx), plain);
    app.update(cx, |app, cx| {
        app.set_calibration_on(true, cx);
        app.reset_calibration(cx);
    });
    settle(cx);
    assert!(settings_of(&app, cx).is_default());

    // ------------------------------------------------------------ white balance picker and Auto (L23)

    use crate::imaging::white::Pick;
    app.update(cx, |app, cx| {
        app.reset(cx);
        app.open_panels.retain(|panel| *panel != crate::look_panels::CALIBRATION_PANEL);
        app.set_zoom(crate::app::Zoom::Fit, cx);
    });
    settle(cx);
    settle(cx);
    // The spot nearest to grey that is neither dark nor bright, well inside the photo.
    let balanced = shown(&app, cx);
    let (w, h) = app.read_with(cx, |app, _| {
        let size = app.loupe.image.borrow().as_ref().unwrap().size(0);
        (i32::from(size.width) as usize, i32::from(size.height) as usize)
    });
    let block = |bgra: &[u8], (x, y): (usize, usize)| {
        let mut sum = [0.0f32; 3];
        for dy in 0..5 {
            for dx in 0..5 {
                let at = ((y + dy - 2) * w + x + dx - 2) * 4;
                sum = [sum[0] + bgra[at + 2] as f32, sum[1] + bgra[at + 1] as f32, sum[2] + bgra[at] as f32];
            }
        }
        sum.map(|c| c / 25.0)
    };
    let spread = |rgb: [f32; 3]| rgb[0].max(rgb[1]).max(rgb[2]) - rgb[0].min(rgb[1]).min(rgb[2]);
    let spot = (h / 5..h * 4 / 5)
        .step_by(7)
        .flat_map(|y| (w / 5..w * 4 / 5).step_by(7).map(move |x| (x, y)))
        .filter(|&at| (70.0..190.0).contains(&block(&balanced, at)[1]))
        .min_by(|&a, &b| spread(block(&balanced, a)).total_cmp(&spread(block(&balanced, b))))
        .expect("a mid-tone somewhere in the photo");
    // Where that pixel is in the window.
    let on_screen = |at: (usize, usize), app: &Entity<Laika>, cx: &mut VisualTestContext| {
        app.read_with(cx, |app, cx| {
            let bounds = app.loupe.bounds.get().expect("the loupe is laid out");
            let transform = app.loupe.live_transform(bounds.size).unwrap_or_else(|| app.viewport.read(cx).transform());
            let screen = transform.world_to_screen(point(at.0 as f32 + 0.5, at.1 as f32 + 0.5));
            point(bounds.origin.x + px(screen.x), bounds.origin.y + px(screen.y))
        })
    };
    let readout = |app: &Entity<Laika>, cx: &mut VisualTestContext| app.read_with(cx, |app, _| app.loupe.picker.borrow().clone());
    // Give the photo a cast for the picker to take off.
    app.update(cx, |app, cx| {
        app.edit(cx, |photo| {
            photo.set_param(Param::Temp, 34.0);
            photo.set_param(Param::Tint, -16.0);
        })
    });
    settle(cx);
    settle(cx);
    let cast = shown(&app, cx);
    assert!(
        (block(&cast, spot)[2] - block(&balanced, spot)[2]).abs() > 12.0,
        "the cast shows at the spot: {:?} to {:?}",
        block(&balanced, spot),
        block(&cast, spot)
    );
    let with_cast = settings_of(&app, cx);
    let before = steps(&app, cx);

    // W takes the picker out: its options show under the photo, and the viewport reports the pointer.
    assert!(cx.debug_bounds("white-picker-bar").is_none());
    cx.simulate_keystrokes("w");
    settle(cx);
    app.read_with(cx, |app, cx| {
        assert!(app.picker.on && app.viewport.read(cx).reports_pointer());
        assert!(app.loupe.picker.borrow().is_none(), "nothing is read until the pointer is on the photo");
    });
    assert!(cx.debug_bounds("white-picker-bar").is_some());
    // Over the spot, the loupe has the pixels around it and the Temp and Tint a click would set.
    let place = on_screen(spot, &app, cx);
    cx.simulate_mouse_move(place, None, Modifiers::default());
    settle(cx);
    settle(cx);
    let read = readout(&app, cx).expect("a readout under the pointer");
    assert_eq!((read.at, read.size, read.cells.len()), (spot, 5, 121));
    assert!(read.cells.iter().all(Option::is_some), "the spot is well inside the photo");
    let shown_there = block(&cast, spot).map(|c| c / 255.0 * 100.0);
    assert!((0..3).all(|c| (read.shown[c] - shown_there[c]).abs() < 0.05), "{:?} against {shown_there:?}", read.shown);
    let Pick::White { temp, tint } = read.pick else { panic!("a mid-tone can be read: {:?}", read.pick) };
    assert!(temp < 34.0 && read.text.contains(" K") && read.text.contains("Tint"), "{temp}, {tint}: {}", read.text);
    // The Navigator shows the photo as the click would leave it. Nothing is edited yet.
    assert!(app.read_with(cx, |app, _| app.navigator_preview().is_some()));
    assert_eq!((settings_of(&app, cx), steps(&app, cx)), (with_cast, before));
    // The 3 × 3 block is asked for from the bar.
    let size = cx.debug_bounds("white-picker-size").expect("the sample size control");
    cx.simulate_click(point(size.left() + size.size.width * 0.25, size.center().y), Modifiers::default());
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.picker.size), 3);
    cx.simulate_mouse_move(place, None, Modifiers::default());
    settle(cx);
    assert_eq!(readout(&app, cx).expect("still over the spot").size, 3);
    // Off the photo there is nothing to read.
    let panel = cx.debug_bounds("wb-picker").expect("the pipette, in the panel beside the photo").center();
    cx.simulate_mouse_move(panel, None, Modifiers::default());
    settle(cx);
    assert!(readout(&app, cx).is_none(), "the pointer left the photo");
    assert!(app.read_with(cx, |app, _| app.navigator_preview().is_none()));

    // Escape puts the tool away without an edit.
    cx.simulate_mouse_move(place, None, Modifiers::default());
    settle(cx);
    assert!(readout(&app, cx).is_some());
    cx.simulate_keystrokes("escape");
    settle(cx);
    app.read_with(cx, |app, cx| {
        assert!(!app.picker.on && !app.viewport.read(cx).reports_pointer());
        assert!(app.loupe.picker.borrow().is_none() && app.navigator_preview().is_none());
        assert_eq!(app.module, Module::Develop, "Escape went to the picker, not past it");
    });
    assert!(cx.debug_bounds("white-picker-bar").is_none());
    assert_eq!((settings_of(&app, cx), steps(&app, cx)), (with_cast, before), "Escape edits nothing");

    // The pipette in Basic takes it out again; a click on the spot makes the spot grey, as one
    // history step, and (Auto dismiss) puts the tool away. The click doesn't zoom.
    let pipette = cx.debug_bounds("wb-picker").expect("the pipette beside the White balance menu");
    cx.simulate_click(pipette.center(), Modifiers::default());
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.picker.on));
    app.update(cx, |app, cx| {
        app.picker.size = 5;
        cx.notify();
    });
    cx.simulate_mouse_move(place, None, Modifiers::default());
    settle(cx);
    let Some(Pick::White { temp, tint }) = readout(&app, cx).map(|r| r.pick) else { panic!("a readout") };
    cx.simulate_click(place, Modifiers::default());
    settle(cx);
    settle(cx);
    app.read_with(cx, |app, _| {
        let photo = app.photo();
        assert_eq!((photo.settings.get(Param::Temp), photo.settings.get(Param::Tint)), (temp, tint));
        assert_eq!(photo.history.len(), before + 1, "one step");
        assert_eq!(photo.history[0].label, "White balance");
        assert!(photo.history[0].value.contains(" K, Tint "), "{}", photo.history[0].value);
        assert!(!app.picker.on, "Auto dismiss");
        assert_eq!(app.zoom, crate::app::Zoom::Fit, "the click went to the picker");
    });
    let picked = shown(&app, cx);
    let there = block(&picked, spot);
    assert!(spread(there) <= 3.0, "the spot is grey now: {there:?} (it was {:?})", block(&cast, spot));

    // With Auto dismiss off the tool stays for another click, each its own step.
    let dismiss = cx.debug_bounds("white-picker-dismiss");
    assert!(dismiss.is_none(), "the bar went with the tool");
    cx.simulate_keystrokes("w");
    settle(cx);
    let dismiss = cx.debug_bounds("white-picker-dismiss").expect("Auto dismiss, in the bar");
    cx.simulate_click(point(dismiss.left() + px(8.0), dismiss.center().y), Modifiers::default());
    settle(cx);
    assert!(!app.read_with(cx, |app, _| app.picker.auto_dismiss));
    let other = (spot.0 + 40, spot.1 + 25);
    let elsewhere = on_screen(other, &app, cx);
    cx.simulate_mouse_move(elsewhere, None, Modifiers::default());
    settle(cx);
    let moved = readout(&app, cx).expect("a readout at the second place");
    cx.simulate_click(elsewhere, Modifiers::default());
    settle(cx);
    settle(cx);
    app.read_with(cx, |app, _| {
        assert!(app.picker.on, "the tool stays");
        let changed = matches!(moved.pick, Pick::White { temp: t, tint: n } if (t, n) != (temp, tint));
        assert_eq!(app.photo().history.len(), before + 1 + usize::from(changed));
        // The loupe shows the photo as the click left it.
        let now = app.loupe.picker.borrow().clone().expect("the pointer is still on the photo");
        assert!(!changed || now.cells != moved.cells);
    });
    // Another tool takes the picker's place.
    cx.simulate_keystrokes("r");
    settle(cx);
    app.read_with(cx, |app, _| assert!(app.crop_tool.is_some() && !app.picker.on));
    // A corner dragged inward takes the crop in with it, and the photo stays where it is: the
    // drag is the crop tool's, not the viewport's to pan with.
    {
        let (rect, canvas) = app.read_with(cx, |app, _| {
            assert!(app.photo().settings.crop.is_full());
            let (rect, _, canvas) = app.crop_on_screen().expect("the crop on screen");
            (rect, canvas)
        });
        let corner = rect.bottom_right();
        let to = point(corner.x - rect.size.width * 0.25, corner.y - rect.size.height * 0.5);
        cx.simulate_mouse_down(corner, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(point(corner.x - px(10.0), corner.y - px(10.0)), Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        settle(cx);
        app.update(cx, |app, cx| {
            let crop = app.photo().settings.crop;
            assert!((crop.right - 0.75).abs() < 0.02 && (crop.bottom - 0.5).abs() < 0.02, "the corner went where it was dragged: {crop:?}");
            assert_eq!((crop.left, crop.top), (0.0, 0.0), "and the other corner stayed");
            let (_, _, now) = app.crop_on_screen().expect("the crop on screen");
            assert_eq!(now, canvas, "the photo didn't move under the drag");
            assert!(app.crop_tool.is_some(), "nor did the press zoom in");
            app.reset_crop(cx);
        });
        settle(cx);
    }
    cx.simulate_keystrokes("w");
    settle(cx);
    app.read_with(cx, |app, _| assert!(app.crop_tool.is_none() && app.picker.on, "and the picker takes the crop tool's"));
    cx.simulate_keystrokes("w");
    settle(cx);
    assert!(!app.read_with(cx, |app, _| app.picker.on), "W again puts it away");

    // Auto white balance (⇧⌘U) reads the whole photo, as one step; ⌘U is Auto tone.
    app.update(cx, |app, cx| {
        app.edit(cx, |photo| {
            photo.set_param(Param::Temp, 34.0);
            photo.set_param(Param::Tint, -16.0);
        })
    });
    settle(cx);
    let before = steps(&app, cx);
    cx.simulate_keystrokes("secondary-shift-u");
    settle(cx);
    assert_eq!(last_step(&app, cx), ("White balance".to_string(), "Auto".to_string()));
    let auto = settings_of(&app, cx);
    assert!(steps(&app, cx) == before + 1 && auto.get(Param::Temp) < 34.0, "Auto took warmth off: {}", auto.get(Param::Temp));
    assert_eq!(auto.with(&[(Param::Temp, 34.0), (Param::Tint, -16.0)]), with_cast, "only Temp and Tint moved");
    cx.simulate_keystrokes("secondary-u");
    settle(cx);
    assert_eq!(last_step(&app, cx).0, "Auto tone");

    // ------------------------------------------------------------ smart previews (L28)

    use crate::smart_preview::{Proxies, Status};
    // Let the tile workers' threads report, then take it in.
    let settle_slow = |cx: &mut VisualTestContext| {
        for _ in 0..3 {
            std::thread::sleep(std::time::Duration::from_millis(60));
            settle(cx);
        }
    };
    let shown = |app: &Entity<Laika>, cx: &mut VisualTestContext| {
        app.read_with(cx, |app, _| app.loupe.image.borrow().as_ref().map(|image| image.as_bytes(0).unwrap().to_vec()))
    };
    let brightness = |bytes: &[u8]| bytes.iter().map(|&b| b as u64).sum::<u64>() as f64 / bytes.len() as f64;
    let status = |app: &Entity<Laika>, cx: &mut VisualTestContext| app.read_with(cx, |app, _| app.smart.status);

    // A real photo on a "drive" that will go away, larger than a smart preview.
    let drive = dir.join("drive");
    std::fs::create_dir_all(&drive).unwrap();
    let frame = drive.join("frame.jpg");
    image::RgbImage::from_fn(3000, 2000, |x, y| image::Rgb([(x / 12) as u8, (y / 8) as u8, 40 + ((x / 60 + y / 60) % 2 * 90) as u8]))
        .save(&frame)
        .unwrap();
    let origin = crate::catalog::Origin::File { path: frame.clone() };
    // The app pointed the store at the folder beside its catalog when the catalog opened.
    let proxies = Proxies::current().expect("a catalog is open");
    assert_eq!(proxies.path_of(&origin).unwrap().parent(), Some(dir.join("catalog Smart Previews").as_path()));

    // Import it with "Build smart previews" ticked: off until asked for, then remembered.
    app.update(cx, |app, cx| {
        app.set_module(Module::Library, cx);
        app.open_import_with(vec![frame.clone()], cx);
    });
    settle(cx);
    settle(cx);
    let sheet = app.read_with(cx, |app, _| app.import_dialog.as_ref().expect("the import sheet").1.clone());
    let saved_options = |app: &Entity<Laika>, cx: &mut VisualTestContext| {
        app.read_with(cx, |app, _| crate::save::lock(app.db.as_ref().unwrap()).meta("import_options").unwrap_or_default())
    };
    assert!(!saved_options(&app, cx).contains("\"smart_previews\":true"));
    let checkbox = cx.debug_bounds("import-smart-previews").expect("the import sheet offers Build smart previews");
    cx.simulate_click(point(checkbox.left() + px(8.0), checkbox.center().y), Modifiers::default());
    settle(cx);
    sheet.update(cx, |sheet, cx| sheet.start(cx));
    let imported = |app: &Laika| app.catalog.photos().iter().find(|p| p.name == "frame.jpg").map(|p| p.id);
    for _ in 0..300 {
        cx.executor().advance_clock(std::time::Duration::from_millis(100));
        cx.run_until_parked();
        if app.read_with(cx, |app, _| imported(app).is_some() && app.smart.running == 0) {
            break;
        }
    }
    let photo = app.read_with(cx, |app, _| imported(app).expect("the photo was imported"));
    assert!(saved_options(&app, cx).contains("\"smart_previews\":true"), "the choice is kept with the import options");
    assert!(proxies.has(&origin), "the import built its smart preview, in the background");
    let size = proxies.total_size();
    assert!((1..1_500_000).contains(&size), "{size} bytes");
    app.update(cx, |app, cx| app.close_import(cx));
    settle(cx);

    // The thumbnail's menu: Create virtual copy, Build smart previews, Discard smart previews.
    assert_eq!(app.read_with(cx, |app, _| (app.module, app.selected)), (Module::Library, photo));
    right_click(format!("grid-cell-{photo}"), cx);
    choose(0, 2, cx);
    assert!(!proxies.has(&origin) && proxies.total_size() == 0, "Discard smart previews removes it");
    right_click(format!("grid-cell-{photo}"), cx);
    choose(0, 1, cx);
    assert!(proxies.has(&origin), "Build smart previews makes it again");
    assert_eq!(app.read_with(cx, |app, _| app.smart.running), 0);

    // With the original there it is what is edited, and a smart preview stands by. (Seen from
    // the Library: in Develop the tile workers would open the original on threads of their
    // own, which a headless test's scheduler can't follow.)
    settle(cx);
    assert_eq!(status(&app, cx), Some((photo, Status::OriginalAndPreview)));
    let from_original = shown(&app, cx).expect("the original developed");
    assert_eq!(app.read_with(cx, |app, _| app.preview_error.clone()), None);

    // The drive goes. Coming back to the photo, it still develops, from the smart preview.
    std::fs::remove_file(&frame).unwrap();
    let elsewhere = app.read_with(cx, |app, _| app.catalog.photos()[0].id);
    app.update(cx, |app, cx| app.select(elsewhere, cx));
    settle(cx);
    assert_eq!(status(&app, cx), Some((elsewhere, Status::Original)), "a sample photo has no file to lose");
    app.update(cx, |app, cx| app.select(photo, cx));
    settle(cx);
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.preview_error.clone()), None, "the smart preview stands in");
    assert_eq!(status(&app, cx), Some((photo, Status::Preview)));
    let from_preview = shown(&app, cx).expect("the loupe has a picture");
    assert_eq!(from_preview.len(), from_original.len(), "the same size of preview");
    let gap = from_preview.iter().zip(&from_original).map(|(a, b)| a.abs_diff(*b) as u64).sum::<u64>() as f64 / from_preview.len() as f64;
    assert!(gap < 3.0, "and the same picture, within what a smart preview keeps: {gap:.2}");
    // The preview knows how it compares to the original, for sharpening and grain.
    let scale = app.read_with(cx, |app, _| app.preview.prepared.as_ref().unwrap().source.scale);
    let width = app.read_with(cx, |app, _| app.preview.prepared.as_ref().unwrap().source.width);
    assert!((scale - width as f32 / 3000.0).abs() < 1e-3, "scale {scale} at {width} px");

    // Develop says what is being edited, under the histogram.
    app.update(cx, |app, cx| app.set_module(Module::Develop, cx));
    settle(cx);
    assert!(cx.debug_bounds("source-status").is_some(), "the line under the histogram");
    assert_eq!(status(&app, cx).map(|(_, status)| status.label()), Some("Smart preview"));
    assert_eq!(shown(&app, cx), Some(from_preview.clone()), "the same develop as the Library showed");

    // It can be edited.
    app.update(cx, |app, cx| app.edit(cx, |photo| photo.set_param(Param::Exposure, 1.0)));
    settle(cx);
    let brighter = shown(&app, cx).expect("still a picture");
    assert!(brightness(&brighter) > brightness(&from_preview) + 10.0, "Exposure +1 shows");
    assert_eq!(status(&app, cx), Some((photo, Status::Preview)));

    // 1:1 has no original to read tiles from: the preview shows enlarged, quietly.
    app.update(cx, |app, cx| app.set_zoom(crate::app::Zoom::Ratio(1), cx));
    settle_slow(cx);
    app.read_with(cx, |app, _| {
        let layer = app.loupe.layer.borrow();
        assert!(layer.full.is_none() && layer.tiles.is_empty(), "no full-resolution tiles without the original");
        assert!(app.preview_error.is_none() && app.loupe.image.borrow().is_some());
    });
    app.update(cx, |app, cx| app.set_zoom(crate::app::Zoom::Fit, cx));
    settle(cx);

    // It exports, at the smart preview's size, and the report counts it.
    let out = dir.join("out-smart");
    let settings = crate::export::ExportSettings { folder: out.clone(), ..Default::default() };
    let item = app.read_with(cx, |app, _| crate::export::Item::of(app.catalog.photo(photo)));
    let report = crate::export::run(&settings, &[item], &crate::export::Progress::default());
    assert_eq!((report.written.len(), report.from_smart_previews, report.failed.len()), (1, 1, 0), "{:?}", report.failed);
    let exported = image::open(&report.written[0]).unwrap();
    assert_eq!((exported.width(), exported.height()), (2560, 1707), "no larger than the smart preview");
    // A photo whose original is there isn't counted.
    let item = app.read_with(cx, |app, _| crate::export::Item::of(app.catalog.photo(elsewhere)));
    let settings = crate::export::ExportSettings { resize: Some(crate::imaging::output::Resize::LongEdge(200)), ..settings };
    let report = crate::export::run(&settings, &[item], &crate::export::Progress::default());
    assert_eq!((report.written.len(), report.from_smart_previews), (1, 0));

    // Discarding it leaves nothing to edit from, and the photo says so.
    app.update(cx, |app, cx| app.discard_smart_previews(vec![photo], cx));
    settle(cx);
    settle(cx);
    assert!(!proxies.has(&origin));
    assert_eq!(status(&app, cx), Some((photo, Status::Missing)));
    app.read_with(cx, |app, _| {
        assert!(
            app.preview_error.as_ref().is_some_and(|error| error.contains("Couldn't find “frame.jpg”") && error.contains("Locate missing photo")),
            "{:?}", app.preview_error,
        );
        assert!(app.loupe.image.borrow().is_none());
    });
    // The edit made from the smart preview is in the catalog all the same.
    assert_eq!(app.read_with(cx, |app, _| app.catalog.photo(photo).settings.get(Param::Exposure)), 1.0);

    // ------------------------------------------------------------ the Library filter bar (L32)

    use crate::catalog::{Flag, Source};
    use crate::filter::{Column, ColumnKind, Compare, LibraryFilter};
    let iceland = Source::Folder("2026-09 Iceland".into());
    app.update(cx, |app, cx| {
        app.set_module(Module::Library, cx);
        app.set_library_view(crate::app::LibraryView::Grid, cx);
        app.set_filter(LibraryFilter::default(), cx);
        app.set_source(iceland.clone(), cx);
        // Photos on both sides of everything the example asks for: the shoot's masters, by
        // their apertures (ƒ/8, ƒ/5.6, ƒ/11, ƒ/4, ƒ/2.8 and ƒ/8 again).
        let masters: Vec<usize> = app.visible_photos().into_iter().filter(|&id| !app.catalog.photo(id).is_virtual_copy()).collect();
        let by_aperture = |aperture: &str, nth: usize| masters.iter().copied().filter(|&id| app.catalog.photo(id).exif.aperture == aperture).nth(nth).expect("a photo at that aperture");
        let chosen = [
            (by_aperture("ƒ/8", 0), 5, Flag::Picked, false),
            (by_aperture("ƒ/5.6", 0), 4, Flag::Picked, false),
            (by_aperture("ƒ/11", 0), 5, Flag::Picked, false),
            (by_aperture("ƒ/4", 0), 4, Flag::Unflagged, false),
            (by_aperture("ƒ/2.8", 0), 3, Flag::Picked, false),
            (by_aperture("ƒ/8", 1), 5, Flag::Picked, true),
        ];
        for (id, rating, flag, other_lens) in chosen {
            let photo = app.catalog.photo_mut(id);
            (photo.rating, photo.flag) = (rating, flag);
            if other_lens {
                photo.exif.lens = "70–200 mm ƒ/2.8".into();
            }
        }
        cx.notify();
    });
    settle(cx);
    let shown_ids = |app: &Entity<Laika>, cx: &mut VisualTestContext| app.read_with(cx, |app, _| app.visible_photos());
    let everything = shown_ids(&app, cx);
    let click = |selector: &str, cx: &mut VisualTestContext| {
        settle(cx);
        let bounds = cx.debug_bounds(name(selector.to_string())).unwrap_or_else(|| panic!("no element {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    // The example by hand: four stars or more, picked, the 24–70, ƒ/8 or wider.
    let by_hand: Vec<usize> = app.read_with(cx, |app, _| {
        everything
            .iter()
            .copied()
            .filter(|&id| {
                let p = app.catalog.photo(id);
                let aperture: f32 = p.exif.aperture.trim_start_matches("ƒ/").parse().unwrap_or(99.0);
                p.rating >= 4 && p.picked() && p.exif.lens.starts_with("24–70") && aperture <= 8.0
            })
            .collect()
    });
    assert!(by_hand.len() >= 2 && by_hand.len() < everything.len(), "{by_hand:?}");

    // Nothing is on to begin with: only the first row shows.
    assert!(cx.debug_bounds("filter-bar").is_some() && cx.debug_bounds("filter-attribute-row").is_none());
    // Attribute: a click on the fourth star is four or more, and Picked beside it.
    click("filter-attribute", cx);
    assert!(cx.debug_bounds("filter-attribute-row").is_some());
    click("filter-star-4", cx);
    click("filter-flag-0", cx);
    app.read_with(cx, |app, _| {
        assert!(app.filter.attribute_on && app.filter.stars == 4 && app.filter.compare == Compare::AtLeast && app.filter.flags == [true, false, false]);
        assert!(app.visible_photos().iter().all(|&id| app.catalog.photo(id).rating >= 4 && app.catalog.photo(id).picked()));
    });
    // Metadata: the columns come with their values and counts. With Lens and Aperture
    // listed, a click on the lens, then a click on ƒ/2.8 and a Shift-click on ƒ/8.
    click("filter-metadata", cx);
    assert!(cx.debug_bounds("filter-metadata-row").is_some() && cx.debug_bounds("filter-column-3").is_some(), "four columns to begin with");
    app.update(cx, |app, cx| app.change_filter(cx, |f| f.columns = vec![Column::new(ColumnKind::Lens), Column::new(ColumnKind::Aperture)]));
    settle(cx);
    settle(cx);
    assert!(cx.debug_bounds("filter-column-1").is_some() && cx.debug_bounds("filter-column-2").is_none());
    click("virtual-list-row-24–70 mm ƒ/2.8", cx);
    click("virtual-list-row-ƒ/2.8", cx);
    settle(cx);
    let last = cx.debug_bounds("virtual-list-row-ƒ/8").expect("the ƒ/8 row").center();
    cx.simulate_click(last, Modifiers { shift: true, ..Modifiers::default() });
    settle(cx);
    app.read_with(cx, |app, _| {
        assert_eq!(app.filter.columns[0].selected.iter().map(String::as_str).collect::<Vec<_>>(), ["24–70 mm ƒ/2.8"]);
        // The column lists what the stars, the flag and the lens let through, so the range
        // from ƒ/2.8 to ƒ/8 is the apertures left: the ƒ/4 photo isn't picked.
        let chosen: Vec<&str> = app.filter.columns[1].selected.iter().map(String::as_str).collect();
        assert_eq!(chosen, ["ƒ/2.8", "ƒ/5.6", "ƒ/8"]);
    });
    assert_eq!(shown_ids(&app, cx), by_hand, "the example's photos, and only those");
    let example = app.read_with(cx, |app, _| app.filter.clone());
    // Saved under a name (typed into the dialog), it is kept in a file beside the catalog.
    app.update(cx, |app, cx| app.ask_filter_preset_name(cx));
    settle(cx);
    cx.simulate_input("Keepers on the 24–70");
    cx.simulate_keystrokes("enter");
    settle(cx);
    app.read_with(cx, |app, _| {
        assert!(app.history_dialog.is_none(), "Enter saves");
        assert_eq!(app.filter_bar.presets.current(&app.filter).as_deref(), Some("Keepers on the 24–70"));
    });
    let stored = crate::filter::FilterPresets::load(&crate::filter::presets_path());
    assert_eq!(stored.user.len(), 1);
    assert_eq!(stored.user[0].filter, example);

    // None lets everything through and forgets nothing; then the preset is two clicks: the
    // menu, and its name in it (after "Custom filter" and "Save…", before the built-in ones).
    click("filter-none", cx);
    assert_eq!(shown_ids(&app, cx), everything);
    assert!(cx.debug_bounds("filter-attribute-row").is_none() && cx.debug_bounds("filter-metadata-row").is_none());
    click("filter-preset", cx);
    click("mkit-select-option-2", cx);
    assert_eq!(shown_ids(&app, cx), by_hand, "two clicks bring the example back");
    assert_eq!(app.read_with(cx, |app, _| app.filter.clone()), example);

    // Unlocked, a filter belongs to its source: another source starts with nothing on, and
    // coming back finds it again. Locked, it goes along.
    app.update(cx, |app, cx| app.set_source(Source::All, cx));
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.filter.is_off()), "the other source has its own filter, with nothing on");
    assert_eq!(shown_ids(&app, cx).len(), app.read_with(cx, |app, _| app.catalog.count(&Source::All)));
    app.update(cx, |app, cx| app.set_source(iceland.clone(), cx));
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.filter.clone()), example);
    click("filter-lock", cx);
    assert!(app.read_with(cx, |app, _| app.filter_bar.lock));
    app.update(cx, |app, cx| app.set_source(Source::All, cx));
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.filter.clone()), example, "locked: the same filter on another source");
    app.update(cx, |app, cx| app.set_source(iceland.clone(), cx));
    click("filter-lock", cx);

    // ⌘L switches the filters off and on again as they were.
    cx.simulate_keystrokes("secondary-l");
    settle(cx);
    assert_eq!(shown_ids(&app, cx), everything);
    cx.simulate_keystrokes("secondary-l");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.filter.clone()), example);
    // ⌘F is the Text mode, and what is typed narrows by it.
    click("filter-none", cx);
    cx.simulate_keystrokes("secondary-f");
    settle(cx);
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.filter.text_on) && cx.debug_bounds("filter-text-row").is_some());
    let search = app.read_with(cx, |app, _| app.search.clone());
    assert!(cx.update(|window, cx| gpui_pre::Focusable::focus_handle(search.read(cx), cx).is_focused(window)), "the search field is ready to type in");
    cx.simulate_input("aurora");
    // The field waits a moment after the last key before it asks.
    cx.executor().advance_clock(std::time::Duration::from_millis(300));
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.filter.text.clone()), "aurora");
    app.read_with(cx, |app, _| {
        let found = app.visible_photos();
        assert!(!found.is_empty() && found.len() < everything.len());
        assert!(found.iter().all(|&id| app.catalog.photo(id).keywords.iter().any(|k| k == "aurora")));
    });
    // The catalog keeps the filter; one stored by the old five-way control is still read.
    app.update(cx, |app, cx| app.apply_ui_state(Some(&serde_json::json!({ "module": "library", "filter": "rated" })), cx));
    settle(cx);
    app.read_with(cx, |app, _| {
        assert!(app.filter.attribute_on && app.filter.stars == 3 && !app.filter.text_on);
        assert!(app.visible_photos().iter().all(|&id| app.catalog.photo(id).rating >= 3));
    });
    app.update(cx, |app, cx| app.set_filter(LibraryFilter::default(), cx));
    settle(cx);

    // ------------------------------------------------------------ collections, sets and the target (L33)

    let col_settle = |cx: &mut VisualTestContext| {
        settle(cx);
        settle(cx);
    };
    let col_click = |selector: String, cx: &mut VisualTestContext| {
        settle(cx);
        let bounds = cx.debug_bounds(name(selector.clone())).unwrap_or_else(|| panic!("no element {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    // Press on one element, carry it to another and let go: one gesture.
    let col_drag = |from: String, to: String, cx: &mut VisualTestContext| {
        settle(cx);
        let start = cx.debug_bounds(name(from.clone())).unwrap_or_else(|| panic!("no element {from}")).center();
        let end = cx.debug_bounds(name(to.clone())).unwrap_or_else(|| panic!("no element {to}")).center();
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(point(start.x + px(6.0), start.y + px(6.0)), Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_move(point((start.x + end.x) / 2.0, (start.y + end.y) / 2.0), Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        settle(cx);
    };
    let col_named = |app: &Entity<Laika>, wanted: &str, cx: &mut VisualTestContext| {
        app.read_with(cx, |app, _| app.catalog.collections.iter().find(|c| c.name == wanted).map(|c| c.id.clone())).unwrap_or_else(|| panic!("no collection {wanted}"))
    };
    app.update(cx, |app, cx| {
        app.set_module(Module::Library, cx);
        app.set_library_view(crate::app::LibraryView::Grid, cx);
        app.set_filter(crate::filter::LibraryFilter::default(), cx);
        app.set_source(crate::catalog::Source::Folder("2026-09 Iceland".into()), cx);
    });
    col_settle(cx);
    let col_before = app.read_with(cx, |app, _| app.catalog.collections.len());

    // The + offers the three kinds; a collection is named in the dialog.
    col_click("create-collection".into(), cx);
    assert!(app.read_with(cx, |app, _| app.context_menu.is_some()), "the + opens a menu");
    choose(0, 0, cx);
    assert!(app.read_with(cx, |app, _| app.history_dialog.is_some()), "it asks for a name");
    cx.simulate_input("Shortlist");
    cx.simulate_keystrokes("enter");
    col_settle(cx);
    let shortlist = col_named(&app, "Shortlist", cx);
    app.read_with(cx, |app, _| {
        let c = app.catalog.collection(&shortlist).unwrap();
        assert!(c.takes_photos() && c.members.is_empty() && c.parent.is_none());
        assert_eq!(app.catalog.collections.len(), col_before + 1);
    });
    // A set, the same way (the menu's third item).
    col_click("create-collection".into(), cx);
    choose(0, 2, cx);
    cx.simulate_input("Trips");
    cx.simulate_keystrokes("enter");
    col_settle(cx);
    let trips = col_named(&app, "Trips", cx);
    assert!(app.read_with(cx, |app, _| app.catalog.collection(&trips).unwrap().set));

    // Enough photos for the backlog's check: with virtual copies there are well over fifty.
    app.update(cx, |app, cx| {
        app.set_source(crate::catalog::Source::All, cx);
        app.select_all(cx);
        app.create_virtual_copies(cx);
        app.select_all(cx);
        app.create_virtual_copies(cx);
        app.select_all(cx);
    });
    col_settle(cx);
    let everything = app.read_with(cx, |app, _| app.selected_photos());
    assert!(everything.len() >= 50, "{} photos selected", everything.len());
    // One drag from a selected thumbnail to the collection's row takes all of them.
    let first = app.read_with(cx, |app, _| app.visible_photos()[0]);
    col_drag(format!("grid-cell-{first}"), format!("collection-{shortlist}"), cx);
    app.read_with(cx, |app, _| {
        let members = &app.catalog.collection(&shortlist).unwrap().members;
        assert_eq!(members.len(), everything.len(), "every selected photo, in one gesture");
        assert!(everything.iter().all(|id| members.contains(id)));
        assert_eq!(app.source, crate::catalog::Source::All, "a drop doesn't change what is showing");
    });
    // A photo that isn't selected goes alone; a set and a smart collection take no photos.
    app.update(cx, |app, cx| {
        app.catalog.remove_from_collection(&shortlist, &everything);
        app.select(first, cx);
    });
    col_settle(cx);
    let other = app.read_with(cx, |app, _| app.visible_photos()[1]);
    col_drag(format!("grid-cell-{other}"), format!("collection-{shortlist}"), cx);
    assert_eq!(app.read_with(cx, |app, _| app.catalog.collection(&shortlist).unwrap().members.clone()), [other].into_iter().collect());
    col_drag(format!("grid-cell-{other}"), format!("collection-{trips}"), cx);
    col_drag(format!("grid-cell-{other}"), "collection-five-stars".into(), cx);
    app.read_with(cx, |app, _| {
        assert!(app.catalog.collection(&trips).unwrap().members.is_empty());
        assert!(app.catalog.collection("five-stars").unwrap().members.is_empty());
    });

    // The target collection: set from the row's menu, worn as a plus, and B works on it.
    right_click(format!("collection-{shortlist}"), cx);
    choose(0, 0, cx);
    assert_eq!(app.read_with(cx, |app, _| app.catalog.target.clone()), Some(shortlist.clone()));
    app.update(cx, |app, cx| app.select(first, cx));
    col_settle(cx);
    let quick_before = app.read_with(cx, |app, _| app.catalog.photo(first).quick_collection);
    // Choosing from a menu leaves the keyboard with the app, not nowhere.
    let root_focus = app.read_with(cx, |app, _| app.focus.clone());
    assert!(cx.update(|window, cx| root_focus.contains_focused(window, cx)), "the focus came back from the menu");
    cx.simulate_keystrokes("b");
    col_settle(cx);
    app.read_with(cx, |app, _| {
        assert!(
            app.catalog.collection(&shortlist).unwrap().members.contains(&first),
            "B adds to the target: members {:?}, selected {}, first {first}, quick {} (was {quick_before}), target {:?}",
            app.catalog.collection(&shortlist).unwrap().members,
            app.selected,
            app.catalog.photo(first).quick_collection,
            app.catalog.target
        );
        assert_eq!(app.catalog.photo(first).quick_collection, quick_before, "not to the Quick collection");
    });
    cx.simulate_keystrokes("b");
    col_settle(cx);
    assert!(!app.read_with(cx, |app, _| app.catalog.collection(&shortlist).unwrap().members.contains(&first)), "and B again takes it out");
    // Chosen again in the menu, the target goes back to the Quick collection.
    right_click(format!("collection-{shortlist}"), cx);
    choose(0, 0, cx);
    assert_eq!(app.read_with(cx, |app, _| app.catalog.target.clone()), None);
    assert_eq!(app.read_with(cx, |app, _| (app.source.clone(), app.selected)), (crate::catalog::Source::All, first), "a right-click and its menu change neither the source nor the selection");
    cx.simulate_keystrokes("b");
    col_settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.catalog.photo(first).quick_collection), !quick_before);
    cx.simulate_keystrokes("b");
    col_settle(cx);

    // Nesting: the row dragged onto the set goes into it, and the set shows what it holds.
    col_drag(format!("collection-{shortlist}"), format!("collection-{trips}"), cx);
    app.read_with(cx, |app, _| {
        assert_eq!(app.catalog.collection(&shortlist).unwrap().parent.as_deref(), Some(trips.as_str()));
        assert_eq!(app.catalog.count(&crate::catalog::Source::Collection(trips.clone())), 1);
    });
    // Folding the set puts its rows away; unfolding brings them back.
    col_click(format!("collection-fold-{trips}"), cx);
    assert!(cx.debug_bounds(name(format!("collection-{shortlist}"))).is_none());
    col_click(format!("collection-fold-{trips}"), cx);
    assert!(cx.debug_bounds(name(format!("collection-{shortlist}"))).is_some());
    // Dropped on the panel's title it is at the top again.
    col_drag(format!("collection-{shortlist}"), "collections-title".into(), cx);
    assert!(app.read_with(cx, |app, _| app.catalog.collection(&shortlist).unwrap().parent.is_none()));
    col_drag(format!("collection-{shortlist}"), format!("collection-{trips}"), cx);

    // Rename (the row's menu), then ⌘N for another beside the one showing: inside the set.
    right_click(format!("collection-{shortlist}"), cx);
    choose(0, 1, cx);
    cx.simulate_input("Iceland picks");
    cx.simulate_keystrokes("enter");
    col_settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.catalog.collection(&shortlist).unwrap().name.clone()), "Iceland picks");
    col_click(format!("collection-{shortlist}"), cx);
    assert_eq!(app.read_with(cx, |app, _| app.source.clone()), crate::catalog::Source::Collection(shortlist.clone()));
    cx.simulate_keystrokes("secondary-n");
    col_settle(cx);
    cx.simulate_input("Norway");
    cx.simulate_keystrokes("enter");
    col_settle(cx);
    let norway = col_named(&app, "Norway", cx);
    assert_eq!(app.read_with(cx, |app, _| app.catalog.collection(&norway).unwrap().parent.clone()), Some(trips.clone()));

    // Deleting asks first. The set goes with what is in it, the photos stay, and the view
    // that was inside it goes back to everything.
    let photos_before = app.read_with(cx, |app, _| app.catalog.photos().len());
    right_click(format!("collection-{trips}"), cx);
    let delete = app.read_with(cx, |app, _| app.collection_menu(&trips).iter().position(|item| item.id == "delete")).unwrap();
    choose(0, delete, cx);
    assert!(app.read_with(cx, |app, _| app.history_dialog.is_some() && app.catalog.collection(&trips).is_some()), "nothing goes until it is confirmed");
    cx.simulate_keystrokes("enter");
    col_settle(cx);
    app.read_with(cx, |app, _| {
        assert!(app.catalog.collection(&trips).is_none() && app.catalog.collection(&shortlist).is_none() && app.catalog.collection(&norway).is_none());
        assert_eq!(app.catalog.collections.len(), col_before);
        assert_eq!(app.catalog.photos().len(), photos_before);
        assert_eq!(app.source, crate::catalog::Source::All);
    });

    // ---- smart collection editor (L33)
    {
        use crate::catalog::Source;
        use crate::smart::{Field, Op, Rule, Smart};
        use crate::smart_editor::{Draft, count_line};

        const SMART_DAY: i64 = 86_400;
        let smart_click = |selector: String, cx: &mut VisualTestContext| {
            settle(cx);
            let bounds = cx.debug_bounds(name(selector.clone())).unwrap_or_else(|| panic!("no element {selector}"));
            cx.simulate_click(bounds.center(), Modifiers::default());
            settle(cx);
        };
        // Open the select inside this wrapper and click one of its options.
        let smart_pick = |wrapper: String, option: usize, cx: &mut VisualTestContext| {
            smart_click(wrapper, cx);
            smart_click(format!("mkit-select-option-{option}"), cx);
        };
        // Click into the text field at the top of this wrapper (a field that has something to
        // say about its value says it underneath) and type over what it holds.
        let smart_type = |wrapper: String, text: &str, cx: &mut VisualTestContext| {
            settle(cx);
            let bounds = cx.debug_bounds(name(wrapper.clone())).unwrap_or_else(|| panic!("no element {wrapper}"));
            cx.simulate_click(point(bounds.center().x, bounds.top() + px(14.0)), Modifiers::default());
            cx.simulate_keystrokes("secondary-a");
            cx.simulate_input(text);
            settle(cx);
        };
        let smart_draft = |app: &Entity<Laika>, cx: &mut VisualTestContext| -> Option<Draft> {
            app.read_with(cx, |app, cx| app.smart_editor.as_ref().map(|(_, editor, _)| editor.read(cx).draft().clone()))
        };
        let smart_rules = |app: &Entity<Laika>, cx: &mut VisualTestContext| smart_draft(app, cx).expect("the editor is open").rules;
        let smart_rule = |field: Field, op: Op, value: &str| Rule { field, op, value: value.to_string() };
        // The backlog's example worked out by hand: edited in the last 7 days, three stars or
        // more (both, or with `any` either).
        let smart_by_hand = |app: &Entity<Laika>, any: bool, cx: &mut VisualTestContext| -> Vec<usize> {
            app.read_with(cx, |app, _| {
                let now = chrono::Utc::now().timestamp();
                let mut ids: Vec<usize> = app
                    .catalog
                    .photos()
                    .iter()
                    .filter(|p| {
                        let recent = p.edited_at.is_some_and(|at| at <= now && now - at <= 7 * SMART_DAY);
                        if any { recent || p.rating >= 3 } else { recent && p.rating >= 3 }
                    })
                    .map(|p| p.id)
                    .collect();
                ids.sort();
                ids
            })
        };
        let smart_shown = |app: &Entity<Laika>, cx: &mut VisualTestContext| -> Vec<usize> {
            app.read_with(cx, |app, _| {
                let mut ids = app.visible_photos();
                ids.sort();
                ids
            })
        };
        // The collections as the catalog's file has them, by name with their rules.
        let smart_stored = |app: &Entity<Laika>, cx: &mut VisualTestContext| {
            app.read_with(cx, |app, _| {
                let stored = crate::save::lock(app.db.as_ref().expect("the test's catalog")).load().expect("the catalog reads").expect("a catalog");
                stored.collections.iter().map(|c| (c.name.clone(), c.smart.clone())).collect::<Vec<_>>()
            })
        };
        let smart_collections = |app: &Entity<Laika>, cx: &mut VisualTestContext| {
            app.read_with(cx, |app, _| app.catalog.collections.iter().map(|c| (c.id.clone(), c.name.clone(), c.parent.clone(), c.smart.clone())).collect::<Vec<_>>())
        };

        // Photos on each side of the example: in, too long ago, too few stars, and one that
        // has neither yet.
        let (smart_in, smart_old, smart_low, smart_later) = app.update(cx, |app, cx| {
            app.set_module(Module::Library, cx);
            app.set_library_view(crate::app::LibraryView::Grid, cx);
            app.set_filter(crate::filter::LibraryFilter::default(), cx);
            app.set_source(Source::All, cx);
            let ids: Vec<usize> = app.catalog.photos().iter().map(|p| p.id).take(4).collect();
            let now = chrono::Utc::now().timestamp();
            for (id, rating, edited) in [(ids[0], 4, Some(now - SMART_DAY)), (ids[1], 5, Some(now - 10 * SMART_DAY)), (ids[2], 2, Some(now - 3600)), (ids[3], 0, None)] {
                let photo = app.catalog.photo_mut(id);
                (photo.rating, photo.edited_at) = (rating, edited);
            }
            cx.notify();
            (ids[0], ids[1], ids[2], ids[3])
        });
        settle(cx);
        let smart_before = smart_collections(&app, cx);

        // 1. A new one opens with a name ready to type over and the first field's usual rule.
        app.update(cx, |app, cx| app.new_smart_collection(None, cx));
        settle(cx);
        for selector in ["smart-editor", "smart-name", "smart-match", "smart-rule-0", "smart-rule-0-field", "smart-rule-0-op", "smart-rule-0-value", "smart-rule-0-remove", "smart-add-rule", "smart-count", "smart-cancel", "smart-save"] {
            assert!(cx.debug_bounds(selector).is_some(), "the editor shows {selector}");
        }
        let names = app.read_with(cx, |app, _| app.catalog.label_names.clone());
        let draft = smart_draft(&app, cx).expect("the editor is open");
        assert_eq!((draft.name.as_str(), draft.match_all), ("Smart collection", true));
        assert_eq!(draft.rules, [smart_rule(Field::Rating, Op::AtLeast, "3")]);
        // The name is selected, so typing replaces it. A blank one is no name: neither Enter
        // nor Create makes anything of it.
        cx.simulate_input(" ");
        settle(cx);
        let draft = smart_draft(&app, cx).unwrap();
        assert_eq!(draft.name, " ", "typing replaced the selected name");
        assert!(draft.problem(&names).is_some());
        cx.simulate_keystrokes("enter");
        settle(cx);
        smart_click("smart-save".into(), cx);
        assert!(app.read_with(cx, |app, _| app.smart_editor.is_some()) && smart_collections(&app, cx) == smart_before, "nothing is created without a name");
        smart_type("smart-name".into(), "Recent keepers", cx);
        let draft = smart_draft(&app, cx).unwrap();
        assert_eq!((draft.name.as_str(), draft.problem(&names)), ("Recent keepers", None), "with a name, it can be created");
        // The only rule can't be removed.
        smart_click("smart-rule-0-remove".into(), cx);
        assert_eq!(smart_rules(&app, cx).len(), 1);

        // 2. The first row's field, chosen from its menu. The menu is longer than what is left
        // of the dialog under the row: choosing from the part that hangs past the dialog's
        // edge is still choosing, not a click outside that closes the dialog.
        smart_click("smart-rule-0-field".into(), cx);
        let surface = cx.debug_bounds("mkit-dialog-surface").expect("the dialog");
        let hanging = cx.debug_bounds("mkit-select-option-7").expect("the field menu's eighth row").center();
        assert!(!surface.contains(&hanging), "the menu hangs past the dialog ({surface:?}, {hanging:?})");
        cx.simulate_click(hanging, Modifiers::default());
        settle(cx);
        assert_eq!(smart_rules(&app, cx), [smart_rule(Field::Filename, Op::Contains, "")], "the dialog is still there, with the field chosen");
        assert!(smart_draft(&app, cx).unwrap().problem(&names).is_some(), "a text rule needs its text");
        smart_pick("smart-rule-0-field".into(), 4, cx);
        assert_eq!(smart_rules(&app, cx), [smart_rule(Field::EditDate, Op::InLast, "7")], "another field starts the row over");
        // The number of days, typed: only what a number is written with stays.
        smart_type("smart-rule-0-value".into(), "1x4 days", cx);
        assert_eq!(smart_rules(&app, cx)[0].value, "14");
        smart_type("smart-rule-0-value".into(), "7", cx);
        // A second row, with Add rule: the first field not asked about yet.
        smart_click("smart-add-rule".into(), cx);
        assert_eq!(smart_rules(&app, cx), [smart_rule(Field::EditDate, Op::InLast, "7"), smart_rule(Field::Rating, Op::AtLeast, "3")]);
        assert!(cx.debug_bounds("smart-rule-1").is_some());
        // Its field, operator and value through the controls: a choice field has a menu for
        // its value, and going back to Rating starts at Rating's usual rule.
        smart_pick("smart-rule-1-field".into(), 1, cx);
        assert_eq!(smart_rules(&app, cx)[1], smart_rule(Field::Flag, Op::Is, "picked"));
        smart_pick("smart-rule-1-value".into(), 2, cx);
        assert_eq!(smart_rules(&app, cx)[1], smart_rule(Field::Flag, Op::Is, "rejected"));
        smart_pick("smart-rule-1-field".into(), 0, cx);
        assert_eq!(smart_rules(&app, cx)[1], smart_rule(Field::Rating, Op::AtLeast, "3"));
        smart_type("smart-rule-1-value".into(), "4", cx);
        smart_pick("smart-rule-1-op".into(), 1, cx);
        assert_eq!(smart_rules(&app, cx)[1], smart_rule(Field::Rating, Op::AtMost, "4"), "another operator keeps the number");
        smart_pick("smart-rule-1-op".into(), 0, cx);
        smart_type("smart-rule-1-value".into(), "3", cx);
        let example = [smart_rule(Field::EditDate, Op::InLast, "7"), smart_rule(Field::Rating, Op::AtLeast, "3")];
        assert_eq!(smart_rules(&app, cx), example);

        // A third row for the rest of the value controls. A truth has none.
        smart_click("smart-add-rule".into(), cx);
        smart_pick("smart-rule-2-field".into(), 3, cx);
        assert_eq!(smart_rules(&app, cx)[2], smart_rule(Field::HasEdits, Op::IsTrue, ""));
        assert_eq!(cx.debug_bounds("smart-rule-2-value").map(|b| b.size.height), Some(px(0.0)), "nothing beside a truth");
        // A date held against a day is typed as YYYY-MM-DD, starting at today. What doesn't
        // read as a day is marked under the field and can't be saved.
        smart_pick("smart-rule-2-field".into(), 5, cx);
        assert_eq!(smart_rules(&app, cx)[2], smart_rule(Field::CaptureDate, Op::InLast, "7"));
        smart_pick("smart-rule-2-op".into(), 2, cx);
        let today = chrono::Local::now().date_naive().format("%Y-%m-%d").to_string();
        assert_eq!(smart_rules(&app, cx)[2], smart_rule(Field::CaptureDate, Op::After, &today));
        let plain = cx.debug_bounds("smart-rule-2-value").unwrap().size.height;
        smart_type("smart-rule-2-value".into(), "next week", cx);
        let draft = smart_draft(&app, cx).unwrap();
        assert_eq!((draft.rules[2].value.as_str(), draft.problem(&names).as_deref()), ("next week", Some("Rule 3 needs a date")));
        assert!(cx.debug_bounds("smart-rule-2-value").unwrap().size.height > plain, "the field says what is wrong under itself");
        cx.simulate_keystrokes("enter");
        settle(cx);
        assert!(app.read_with(cx, |app, _| app.smart_editor.is_some()) && smart_collections(&app, cx) == smart_before, "Enter saves nothing while a rule is unfinished");
        smart_type("smart-rule-2-value".into(), "2026-01-15", cx);
        let draft = smart_draft(&app, cx).unwrap();
        assert_eq!((draft.rules[2].clone(), draft.problem(&names)), (smart_rule(Field::CaptureDate, Op::After, "2026-01-15"), None));
        assert_eq!(cx.debug_bounds("smart-rule-2-value").unwrap().size.height, plain);
        // Before a day is the same kind of value: the date stays.
        smart_pick("smart-rule-2-op".into(), 3, cx);
        assert_eq!(smart_rules(&app, cx)[2], smart_rule(Field::CaptureDate, Op::Before, "2026-01-15"));
        // The row goes with its ✕.
        smart_click("smart-rule-2-remove".into(), cx);
        assert_eq!(smart_rules(&app, cx), example);

        // 3. The line under the rows counts the photos that match right now.
        let by_hand = smart_by_hand(&app, false, cx);
        assert!(by_hand.contains(&smart_in) && ![smart_old, smart_low, smart_later].iter().any(|id| by_hand.contains(id)), "{by_hand:?}");
        let (matching, total) = app.read_with(cx, |app, cx| app.smart_editor.as_ref().unwrap().1.read(cx).matching(cx));
        assert_eq!((matching, total), (by_hand.len(), app.read_with(cx, |app, _| app.catalog.photos().len())));
        assert_eq!(count_line(matching, total), format!("{} of {total} photos match{}", by_hand.len(), if by_hand.len() == 1 { "es" } else { "" }));

        // 4. Enter in the name saves: the collection is there with those rules, and is shown.
        smart_click("smart-name".into(), cx);
        cx.simulate_keystrokes("enter");
        settle(cx);
        assert!(app.read_with(cx, |app, _| app.smart_editor.is_none()), "Enter creates it");
        let made = app.read_with(cx, |app, _| {
            let made = app.catalog.collections.iter().find(|c| c.name == "Recent keepers").expect("the collection was made");
            assert_eq!(made.smart, Some(Smart { match_all: true, rules: example.to_vec() }));
            assert!(!made.set && made.parent.is_none() && made.members.is_empty());
            assert_eq!(app.source, Source::Collection(made.id.clone()), "the new collection is what is showing");
            made.id.clone()
        });
        let source = Source::Collection(made.clone());
        assert!(smart_stored(&app, cx).contains(&("Recent keepers".to_string(), Some(Smart { match_all: true, rules: example.to_vec() }))), "it is written to the catalog");
        assert_eq!(smart_shown(&app, cx), by_hand);
        assert_eq!(app.read_with(cx, |app, _| app.catalog.count(&source)), by_hand.len());

        // 5. It follows the photos. Three stars and an edit, and a photo is in...
        app.update(cx, |app, cx| {
            app.catalog.photo_mut(smart_later).rating = 3;
            app.select(smart_later, cx);
            app.edit(cx, |photo| photo.set_param(Param::Exposure, 0.3));
        });
        settle(cx);
        let mut wider = by_hand.clone();
        wider.push(smart_later);
        wider.sort();
        assert_eq!(smart_shown(&app, cx), wider, "edited just now with three stars: in, with nothing else done");
        assert_eq!(app.read_with(cx, |app, _| app.catalog.count(&source)), wider.len());
        // ...a star fewer and one is out, and so is one whose edit is more than a week old.
        app.update(cx, |app, cx| {
            app.catalog.photo_mut(smart_in).rating = 2;
            cx.notify();
        });
        settle(cx);
        assert!(!smart_shown(&app, cx).contains(&smart_in) && smart_shown(&app, cx).contains(&smart_later));
        app.update(cx, |app, cx| {
            app.catalog.photo_mut(smart_later).edited_at = Some(chrono::Utc::now().timestamp() - 8 * SMART_DAY);
            cx.notify();
        });
        settle(cx);
        assert!(!smart_shown(&app, cx).contains(&smart_later), "eight days on, it has aged out");
        assert_eq!(smart_shown(&app, cx), smart_by_hand(&app, false, cx));
        assert_eq!(app.read_with(cx, |app, _| app.catalog.count(&source)), smart_by_hand(&app, false, cx).len());

        // 6. Its rules open again as they were saved. Any rule instead of all, and another
        // name, saved with the button: the same collection, holding more.
        let narrow = smart_shown(&app, cx);
        app.update(cx, |app, cx| app.edit_smart_collection(&made, cx));
        settle(cx);
        let draft = smart_draft(&app, cx).expect("the editor opens on it");
        assert_eq!((draft.name.as_str(), draft.match_all, draft.rules.as_slice()), ("Recent keepers", true, example.as_slice()));
        smart_pick("smart-match".into(), 1, cx);
        smart_type("smart-name".into(), "Recent or good", cx);
        let (matching, _) = app.read_with(cx, |app, cx| app.smart_editor.as_ref().unwrap().1.read(cx).matching(cx));
        assert_eq!(matching, smart_by_hand(&app, true, cx).len(), "the count follows the rules as they change");
        smart_click("smart-save".into(), cx);
        app.read_with(cx, |app, _| {
            assert!(app.smart_editor.is_none(), "Save closes it");
            let saved = app.catalog.collection(&made).expect("the same collection");
            assert_eq!(saved.name, "Recent or good");
            assert_eq!(saved.smart, Some(Smart { match_all: false, rules: example.to_vec() }));
            assert_eq!(app.source, source);
            assert_eq!(app.catalog.collections.len(), smart_before.len() + 1, "edited, not made again");
        });
        let stored = smart_stored(&app, cx);
        assert!(stored.contains(&("Recent or good".to_string(), Some(Smart { match_all: false, rules: example.to_vec() }))) && !stored.iter().any(|(name, _)| name == "Recent keepers"), "the change is written too");
        let wide = smart_shown(&app, cx);
        assert_eq!(wide, smart_by_hand(&app, true, cx));
        assert!(wide.len() > narrow.len() && narrow.iter().all(|id| wide.contains(id)), "either rule is enough now");
        assert!(wide.contains(&smart_old) && wide.contains(&smart_low), "five stars long ago, and two stars just now");

        // 7. Cancel and Escape leave the catalog as it was, whatever was changed in the dialog.
        let saved = smart_collections(&app, cx);
        app.update(cx, |app, cx| app.new_smart_collection(None, cx));
        settle(cx);
        cx.simulate_input("Never made");
        smart_click("smart-add-rule".into(), cx);
        assert_eq!(smart_draft(&app, cx).map(|d| (d.name, d.rules.len())), Some(("Never made".to_string(), 2)));
        smart_click("smart-cancel".into(), cx);
        assert!(app.read_with(cx, |app, _| app.smart_editor.is_none()), "Cancel closes it");
        assert_eq!(smart_collections(&app, cx), saved);
        app.update(cx, |app, cx| app.edit_smart_collection(&made, cx));
        settle(cx);
        smart_pick("smart-match".into(), 0, cx);
        smart_type("smart-name".into(), "Changed my mind", cx);
        cx.simulate_keystrokes("escape");
        settle(cx);
        assert!(app.read_with(cx, |app, _| app.smart_editor.is_none()), "Escape closes it");
        assert_eq!(smart_collections(&app, cx), saved);
        // From a menu, Escape closes the menu first and the dialog next.
        app.update(cx, |app, cx| app.edit_smart_collection(&made, cx));
        settle(cx);
        smart_click("smart-rule-1-op".into(), cx);
        assert!(cx.debug_bounds("mkit-select-popup").is_some());
        cx.simulate_keystrokes("escape");
        settle(cx);
        assert!(cx.debug_bounds("mkit-select-popup").is_none() && app.read_with(cx, |app, _| app.smart_editor.is_some()), "the menu closed, the dialog didn't");
        cx.simulate_keystrokes("escape");
        settle(cx);
        assert!(app.read_with(cx, |app, _| app.smart_editor.is_none()));
        assert_eq!(smart_collections(&app, cx), saved);
        assert_eq!(app.read_with(cx, |app, _| app.source.clone()), source);

        // Leave things as they were found: no collection, everything showing.
        app.update(cx, |app, cx| {
            app.set_source(Source::All, cx);
            app.catalog.delete_collection(&made);
            app.catalog_dirty = true;
            app.save_now(cx);
            cx.notify();
        });
        settle(cx);
        assert_eq!(smart_collections(&app, cx), smart_before);
    }

    // ------------------------------------------------------------ folders (L34)
    {
        use crate::catalog::{Origin, Photo, Source};
        use std::path::{Path, PathBuf};
        let fol_settle = |cx: &mut VisualTestContext| {
            for _ in 0..3 {
                settle(cx);
            }
        };
        let fol_touch = |path: &Path| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            image::RgbImage::from_pixel(8, 8, image::Rgb([120, 130, 140])).save(path).unwrap();
        };
        let fol_key = |path: &Path| path.to_string_lossy().into_owned();
        // Keep the shoot outside the directory of the photos imported earlier in the test.
        let shoot_directory = tempfile::tempdir().unwrap();
        let root = shoot_directory.path().canonicalize().unwrap();
        let shoot = root.join("Shoot");
        let files = [shoot.join("a.jpg"), shoot.join("b.jpg"), shoot.join("Day 2/c.jpg")];
        files.iter().for_each(|f| fol_touch(f));
        let fol_ids: Vec<usize> = app.update(cx, |app, cx| {
            app.set_module(Module::Library, cx);
            app.set_library_view(crate::app::LibraryView::Grid, cx);
            app.set_filter(crate::filter::LibraryFilter::default(), cx);
            let template = app.catalog.photos()[0].clone();
            let first = app.catalog.next_id();
            let photos: Vec<Photo> = files
                .iter()
                .enumerate()
                .map(|(i, path)| Photo {
                    id: first + i,
                    name: path.file_name().unwrap().to_string_lossy().into_owned(),
                    folder: path.parent().unwrap().file_name().unwrap().to_string_lossy().into_owned(),
                    origin: Origin::File { path: path.clone() },
                    copy_of: None,
                    copy_name: String::new(),
                    ..template.clone()
                })
                .collect();
            let ids = photos.iter().map(|p| p.id).collect();
            app.catalog.add_photos(photos);
            app.check_folders(cx);
            ids
        });
        fol_settle(cx);
        let fol_file = |app: &Entity<Laika>, id: usize, cx: &mut VisualTestContext| {
            app.read_with(cx, |app, _| match &app.catalog.photo(id).origin {
                Origin::File { path } => path.clone(),
                _ => PathBuf::new(),
            })
        };
        // Which of this section's photos are missing (earlier sections left some of their own).
        let fol_missing = |app: &Entity<Laika>, cx: &mut VisualTestContext| {
            app.read_with(cx, |app, _| fol_ids.iter().copied().filter(|id| app.catalog.missing.contains(id)).collect::<Vec<_>>())
        };
        let missing_before = app.read_with(cx, |app, _| app.catalog.missing.len());
        // The tree lists the folder under its disk, with its photos counted; nothing is missing.
        assert!(cx.debug_bounds("folder-tree").is_some());
        assert!(fol_missing(&app, cx).is_empty());
        app.read_with(cx, |app, _| {
            assert!(!app.folders_panel.missing_folders.contains(&shoot));
            let roots = app.catalog.folder_tree(&app.folders_panel.missing_folders);
            let node = roots.iter().find(|n| n.path == shoot).expect("the shoot is a top-level folder");
            assert_eq!((node.own, node.total, node.children.len()), (2, 3, 1));
        });
        // A click on its row shows its photos, the ones in the folder under it too.
        let row = name(format!("tree-row-{}", fol_key(&shoot)));
        let at = cx.debug_bounds(row).expect("the folder's row, under its disk").center();
        cx.simulate_click(at, Modifiers::default());
        fol_settle(cx);
        app.read_with(cx, |app, _| {
            assert_eq!(app.source, Source::Folder(fol_key(&shoot)));
            assert_eq!(app.visible_photos().len(), 3);
        });
        // The row's menu: without subfolders it is the two photos of its own.
        right_click(format!("tree-row-{}", fol_key(&shoot)), cx);
        assert!(app.read_with(cx, |app, _| app.context_menu.is_some()), "a right-click on a folder opens its menu");
        choose(0, 7, cx);
        assert_eq!(app.read_with(cx, |app, _| (app.catalog.subfolders, app.visible_photos().len())), (false, 2));
        app.update(cx, |app, cx| app.toggle_subfolders(cx));
        fol_settle(cx);

        // Rename, from the menu: the folder is renamed on disk and in the catalog, and the
        // view follows it.
        right_click(format!("tree-row-{}", fol_key(&shoot)), cx);
        choose(0, 2, cx);
        assert!(app.read_with(cx, |app, _| app.history_dialog.is_some()));
        cx.simulate_input("Iceland");
        cx.simulate_keystrokes("enter");
        fol_settle(cx);
        let iceland = root.join("Iceland");
        assert!(iceland.join("a.jpg").exists() && iceland.join("Day 2/c.jpg").exists() && !shoot.exists(), "renamed on disk");
        assert_eq!(fol_file(&app, fol_ids[0], cx), iceland.join("a.jpg"));
        assert_eq!(fol_file(&app, fol_ids[2], cx), iceland.join("Day 2/c.jpg"));
        app.read_with(cx, |app, _| {
            assert_eq!(app.source, Source::Folder(fol_key(&iceland)), "the view follows the folder");
            assert_eq!(app.visible_photos().len(), 3);
            assert_eq!(app.catalog.photo(fol_ids[0]).folder, "Iceland");
        });
        assert!(fol_missing(&app, cx).is_empty(), "and nothing is missing");
        // A name another folder has is refused, and nothing changes.
        std::fs::create_dir_all(root.join("Taken")).unwrap();
        right_click(format!("tree-row-{}", fol_key(&iceland)), cx);
        choose(0, 2, cx);
        cx.simulate_input("Taken");
        cx.simulate_keystrokes("enter");
        fol_settle(cx);
        assert!(iceland.is_dir() && fol_file(&app, fol_ids[0], cx) == iceland.join("a.jpg"));

        // Create, from the menu: on disk, and listed while still empty.
        right_click(format!("tree-row-{}", fol_key(&iceland)), cx);
        choose(0, 1, cx);
        cx.simulate_input("Selects");
        cx.simulate_keystrokes("enter");
        fol_settle(cx);
        assert!(iceland.join("Selects").is_dir());
        app.read_with(cx, |app, _| {
            let roots = app.catalog.folder_tree(&app.folders_panel.missing_folders);
            let node = roots.iter().find(|n| n.path == iceland).unwrap();
            assert!(node.children.iter().any(|c| c.name == "Selects" && c.total == 0));
        });

        // Finder moves the folder: its photos and the folder are found missing.
        let moved = root.join("Archive/Iceland 2026");
        std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
        std::fs::rename(&iceland, &moved).unwrap();
        app.update(cx, |app, cx| app.check_folders(cx));
        fol_settle(cx);
        assert_eq!(fol_missing(&app, cx), fol_ids);
        app.read_with(cx, |app, _| {
            assert!(fol_ids.iter().all(|id| app.is_missing(*id)) && app.has_missing());
            assert!(app.folders_panel.missing_folders.contains(&iceland));
            assert_eq!(app.catalog.count(&Source::Missing), missing_before + 3);
            let offered: Vec<String> = app.folder_menu(&fol_key(&iceland)).iter().map(|item| item.id.clone()).collect();
            assert_eq!(offered, ["locate", "check", "subfolders"], "a missing folder can only be located");
        });
        assert!(cx.debug_bounds(name(format!("missing-badge-{}", fol_ids[0]))).is_some(), "a missing photo's thumbnail says so");
        // Pointed at a place its photos aren't in, nothing changes.
        std::fs::create_dir_all(root.join("Empty")).unwrap();
        app.update(cx, |app, cx| app.locate_folder_at(&iceland, &root.join("Empty"), cx));
        fol_settle(cx);
        assert_eq!(fol_missing(&app, cx).len(), 3);
        assert_eq!(fol_file(&app, fol_ids[0], cx), iceland.join("a.jpg"));
        // Locate: every photo is reconnected, the empty folder with them.
        app.update(cx, |app, cx| app.locate_folder_at(&iceland, &moved, cx));
        fol_settle(cx);
        assert!(fol_missing(&app, cx).is_empty(), "none of them is missing any more");
        app.read_with(cx, |app, _| {
            assert!(!app.folders_panel.missing_folders.iter().any(|dir| dir.starts_with(&root)), "nor any of its folders");
            assert_eq!(app.catalog.missing.len(), missing_before);
            assert!(app.catalog.shown_folders.contains(&fol_key(&moved.join("Selects"))));
            assert_eq!(app.source, Source::Folder(fol_key(&moved)));
            assert_eq!(app.visible_photos().len(), 3);
        });
        for (id, rest) in fol_ids.iter().zip(["a.jpg", "b.jpg", "Day 2/c.jpg"]) {
            let file = fol_file(&app, *id, cx);
            assert!(file == moved.join(rest) && file.exists(), "{file:?}");
        }
        assert!(cx.debug_bounds(name(format!("missing-badge-{}", fol_ids[0]))).is_none());

        // Show parent folder puts the folder under its parent; hiding it takes that back.
        app.update(cx, |app, cx| app.folder_menu_chosen(&fol_key(&moved), "parent", cx));
        fol_settle(cx);
        app.read_with(cx, |app, _| {
            let roots = app.catalog.folder_tree(&app.folders_panel.missing_folders);
            let archive = roots.iter().find(|n| n.path == root.join("Archive")).expect("the parent is listed");
            assert_eq!((archive.own, archive.total), (0, 3));
            assert!(app.folder_menu(&fol_key(&root.join("Archive"))).iter().any(|item| item.id == "hide"));
        });
        app.update(cx, |app, cx| app.folder_menu_chosen(&fol_key(&root.join("Archive")), "hide", cx));
        fol_settle(cx);

        // Move into another folder: on disk, and in the catalog.
        app.update(cx, |app, cx| app.move_folder_into(&moved, &root.join("Taken"), cx));
        fol_settle(cx);
        let taken = root.join("Taken/Iceland 2026");
        assert!(taken.join("Day 2/c.jpg").exists() && !moved.exists());
        assert_eq!(fol_file(&app, fol_ids[2], cx), taken.join("Day 2/c.jpg"));
        assert!(fol_missing(&app, cx).is_empty());

        // Synchronize: a file that arrived and one that went. It asks first; then the photo
        // without a file leaves the catalog and the import sheet opens with the new one.
        fol_touch(&taken.join("d.jpg"));
        std::fs::remove_file(taken.join("b.jpg")).unwrap();
        let count_before = app.read_with(cx, |app, _| app.catalog.photos().len());
        app.update(cx, |app, cx| app.synchronize_folder(taken.clone(), cx));
        fol_settle(cx);
        assert!(app.read_with(cx, |app, _| app.history_dialog.is_some() && app.catalog.contains(fol_ids[1])), "it asks before doing anything");
        cx.simulate_keystrokes("enter");
        fol_settle(cx);
        app.read_with(cx, |app, _| {
            assert!(!app.catalog.contains(fol_ids[1]), "the photo whose file went is out of the catalog");
            assert_eq!(app.catalog.photos().len(), count_before - 1);
            assert!(app.import_dialog.is_some(), "the new file is offered for import");
        });
        cx.simulate_keystrokes("escape");
        fol_settle(cx);
        // With nothing to do it says so and asks nothing.
        std::fs::remove_file(taken.join("d.jpg")).unwrap();
        app.update(cx, |app, cx| app.synchronize_folder(taken.clone(), cx));
        fol_settle(cx);
        assert!(app.read_with(cx, |app, _| app.history_dialog.is_none() && app.import_dialog.is_none()));

        // One missing photo, located: its menu offers Locate, and the file is taken.
        std::fs::rename(taken.join("a.jpg"), root.join("Taken/a-elsewhere.jpg")).unwrap();
        app.update(cx, |app, cx| app.check_folders(cx));
        fol_settle(cx);
        assert_eq!(fol_missing(&app, cx), [fol_ids[0]]);
        app.read_with(cx, |app, _| {
            assert!(app.photo_menu(fol_ids[0]).iter().any(|item| item.id == "locate"));
            assert!(app.photo_menu(fol_ids[2]).iter().any(|item| item.id == "finder" && item.label == crate::file_manager::LABEL));
        });
        app.update(cx, |app, cx| app.locate_photo_at(fol_ids[0], &root.join("Taken/a-elsewhere.jpg"), cx));
        fol_settle(cx);
        assert!(fol_missing(&app, cx).is_empty());
        assert_eq!(app.read_with(cx, |app, _| app.catalog.photo(fol_ids[0]).name.clone()), "a-elsewhere.jpg");

        // Leave the catalog as it was found.
        app.update(cx, |app, cx| {
            app.set_source(Source::All, cx);
            app.finish_remove(vec![fol_ids[0], fol_ids[2]], 0, Vec::new(), cx);
            app.catalog.shown_folders.clear();
            app.check_folders(cx);
        });
        fol_settle(cx);
    }

    // ------------------------------------------------------------ reference view (L24)
    {
        let ref_settle = |cx: &mut VisualTestContext| {
            for _ in 0..3 {
                settle(cx);
            }
        };
        let ref_ids: Vec<usize> = app.update(cx, |app, cx| {
            app.set_module(Module::Library, cx);
            app.set_library_view(crate::app::LibraryView::Grid, cx);
            app.set_source(Source::All, cx);
            app.set_filter(crate::filter::LibraryFilter::default(), cx);
            app.set_reference(None, cx);
            app.reference.on = false;
            let ids: Vec<usize> = app.visible_photos().into_iter().take(3).collect();
            app.select(ids[0], cx);
            app.set_module(Module::Develop, cx);
            ids
        });
        ref_settle(cx);
        let whole = app.read_with(cx, |app, _| app.loupe.bounds.get().expect("the loupe"));
        assert!(cx.debug_bounds("reference-pane").is_none());
        cx.update(|window, cx| {
            let focus = app.read(cx).focus.clone();
            window.focus(&focus, cx);
        });

        // ⇧R splits the loupe: the reference's half is empty, and says how to fill it.
        cx.simulate_keystrokes("shift-r");
        ref_settle(cx);
        assert!(app.read_with(cx, |app, _| app.reference.on), "⇧R reached the app");
        let pane = cx.debug_bounds("reference-pane").expect("the reference's half");
        let half = app.read_with(cx, |app, _| {
            assert!(app.reference.on && app.reference_photo().is_none());
            app.loupe.bounds.get().expect("the loupe")
        });
        assert!(half.size.width < whole.size.width * 0.6, "the photo keeps half the loupe: {half:?} of {whole:?}");
        assert!(pane.right() <= half.left() && pane.size.width > whole.size.width * 0.3, "{pane:?} beside {half:?}");
        assert!(cx.debug_bounds("active-caption").is_some());

        // A thumbnail's menu pins that photo.
        right_click(format!("filmstrip-{}", ref_ids[1]), cx);
        let reference = app.read_with(cx, |app, _| {
            app.photo_menu(ref_ids[1]).iter().position(|item| item.id == "reference").expect("reference menu item")
        });
        choose(0, reference, cx);
        ref_settle(cx);
        assert_eq!(app.read_with(cx, |app, _| app.reference_photo()), Some(ref_ids[1]));

        // It stays while the active photo changes, and the keys still go to the active one.
        app.update(cx, |app, cx| {
            app.select(ref_ids[2], cx);
            app.edit(cx, |photo| photo.rating = 0);
        });
        ref_settle(cx);
        cx.simulate_keystrokes("4");
        ref_settle(cx);
        app.read_with(cx, |app, _| {
            assert_eq!(app.reference_photo(), Some(ref_ids[1]));
            assert_eq!(app.catalog.photo(ref_ids[2]).rating, 4);
            assert_ne!(app.catalog.photo(ref_ids[1]).rating, 4, "the reference isn't what the keys act on");
            assert!(app.photo_menu(ref_ids[1]).iter().any(|item| item.id == "clear-reference"));
            assert!(app.photo_menu(ref_ids[2]).iter().any(|item| item.id == "reference"));
        });
        app.update(cx, |app, cx| app.edit(cx, |photo| photo.rating = 0));

        // A photo dragged from the filmstrip onto the reference's half takes its place.
        let from = cx.debug_bounds(name(format!("filmstrip-{}", ref_ids[0]))).expect("its thumbnail").center();
        let pane = cx.debug_bounds("reference-pane").expect("the reference's half");
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        for step in 1..=4 {
            let f = step as f32 / 4.0;
            let at = point(from.x + (pane.center().x - from.x) * f, from.y + (pane.center().y - from.y) * f);
            cx.simulate_mouse_move(at, Some(MouseButton::Left), Modifiers::default());
        }
        cx.simulate_mouse_up(pane.center(), MouseButton::Left, Modifiers::default());
        ref_settle(cx);
        app.read_with(cx, |app, _| {
            assert_eq!(app.reference_photo(), Some(ref_ids[0]));
            assert_eq!(app.selected, ref_ids[2], "dragging a thumbnail away doesn't select it");
        });

        // The divider drags: the reference takes more of the loupe, and the photo refits.
        let divider = cx.debug_bounds("mkit-split-pane-divider").expect("the divider").center();
        let before = app.read_with(cx, |app, _| (app.reference.ratio, app.loupe.bounds.get().unwrap().size.width));
        cx.simulate_mouse_down(divider, MouseButton::Left, Modifiers::default());
        for step in 1..=4 {
            cx.simulate_mouse_move(point(divider.x + px(25.0 * step as f32), divider.y), Some(MouseButton::Left), Modifiers::default());
        }
        cx.simulate_mouse_up(point(divider.x + px(100.0), divider.y), MouseButton::Left, Modifiers::default());
        ref_settle(cx);
        let after = app.read_with(cx, |app, _| (app.reference.ratio, app.loupe.bounds.get().unwrap().size.width));
        assert!(after.0 > before.0 + 0.05 && after.1 < before.1 - px(80.0), "{before:?} then {after:?}");

        // One above the other: the reference on top, the photo under it at full width.
        let side_by_side = app.read_with(cx, |app, _| app.loupe.bounds.get().unwrap());
        let button = cx.debug_bounds("reference-stacked").expect("the split's direction");
        cx.simulate_click(button.center(), Modifiers::default());
        ref_settle(cx);
        let pane = cx.debug_bounds("reference-pane").expect("the reference's half");
        let under = app.read_with(cx, |app, _| {
            assert!(app.reference.stacked);
            app.loupe.bounds.get().unwrap()
        });
        assert!(pane.bottom() <= under.top() && under.size.width > side_by_side.size.width * 1.5, "{pane:?} above {under:?}");
        app.update(cx, |app, cx| app.toggle_reference_stacked(cx));
        ref_settle(cx);

        // The view and its photo are part of what a catalog remembers.
        app.read_with(cx, |app, _| {
            let stored = app.reference.to_json();
            let mut restored = crate::reference::ReferenceView::default();
            restored.restore(Some(&stored));
            assert_eq!((restored.on, restored.photo, restored.stacked), (true, Some(ref_ids[0]), false));
            restored.restore(None);
            assert_eq!((restored.on, restored.photo), (false, None));
        });

        // A reference that leaves the catalog is no reference. (A virtual copy, so nothing is lost.)
        let copy = app.update(cx, |app, cx| {
            let copy = app.catalog.virtual_copy(ref_ids[0]);
            app.set_reference(Some(copy), cx);
            copy
        });
        ref_settle(cx);
        app.update(cx, |app, cx| app.remove_virtual_copies(vec![copy], cx));
        ref_settle(cx);
        assert_eq!(app.read_with(cx, |app, _| app.reference_photo()), None);
        assert!(cx.debug_bounds("reference-pane").is_some(), "the view stays, empty");

        // ⇧R again: the loupe is whole.
        cx.simulate_keystrokes("shift-r");
        ref_settle(cx);
        assert!(cx.debug_bounds("reference-pane").is_none());
        let again = app.read_with(cx, |app, _| {
            assert!(!app.reference.on);
            app.loupe.bounds.get().unwrap()
        });
        assert_eq!(again.size, whole.size);
        app.update(cx, |app, cx| app.set_reference(None, cx));
        ref_settle(cx);
    }

    // ------------------------------------------------------------ soft proofing (L24)
    // The printer profile every Mac has. (Without it there is nothing to proof against here.)
    let printer = std::path::Path::new("/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc");
    if printer.exists() {
        use crate::imaging::proof::{Intent, WARNING};
        let proof_settle = |cx: &mut VisualTestContext| {
            for _ in 0..4 {
                settle(cx);
            }
        };
        let loupe_pixels = |cx: &mut VisualTestContext| -> Vec<u8> {
            app.read_with(cx, |app, _| app.loupe.image.borrow().as_ref().expect("a developed photo").as_bytes(0).unwrap().to_vec())
        };
        let marked = |bgra: &[u8]| bgra.chunks_exact(4).filter(|px| px[..3] == [WARNING[2], WARNING[1], WARNING[0]]).count();
        let (original, settings) = app.update(cx, |app, cx| {
            app.set_module(Module::Library, cx);
            app.set_library_view(crate::app::LibraryView::Grid, cx);
            app.set_source(Source::All, cx);
            app.set_filter(crate::filter::LibraryFilter::default(), cx);
            let id = app.visible_photos()[0];
            app.select(id, cx);
            app.set_module(Module::Develop, cx);
            app.set_zoom(crate::app::Zoom::Fit, cx);
            let settings = app.photo().settings;
            // Colours no press can print.
            app.edit(cx, |photo| {
                photo.set_param(Param::Saturation, 100.0);
                photo.set_param(Param::Vibrance, 100.0);
            });
            (app.proof.on, app.proof.warn, app.proof.setup) = (false, false, None);
            (id, settings)
        });
        proof_settle(cx);
        cx.update(|window, cx| {
            let focus = app.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        let plain = loupe_pixels(cx);
        assert!(cx.debug_bounds("proof-panel").is_none() && cx.debug_bounds("proof-note").is_none());

        // S: the profiles are looked for, sRGB is offered first, and the proof of an sRGB photo
        // against sRGB is the photo.
        cx.simulate_keystrokes("s");
        proof_settle(cx);
        app.read_with(cx, |app, _| {
            assert!(app.proof.on);
            assert!(app.proof.profiles.iter().any(|p| p.path == printer), "the printer profile is listed");
            let setup = app.proof_setup().expect("a first choice");
            assert!(setup.profile.starts_with("sRGB"), "{setup:?}");
            assert!(app.proof_pass().is_some(), "its table is made");
            assert!(app.photo().proof.is_none());
        });
        assert!(cx.debug_bounds("proof-panel").is_some() && cx.debug_bounds("proof-note").is_some());
        let same = loupe_pixels(cx);
        let furthest = plain.iter().zip(&same).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(furthest <= 2, "sRGB proofed against sRGB moved by {furthest} levels");

        // The printer's profile, chosen as a file is ("Other…"): the photo changes.
        app.update(cx, |app, cx| app.use_proof_profile(printer, cx));
        proof_settle(cx);
        let name = app.read_with(cx, |app, _| {
            let setup = app.proof_setup().expect("the printer");
            assert_eq!(setup.path, printer);
            assert_eq!((setup.intent, setup.simulate), (Intent::Perceptual, false));
            assert!(app.proof_pass().is_some());
            setup.profile
        });
        let proofed = loupe_pixels(cx);
        assert_eq!(proofed.len(), plain.len());
        let moved = plain.chunks_exact(4).zip(proofed.chunks_exact(4)).filter(|(a, b)| a[..3].iter().zip(&b[..3]).any(|(x, y)| x.abs_diff(*y) > 8)).count();
        assert!(moved * 20 > plain.len() / 4, "only {moved} pixels changed visibly");
        assert_eq!(marked(&proofed), 0);

        // ⇧S marks what the press can't print: some of this photo, not all of it, and the
        // values under the pointer are still read from the proof beneath the marks.
        cx.simulate_keystrokes("shift-s");
        proof_settle(cx);
        let warned = loupe_pixels(cx);
        let (count, all) = (marked(&warned), warned.len() / 4);
        assert!(count * 50 > all && count * 10 < all * 9, "{count} of {all} pixels marked");
        app.read_with(cx, |app, _| {
            assert!(app.proof.warn);
            let clean = app.preview.clean.as_ref().expect("the proof without marks");
            assert_eq!(**clean, proofed);
        });
        // Every pixel that isn't marked is the proof's.
        assert!(warned.chunks_exact(4).zip(proofed.chunks_exact(4)).all(|(w, p)| w == p || w[..3] == [WARNING[2], WARNING[1], WARNING[0]]));
        cx.simulate_keystrokes("shift-s");
        proof_settle(cx);
        assert_eq!(loupe_pixels(cx), proofed);

        // Relative, with paper and ink simulated: another table, and the photo sits on the paper.
        app.update(cx, |app, cx| {
            app.change_proof_setup(cx, |setup| {
                setup.intent = Intent::Relative;
                setup.simulate = true;
            })
        });
        proof_settle(cx);
        app.read_with(cx, |app, cx| {
            let pass = app.proof_pass().expect("the new table");
            let [r, g, b] = pass.proof.paper();
            let paper: gpui_pre::Hsla = gpui_pre::rgb(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)).into();
            assert_eq!(app.proof_surround(), Some(paper));
            // The panel's controls say what is in force.
            assert_eq!(app.proof.intent.read(cx).value(), Some("relative"));
            assert!(app.proof.simulate.read(cx).is_checked() && !app.proof.warning.read(cx).is_checked());
            assert_eq!(app.proof.profile.read(cx).value(), Some(name.as_str()));
        });
        assert_ne!(loupe_pixels(cx), proofed);

        // Create proof copy: a virtual copy, tagged with all of it and named after the profile.
        let button = cx.debug_bounds("proof-copy").expect("Create proof copy");
        cx.simulate_click(button.center(), Modifiers::default());
        proof_settle(cx);
        let copy = app.read_with(cx, |app, _| {
            let photo = app.photo();
            assert_ne!(photo.id, original);
            assert_eq!(photo.copy_of, Some(original));
            assert_eq!(photo.copy_name, name);
            let tag = photo.proof.as_ref().expect("its tag");
            assert_eq!((tag.profile.as_str(), tag.path.as_path(), tag.intent, tag.simulate), (name.as_str(), printer, Intent::Relative, true));
            assert_eq!(photo.settings, app.catalog.photo(original).settings);
            assert!(app.catalog.photo(original).proof.is_none());
            photo.id
        });
        // It is written to the catalog with its tag.
        app.update(cx, |app, cx| app.save_now(cx));
        proof_settle(cx);
        let stored = app.read_with(cx, |app, _| {
            let db = crate::save::lock(app.db.as_ref().unwrap());
            db.load().unwrap().unwrap().photo(copy).proof.clone()
        });
        assert_eq!(stored.map(|tag| (tag.profile, tag.intent, tag.simulate)), Some((name.clone(), Intent::Relative, true)));

        // The copy keeps its own setup whatever other photos are proofed against.
        app.update(cx, |app, cx| {
            app.select(original, cx);
            app.use_proof_profile(std::path::Path::new("/System/Library/ColorSync/Profiles/sRGB Profile.icc"), cx);
        });
        proof_settle(cx);
        app.read_with(cx, |app, _| {
            assert!(app.proof_setup().unwrap().profile.starts_with("sRGB"));
            assert!(app.photo().proof.is_none(), "choosing a profile doesn't turn a photo into a proof");
        });
        app.update(cx, |app, cx| app.select(copy, cx));
        proof_settle(cx);
        app.read_with(cx, |app, cx| {
            assert_eq!(app.proof_setup().unwrap().profile, name);
            assert!(app.proof_pass().is_some_and(|pass| pass.proof.name() == name), "the loupe is proofed against the copy's profile");
            assert_eq!(app.proof.profile.read(cx).value(), Some(name.as_str()));
        });
        // A change made on the copy is the copy's.
        app.update(cx, |app, cx| app.change_proof_setup(cx, |setup| setup.simulate = false));
        proof_settle(cx);
        app.read_with(cx, |app, _| {
            assert_eq!(app.photo().proof.as_ref().map(|tag| tag.simulate), Some(false));
            assert_eq!(app.proof_surround(), Some(gpui_pre::rgb(0xffffff).into()), "no paper simulated: white");
        });

        // A file that isn't an output profile is refused, and nothing changes.
        let junk = dir.join("not-a-profile.icc");
        std::fs::write(&junk, b"not a profile at all").unwrap();
        app.update(cx, |app, cx| app.use_proof_profile(&junk, cx));
        proof_settle(cx);
        assert_eq!(app.read_with(cx, |app, _| app.proof_setup().unwrap().profile), name);

        // What a catalog remembers of it.
        app.read_with(cx, |app, _| {
            let stored = app.proof.to_json();
            assert_eq!((stored["on"].as_bool(), stored["warn"].as_bool()), (Some(true), Some(false)));
            // (Other photos are proofed against what was chosen last, on whichever photo.)
            let setup = crate::catalog::ProofSetup::from_json(&stored["setup"]).expect("the setup chosen last");
            assert_eq!((setup.profile.as_str(), setup.simulate), (name.as_str(), false));
        });

        // S again: the photo as it is, and the panel gone.
        cx.simulate_keystrokes("s");
        proof_settle(cx);
        app.read_with(cx, |app, _| {
            assert!(!app.proof.on && app.proof_pass().is_none() && app.proof_surround().is_none());
        });
        assert!(cx.debug_bounds("proof-panel").is_none() && cx.debug_bounds("proof-note").is_none());
        // ⇧S means nothing without a proof.
        cx.simulate_keystrokes("shift-s");
        proof_settle(cx);
        assert!(!app.read_with(cx, |app, _| app.proof.warn));

        // Leave the catalog as it was found.
        app.update(cx, |app, cx| {
            app.remove_virtual_copies(vec![copy], cx);
            app.select(original, cx);
            app.edit(cx, |photo| photo.settings = settings);
            app.proof.setup = None;
        });
        proof_settle(cx);
        let back = loupe_pixels(cx);
        assert_eq!(back.len(), plain.len());
    }

    // ------------------------------------------------------------ edit in another app (L25)
    {
        use crate::catalog::{Origin, Photo};
        use crate::export::{ExportSettings, FileType, Item};
        use crate::external::{Editor, Options, What};
        use crate::imaging::output::Resize;
        let edit_settle = |cx: &mut VisualTestContext| {
            for _ in 0..5 {
                settle(cx);
            }
        };
        // BitsPerSample of a TIFF's first image, read from its directory.
        let bits_of = |path: &std::path::Path| -> u16 {
            let bytes = std::fs::read(path).unwrap();
            let little = &bytes[..2] == b"II";
            let u16_at = |at: usize| if little { u16::from_le_bytes([bytes[at], bytes[at + 1]]) } else { u16::from_be_bytes([bytes[at], bytes[at + 1]]) };
            let u32_at = |at: usize| {
                let b = [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
                if little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) }
            };
            let directory = u32_at(4) as usize;
            let entry = (0..u16_at(directory) as usize).map(|i| directory + 2 + i * 12).find(|&at| u16_at(at) == 258).expect("BitsPerSample");
            // Three values don't fit in the entry: it holds where they are.
            if u32_at(entry + 4) > 2 { u16_at(u32_at(entry + 8) as usize) } else { u16_at(entry + 8) }
        };
        let thumb_of = |id: usize, cx: &mut VisualTestContext| -> Option<Vec<u8>> {
            app.read_with(cx, |app, _| app.thumbs.get(&id).map(|thumb| thumb.image.as_bytes(0).unwrap().to_vec()))
        };
        // How far from grey a thumbnail's pixels are, at most.
        let colour_in = |bgra: &[u8]| bgra.chunks_exact(4).map(|px| px[0].abs_diff(px[2]).max(px[0].abs_diff(px[1]))).max().unwrap_or(0);

        // A photo with a file of its own, in a collection of its own: a blue-to-orange sweep.
        let root = dir.join("edit-in-test");
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let file = root.join("beach.jpg");
        image::RgbImage::from_fn(120, 80, |x, _| image::Rgb([(x * 2) as u8, 110, 240 - (x * 2) as u8])).save(&file).unwrap();
        // A stand-in editor. (Tests open nothing: what would have been opened is recorded.)
        let editor_at = root.join("Retouch.app");
        std::fs::create_dir_all(&editor_at).unwrap();
        let editor = Editor::at(&editor_at).unwrap();
        let (original, collection) = app.update(cx, |app, cx| {
            app.set_module(Module::Library, cx);
            app.set_library_view(crate::app::LibraryView::Grid, cx);
            app.set_filter(crate::filter::LibraryFilter::default(), cx);
            let id = app.catalog.next_id();
            let photo = Photo {
                id,
                name: "beach.jpg".into(),
                folder: "edit-in-test".into(),
                origin: Origin::File { path: file.clone() },
                copy_of: None,
                copy_name: String::new(),
                settings: Default::default(),
                rating: 3,
                keywords: vec!["sea".into()],
                as_shot: None,
                proof: None,
                ..app.catalog.photos()[0].clone()
            };
            app.catalog.add_photos([photo]);
            let collection = app.catalog.create_collection("Edit in test", None, false, None);
            app.catalog.add_to_collection(&collection, &[id]);
            app.set_source(Source::Collection(collection.clone()), cx);
            app.select(id, cx);
            app.edit(cx, |photo| photo.set_param(Param::Exposure, 0.5));
            (app.edit_in.editors, app.edit_in.looked, app.edit_in.editor) = (vec![editor.clone()], true, None);
            app.edit_in.options = Options::default();
            app.edit_in.opened.clear();
            (id, collection)
        });
        edit_settle(cx);
        cx.update(|window, cx| {
            let focus = app.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        app.read_with(cx, |app, _| {
            let item = app.photo_menu(original).into_iter().find(|item| item.id == "edit-in").expect("Edit in…");
            assert_eq!(item.label.to_string(), "Edit in Retouch…");
        });

        // ⌘E asks which editor and what to hand it; a copy with adjustments, 16 bits, to begin with.
        cx.simulate_keystrokes("secondary-e");
        edit_settle(cx);
        app.read_with(cx, |app, cx| {
            let (_, panel, _) = app.edit_in.dialog.as_ref().expect("the Edit in dialog");
            let panel = panel.read(cx);
            assert_eq!(panel.editor.read(cx).value(), Some(editor_at.to_string_lossy().as_ref()));
            assert_eq!(panel.what.read(cx).value(), Some("adjusted"));
            assert_eq!((panel.depth.read(cx).value(), panel.space.read(cx).value()), (Some("16"), Some("srgb")));
        });
        assert!(cx.debug_bounds("edit-in-depth").is_some(), "the copy's file settings are on show");
        let confirm = cx.debug_bounds("edit-in-confirm").expect("the Edit button");
        cx.simulate_click(confirm.center(), Modifiers::default());
        edit_settle(cx);

        // The TIFF is beside the original, 16 bits a channel, at the photo's size…
        let tiff = root.join("beach-Edit.tif");
        assert!(tiff.is_file(), "the edit copy was written");
        assert_eq!(bits_of(&tiff), 16);
        assert_eq!(image::image_dimensions(&tiff).ok(), Some((120, 80)));
        // …it is a photo of its own in the catalog, in the original's collection, selected…
        let edit = app.read_with(cx, |app, _| {
            assert!(app.edit_in.dialog.is_none());
            let photo = app.photo();
            assert_ne!(photo.id, original);
            assert!(matches!(&photo.origin, Origin::File { path } if *path == tiff));
            assert_eq!((photo.name.as_str(), photo.rating, photo.keywords.as_slice()), ("beach-Edit.tif", 3, ["sea".to_string()].as_slice()));
            assert!(photo.settings.is_default() && !app.catalog.photo(original).settings.is_default());
            assert_eq!(photo.captured_at, app.catalog.photo(original).captured_at);
            assert_eq!(photo.history[0].value, "Retouch");
            assert!(app.visible_photos().contains(&photo.id), "it shows in the grid, without an import");
            assert!(app.catalog.collection(&collection).unwrap().members.contains(&photo.id));
            // …and the editor was given exactly that file, which is now watched.
            assert_eq!(app.edit_in.opened, [(editor_at.clone(), vec![tiff.clone()])]);
            assert_eq!(app.edit_in.watches.paths(), [tiff.clone()]);
            assert_eq!(app.edit_in.editor.as_deref(), Some(editor_at.as_path()), "the editor is remembered");
            photo.id
        });
        let before = thumb_of(edit, cx).expect("its thumbnail");
        assert!(colour_in(&before) > 60, "the sweep is in colour");

        // The backlog's check: the editor saves (here: black and white, and half the size),
        // and the grid shows the new file. Nothing is imported.
        let photos_before = app.read_with(cx, |app, _| app.catalog.len());
        let item = app.read_with(cx, |app, _| Item::of(app.catalog.photo(original)));
        let save_as = |settings: crate::imaging::Settings, edge: u32| {
            let item = Item { settings, ..item.clone() };
            let file_settings = ExportSettings { file_type: FileType::Tiff, resize: Some(Resize::LongEdge(edge)), ..ExportSettings::default() };
            crate::export::write_to(&item, &file_settings, &tiff).unwrap();
        };
        let mut mono = crate::imaging::Settings::default();
        mono.bw = true;
        save_as(mono, 60);
        // One look sees a new file that may still be being written; the next finds it settled.
        app.update(cx, |app, cx| app.check_external_edits(cx));
        edit_settle(cx);
        assert_eq!(thumb_of(edit, cx), Some(before.clone()), "not read while it may still be changing");
        app.update(cx, |app, cx| app.check_external_edits(cx));
        edit_settle(cx);
        let after = thumb_of(edit, cx).expect("the thumbnail of the saved file");
        assert!(colour_in(&after) <= 6, "the grid shows the editor's black and white: {}", colour_in(&after));
        app.read_with(cx, |app, _| {
            assert_eq!(app.catalog.len(), photos_before, "nothing was imported");
            assert_eq!(app.catalog.photo(edit).exif.dimensions, "60 × 40", "its new size is known");
            assert_eq!(app.catalog.photo(edit).file_size, std::fs::metadata(&tiff).ok().map(|m| m.len()));
            assert_eq!(app.selected, edit);
        });
        // Looking again finds nothing new.
        app.update(cx, |app, cx| {
            app.check_external_edits(cx);
            app.check_external_edits(cx);
        });
        edit_settle(cx);
        assert_eq!(thumb_of(edit, cx), Some(after.clone()));

        // In Develop the loupe follows a save too: the photo's source is read again. (Without
        // the zoom tiles' threads, which a test's scheduler can't follow.)
        let tile_workers = app.update(cx, |app, cx| {
            let workers = app.tile_workers.take();
            app.set_module(Module::Develop, cx);
            workers
        });
        edit_settle(cx);
        let loupe = |cx: &mut VisualTestContext| {
            app.read_with(cx, |app, _| {
                let image = app.loupe.image.borrow().clone().expect("a developed photo");
                (image.size(0).width.0, image.as_bytes(0).unwrap().to_vec())
            })
        };
        let (width, grey) = loupe(cx);
        assert_eq!(width, 60);
        assert!(colour_in(&grey) <= 6);
        save_as(Default::default(), 90);
        app.update(cx, |app, cx| {
            app.check_external_edits(cx);
            app.check_external_edits(cx);
        });
        edit_settle(cx);
        let (width, colour) = loupe(cx);
        assert_eq!(width, 90, "the loupe shows the file as it was saved");
        assert!(colour_in(&colour) > 60);
        app.update(cx, |app, cx| {
            app.set_module(Module::Library, cx);
            app.tile_workers = tile_workers;
        });
        edit_settle(cx);

        // The file itself: nothing new in the catalog, and the original is what is watched.
        app.update(cx, |app, cx| {
            app.edit_in.opened.clear();
            app.send_to_editor(vec![original], editor.clone(), Options { what: What::Original, ..Options::default() }, cx);
        });
        edit_settle(cx);
        app.read_with(cx, |app, _| {
            assert_eq!(app.catalog.len(), photos_before);
            assert_eq!(app.edit_in.opened, [(editor_at.clone(), vec![file.clone()])]);
            assert_eq!(app.edit_in.watches.paths(), [tiff.clone(), file.clone()]);
        });
        // A copy of the file, and a second copy with adjustments: each gets the next free name.
        app.update(cx, |app, cx| {
            app.edit_in.opened.clear();
            app.send_to_editor(vec![original], editor.clone(), Options { what: What::Copy, ..Options::default() }, cx);
        });
        edit_settle(cx);
        app.update(cx, |app, cx| app.send_to_editor(vec![original, edit], editor.clone(), Options { sixteen_bit: false, ..Options::default() }, cx));
        edit_settle(cx);
        let copies = [root.join("beach-Edit.jpg"), root.join("beach-Edit-2.tif"), root.join("beach-Edit-3.tif")];
        app.read_with(cx, |app, _| {
            assert_eq!(std::fs::read(&copies[0]).unwrap(), std::fs::read(&file).unwrap(), "the file, copied as it is");
            assert_eq!((bits_of(&copies[1]), bits_of(&copies[2])), (8, 8));
            assert_eq!(app.catalog.len(), photos_before + 3);
            // Two photos went out together: one command, two files.
            assert_eq!(app.edit_in.opened, [(editor_at.clone(), vec![copies[0].clone()]), (editor_at.clone(), copies[1..].to_vec())]);
            assert_eq!(app.edit_in.watches.paths().len(), 5);
        });

        // The watch list is the catalog's: it comes back with it, less the photos that have gone.
        let added: Vec<usize> = app.read_with(cx, |app, _| {
            app.catalog.photos().iter().filter(|p| matches!(&p.origin, Origin::File { path } if copies.contains(path))).map(|p| p.id).collect()
        });
        app.update(cx, |app, cx| {
            let stored = app.edit_in.watches.to_json();
            app.finish_remove(added.clone(), 0, Vec::new(), cx);
            app.restore_watches(Some(&stored), cx);
        });
        edit_settle(cx);
        assert_eq!(app.read_with(cx, |app, _| app.edit_in.watches.paths()), [tiff.clone(), file.clone()]);
        // A watched file whose photo has gone is let go when it next changes.
        app.update(cx, |app, cx| app.finish_remove(vec![edit], 0, Vec::new(), cx));
        save_as(mono, 60);
        app.update(cx, |app, cx| {
            app.check_external_edits(cx);
            app.check_external_edits(cx);
        });
        edit_settle(cx);
        assert_eq!(app.read_with(cx, |app, _| app.edit_in.watches.paths()), [file.clone()]);

        // A photo with no file of its own (a sample) can only go out as a rendering: the dialog
        // says so by offering nothing else.
        app.update(cx, |app, cx| {
            app.set_source(Source::All, cx);
            let sample = app.catalog.photos().iter().find(|p| matches!(p.origin, Origin::Sample(_))).expect("a sample photo").id;
            app.select(sample, cx);
            app.edit_in.options = Options { what: What::Original, ..Options::default() };
            app.edit_in(cx);
        });
        edit_settle(cx);
        app.read_with(cx, |app, cx| {
            let (_, panel, _) = app.edit_in.dialog.as_ref().expect("the Edit in dialog");
            assert_eq!(panel.read(cx).what.read(cx).value(), Some("adjusted"));
        });
        let cancel = cx.debug_bounds("edit-in-cancel").expect("Cancel");
        cx.simulate_click(cancel.center(), Modifiers::default());
        edit_settle(cx);
        assert!(app.read_with(cx, |app, _| app.edit_in.dialog.is_none() && app.edit_in.opened.len() == 2), "cancelling opens nothing");

        // Leave the catalog as it was found.
        app.update(cx, |app, cx| {
            app.finish_remove(vec![original], 0, Vec::new(), cx);
            app.catalog.delete_collection(&collection);
            app.edit_in.watches = Default::default();
            app.edit_in.options = Options::default();
            app.check_folders(cx);
        });
        edit_settle(cx);
    }

    // ------------------------------------------------------------ masking (L26)
    {
        use crate::imaging::masks::{Blend, Local, Shape};
        use crate::masking::{Destination, Kind};
        let mask_settle = |cx: &mut VisualTestContext| {
            for _ in 0..4 {
                settle(cx);
            }
        };
        // The loupe's pixel at a place on the photo (fractions of it): red, green, blue.
        let pixel_at = |at: [f32; 2], cx: &mut VisualTestContext| -> [i32; 3] {
            app.read_with(cx, |app, _| {
                let image = app.loupe.image.borrow().clone().expect("a developed photo");
                let (w, h) = (image.size(0).width.0 as usize, image.size(0).height.0 as usize);
                let (x, y) = (((at[0] * w as f32) as usize).min(w - 1), ((at[1] * h as f32) as usize).min(h - 1));
                let bytes = image.as_bytes(0).unwrap();
                let px = &bytes[(y * w + x) * 4..(y * w + x) * 4 + 4];
                [px[2] as i32, px[1] as i32, px[0] as i32]
            })
        };
        let brightness = |rgb: [i32; 3]| rgb[0] + rgb[1] + rgb[2];
        // Where a place on the photo is in the window.
        let on_screen = |at: [f32; 2], cx: &mut VisualTestContext| app.read_with(cx, |app, cx| app.mask_space(cx).expect("the loupe").to_screen(at));
        let drag_on_photo = |from: [f32; 2], to: [f32; 2], cx: &mut VisualTestContext| {
            let (a, b) = (on_screen(from, cx), on_screen(to, cx));
            cx.simulate_mouse_move(a, None, Modifiers::default());
            cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::default());
            for step in 1..=6 {
                let f = step as f32 / 6.0;
                cx.simulate_mouse_move(point(a.x + (b.x - a.x) * f, a.y + (b.y - a.y) * f), Some(MouseButton::Left), Modifiers::default());
            }
            cx.simulate_mouse_up(b, MouseButton::Left, Modifiers::default());
            for _ in 0..4 {
                settle(cx);
            }
        };
        let click = |selector: &'static str, cx: &mut VisualTestContext| {
            let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no {selector}"));
            cx.simulate_click(bounds.center(), Modifiers::default());
            for _ in 0..4 {
                settle(cx);
            }
        };
        let masks_of = |cx: &mut VisualTestContext| app.read_with(cx, |app, _| (*app.masks()).clone());

        let (photo, settings, steps) = app.update(cx, |app, cx| {
            app.set_module(Module::Library, cx);
            app.set_library_view(crate::app::LibraryView::Grid, cx);
            app.set_source(Source::All, cx);
            app.set_filter(crate::filter::LibraryFilter::default(), cx);
            let id = app.visible_photos()[0];
            app.select(id, cx);
            app.set_module(Module::Develop, cx);
            app.set_zoom(crate::app::Zoom::Fit, cx);
            let settings = app.photo().settings;
            app.edit(cx, |photo| photo.settings = Default::default());
            (app.proof.on, app.reference.on) = (false, false);
            (id, settings, app.photo().history.len())
        });
        mask_settle(cx);
        cx.update(|window, cx| {
            let focus = app.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        let (face, sky, ground, corner) = ([0.5, 0.55], [0.2, 0.08], [0.8, 0.9], [0.04, 0.96]);
        let plain = [face, sky, ground, corner].map(|at| pixel_at(at, cx));
        assert!(cx.debug_bounds("mask-panel").is_none());

        // ⇧W opens the Masks panel; with no mask yet there is only the choice of a shape.
        cx.simulate_keystrokes("shift-w");
        mask_settle(cx);
        assert!(app.read_with(cx, |app, _| app.masking.on && app.masks().masks.is_empty()));
        assert!(cx.debug_bounds("mask-panel").is_some() && cx.debug_bounds("mask-list").is_none());

        // A radial gradient, dragged out from the "face": a mask of its own, and a history step.
        click("mask-new-radial", cx);
        assert_eq!(app.read_with(cx, |app, _| app.masking.pending), Some(Kind::Radial));
        drag_on_photo(face, [0.62, 0.55], cx);
        app.read_with(cx, |app, _| {
            let masks = app.masks();
            assert_eq!(masks.masks.len(), 1);
            let (mask, component) = (&masks.masks[0], &masks.masks[0].components[0]);
            assert_eq!((mask.name.as_str(), mask.on, mask.components.len(), component.blend), ("Mask 1", true, 1, Blend::Add));
            let Shape::Radial { centre, radius, .. } = component.shape else { panic!("a radial gradient") };
            assert!((centre[0] - 0.5).abs() < 0.01 && (centre[1] - 0.55).abs() < 0.01 && (radius[0] - 0.12).abs() < 0.01, "{centre:?} {radius:?}");
            assert_eq!(app.photo().history.len(), steps + 1, "one step for the whole drag");
            assert_eq!((app.photo().history[0].label.as_str(), app.photo().history[0].value.as_str()), ("Mask", "New radial gradient"));
            assert_eq!((app.selected_mask(), app.masking.pending), (Some(0), None));
        });
        assert!(cx.debug_bounds("mask-list").is_some() && cx.debug_bounds("layer-row-m0c0").is_some(), "the mask and its component are listed");

        // Its sliders change the photo only where it applies. (O hides the overlay to see it.)
        cx.simulate_keystrokes("o");
        app.update(cx, |app, cx| app.set_mask_local(Local::Exposure, 1.0, cx));
        mask_settle(cx);
        assert!(!app.read_with(cx, |app, _| app.masking.overlay));
        let lit = [face, sky, ground, corner].map(|at| pixel_at(at, cx));
        assert!(brightness(lit[0]) > brightness(plain[0]) + 30, "the face is a stop brighter: {:?} from {:?}", lit[0], plain[0]);
        assert_eq!(lit[1..], plain[1..], "nothing outside the mask moved");

        // A linear gradient over the sky, as a second mask: darker at the top, fading out lower down.
        app.update(cx, |app, cx| {
            app.masking.into = Destination::NewMask;
            app.start_component(Kind::Linear, cx);
        });
        mask_settle(cx);
        drag_on_photo([0.5, 0.15], [0.5, 0.4], cx);
        app.update(cx, |app, cx| app.set_mask_local(Local::Exposure, -1.0, cx));
        mask_settle(cx);
        // And a brushed edit on the ground, as a third: painted with real strokes.
        app.update(cx, |app, cx| {
            app.masking.into = Destination::NewMask;
            app.masking.brush.size = 40.0;
            app.start_component(Kind::Brush, cx);
        });
        mask_settle(cx);
        drag_on_photo([0.7, 0.9], [0.9, 0.9], cx);
        app.update(cx, |app, cx| app.set_mask_local(Local::Exposure, 0.8, cx));
        mask_settle(cx);
        app.read_with(cx, |app, _| {
            let masks = app.masks();
            assert_eq!(masks.masks.iter().map(|m| m.components[0].shape.kind()).collect::<Vec<_>>(), ["radial", "linear", "brush"]);
            let Shape::Brush { strokes } = &masks.masks[2].components[0].shape else { panic!() };
            assert_eq!(strokes.len(), 1);
            assert!(strokes[0].dabs.len() >= 4, "a stroke is a run of dabs: {}", strokes[0].dabs.len());
            assert!(strokes[0].dabs.iter().all(|dab| (dab.y - 0.9).abs() < 0.02 && dab.like.is_none()));
            assert_eq!(app.photo().history[0].value, "Mask 3: Exposure +0.80");
        });
        // The backlog's check, in the app: the three combine, each where it was put.
        let all = [face, sky, ground, corner].map(|at| pixel_at(at, cx));
        assert!(brightness(all[0]) > brightness(plain[0]) + 30, "the radial mask still lights the face");
        assert!(brightness(all[1]) < brightness(plain[1]) - 20, "the gradient darkens the sky: {:?} from {:?}", all[1], plain[1]);
        assert!(brightness(all[2]) > brightness(plain[2]) + 15, "the brushed ground is lighter: {:?} from {:?}", all[2], plain[2]);
        assert_eq!(all[3], plain[3], "and where no mask reaches, the photo is as it was");

        // O shows where the selected mask applies, in its colour.
        cx.simulate_keystrokes("o");
        mask_settle(cx);
        let shown = pixel_at(ground, cx);
        assert!(shown[0] > shown[1] + 40 && shown[0] > shown[2] + 40, "the brushed part is tinted red: {shown:?}");
        assert_eq!(pixel_at(corner, cx), plain[3]);
        cx.simulate_keystrokes("o");
        mask_settle(cx);

        // They survive history: back before the brush's slider, the stroke and the brush mask, then forward again.
        let masks_now = masks_of(cx);
        for _ in 0..3 {
            cx.simulate_keystrokes("secondary-z");
        }
        mask_settle(cx);
        assert_eq!(masks_of(cx).masks.len(), 2, "three steps back there are two masks");
        assert_eq!(app.read_with(cx, |app, _| app.selected_mask()), Some(1), "the selection lets go of a mask that is gone");
        assert_eq!(pixel_at(ground, cx), plain[2]);
        for _ in 0..3 {
            cx.simulate_keystrokes("secondary-shift-z");
        }
        mask_settle(cx);
        assert_eq!(masks_of(cx), masks_now);
        // …and a restart: the catalog file holds them, for the photo and for its history.
        app.update(cx, |app, cx| app.save_now(cx));
        mask_settle(cx);
        app.read_with(cx, |app, _| {
            let stored = crate::save::lock(app.db.as_ref().unwrap()).load().unwrap().unwrap();
            let saved = stored.photo(photo);
            assert_eq!(*saved.settings.masks.get(), masks_now);
            assert_eq!(saved.settings, app.photo().settings);
            assert!(saved.history.iter().any(|step| step.settings.masks.get().masks.len() == 1), "earlier steps keep their own masks");
        });
        // …and export: at full size the three are where the loupe shows them.
        let exported = app.read_with(cx, |app, _| {
            let item = crate::export::Item::of(app.photo());
            crate::export::render(&item, &crate::export::ExportSettings::default(), &std::sync::atomic::AtomicBool::new(false)).unwrap()
        });
        let export_at = |at: [f32; 2]| {
            let (w, h) = (exported.width() as f32, exported.height() as f32);
            let px = exported.get_pixel(((at[0] * w) as u32).min(exported.width() - 1), ((at[1] * h) as u32).min(exported.height() - 1));
            [px[0], px[1], px[2]].map(|c| (c >> 8) as i32)
        };
        assert!(exported.width() > 3000, "a full-size export: {} px wide", exported.width());
        for (i, at) in [face, sky, ground, corner].into_iter().enumerate() {
            let (out, seen) = (export_at(at), all[i]);
            assert!((0..3).all(|c| (out[c] - seen[c]).abs() <= 6), "place {i}: exported {out:?}, the loupe shows {seen:?}");
        }

        // The list selects, and the handles move what is selected: the radial's centre, dragged.
        click("layer-row-m0c0", cx);
        assert_eq!(app.read_with(cx, |app, _| app.selected_component()), Some((0, 0)));
        let before = app.read_with(cx, |app, _| app.photo().history.len());
        drag_on_photo(face, [0.4, 0.5], cx);
        app.read_with(cx, |app, _| {
            let Shape::Radial { centre, radius, .. } = app.masks().masks[0].components[0].shape else { panic!() };
            assert!((centre[0] - 0.4).abs() < 0.01 && (centre[1] - 0.5).abs() < 0.01 && (radius[0] - 0.12).abs() < 0.01, "{centre:?} {radius:?}");
            assert_eq!(app.photo().history.len(), before + 1);
            assert_eq!(app.photo().history[0].value, "Mask 1: move radial gradient");
        });
        // A press that isn't on a handle leaves a gradient alone.
        drag_on_photo([0.9, 0.2], [0.95, 0.3], cx);
        assert_eq!(app.read_with(cx, |app, _| app.photo().history.len()), before + 1);

        // Subtract: a brush stroke through the radial mask takes that part out of it.
        app.update(cx, |app, cx| {
            app.masking.into = Destination::Selected(Blend::Subtract);
            app.start_component(Kind::Brush, cx);
        });
        mask_settle(cx);
        drag_on_photo([0.36, 0.5], [0.44, 0.5], cx);
        app.read_with(cx, |app, _| {
            let masks = app.masks();
            assert_eq!(masks.masks[0].components.len(), 2);
            assert_eq!((masks.masks[0].components[1].shape.kind(), masks.masks[0].components[1].blend), ("brush", Blend::Subtract));
            assert_eq!(app.selected_component(), Some((0, 1)));
        });
        let hole = pixel_at([0.4, 0.5], cx);
        let rim = pixel_at([0.4, 0.42], cx);
        assert!(brightness(rim) > brightness(hole) + 15, "the brushed-out middle is no longer lit: {hole:?} against {rim:?}");
        // The eraser takes paint back; auto mask keeps a colour beside each dab.
        app.update(cx, |app, _| (app.masking.brush.erase, app.masking.brush.auto) = (true, true));
        drag_on_photo([0.36, 0.5], [0.44, 0.5], cx);
        app.read_with(cx, |app, _| {
            let Shape::Brush { strokes } = &app.masks().masks[0].components[1].shape else { panic!() };
            assert_eq!(strokes.len(), 2);
            assert!(strokes[1].erase && strokes[1].dabs.iter().all(|dab| dab.like.is_some()));
            assert_eq!(app.photo().history[0].value, "Mask 1: erase");
        });
        assert!(brightness(pixel_at([0.4, 0.5], cx)) > brightness(hole) + 10, "erased, the subtraction is undone there");
        app.update(cx, |app, _| (app.masking.brush.erase, app.masking.brush.auto) = (false, false));

        // Invert, duplicate, the eye, and delete, from the panel.
        click("layer-row-m1", cx);
        assert!(app.read_with(cx, |app, _| app.masking.whole && app.selected_mask() == Some(1)));
        click("mask-invert", cx);
        assert!(masks_of(cx).masks[1].invert);
        click("mask-invert", cx);
        click("mask-duplicate", cx);
        app.read_with(cx, |app, _| {
            let masks = app.masks();
            assert_eq!(masks.masks.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Mask 1", "Mask 2", "Mask 2 copy", "Mask 3"]);
            assert_eq!(masks.masks[2].adjust, masks.masks[1].adjust);
            assert_eq!(app.selected_mask(), Some(2));
        });
        // The list's eye switches a mask off without deleting it.
        click("layer-visible-m2", cx);
        assert!(!masks_of(cx).masks[2].on);
        assert!(cx.debug_bounds("layer-lock-m0c0").is_none(), "the list has no locks");
        click("layer-row-m2", cx);
        click("mask-delete", cx);
        assert_eq!(masks_of(cx).masks.iter().map(|m| m.name.clone()).collect::<Vec<_>>(), ["Mask 1", "Mask 2", "Mask 3"]);
        // A component deleted leaves its mask; the last one takes the mask with it.
        click("layer-row-m0c1", cx);
        click("mask-delete", cx);
        assert_eq!(masks_of(cx).masks[0].components.len(), 1);
        click("mask-delete", cx);
        assert_eq!(masks_of(cx).masks.iter().map(|m| m.name.clone()).collect::<Vec<_>>(), ["Mask 2", "Mask 3"]);

        // A virtual copy takes the masks with it, and then they are its own.
        let copy = app.update(cx, |app, cx| {
            app.create_virtual_copies(cx);
            app.selected
        });
        mask_settle(cx);
        app.update(cx, |app, cx| app.set_mask_local(Local::Contrast, 40.0, cx));
        mask_settle(cx);
        app.read_with(cx, |app, _| {
            assert_eq!(app.catalog.photo(copy).settings.masks.get().masks.len(), 2);
            assert_ne!(app.catalog.photo(copy).settings.masks, app.catalog.photo(photo).settings.masks);
            assert_eq!(app.catalog.photo(photo).settings.masks.get().masks[app.selected_mask().unwrap()].adjust.get(Local::Contrast), 0.0);
        });

        // Esc drops a gradient that is waiting to be drawn, then puts the tool away.
        click("mask-new-linear", cx);
        cx.simulate_keystrokes("escape");
        mask_settle(cx);
        assert!(app.read_with(cx, |app, _| app.masking.on && app.masking.pending.is_none()));
        cx.simulate_keystrokes("escape");
        mask_settle(cx);
        assert!(!app.read_with(cx, |app, _| app.masking.on));
        assert!(cx.debug_bounds("mask-panel").is_none());
        assert!(app.read_with(cx, |app, _| app.loupe.marks.borrow().is_none()), "nothing of the tool is left on the photo");

        // Leave the catalog as it was found.
        app.update(cx, |app, cx| {
            app.remove_virtual_copies(vec![copy], cx);
            app.select(photo, cx);
            app.edit(cx, |photo| photo.settings = settings);
        });
        mask_settle(cx);
    }

    // ------------------------------------------------------------ found and range masks (L27)
    {
        use crate::imaging::detect::{Detect, Map, Part};
        use crate::imaging::masks::{Local, Range, Shape};
        use std::sync::atomic::{AtomicUsize, Ordering};
        // Stand-ins for the detectors, so the test knows where things are: the sky is the top
        // two fifths, the subject a block in the middle, an object fills its box, and there
        // are no people. Every search is counted.
        static SEARCHES: AtomicUsize = AtomicUsize::new(0);
        fn stand_in(what: &Detect, source: &crate::imaging::SourceImage) -> Result<Map, String> {
            SEARCHES.fetch_add(1, Ordering::SeqCst);
            let scale = 256.0 / source.width.max(source.height) as f32;
            let (w, h) = ((source.width as f32 * scale).round() as u32, (source.height as f32 * scale).round() as u32);
            let subject = |x: f32, y: f32| (0.35..0.65).contains(&x) && (0.45..0.8).contains(&y);
            let mut data = Vec::with_capacity((w * h) as usize);
            for row in 0..h {
                for column in 0..w {
                    let (x, y) = ((column as f32 + 0.5) / w as f32, (row as f32 + 0.5) / h as f32);
                    let inside = match what {
                        Detect::Sky => y < 0.4,
                        Detect::Subject | Detect::CutoutSubject => subject(x, y),
                        Detect::Background => !subject(x, y),
                        Detect::Object { rect } => x >= rect[0] && x <= rect[2] && y >= rect[1] && y <= rect[3],
                        Detect::Person(_) => return Err("No people were found in this photo".into()),
                    };
                    data.push(if inside { 255 } else { 0 });
                }
            }
            Ok(Map { width: w, height: h, data })
        }
        let find_settle = |cx: &mut VisualTestContext| {
            for _ in 0..5 {
                settle(cx);
            }
        };
        let pixel_at = |at: [f32; 2], cx: &mut VisualTestContext| -> i32 {
            app.read_with(cx, |app, _| {
                let image = app.loupe.image.borrow().clone().expect("a developed photo");
                let (w, h) = (image.size(0).width.0 as usize, image.size(0).height.0 as usize);
                let (x, y) = (((at[0] * w as f32) as usize).min(w - 1), ((at[1] * h as f32) as usize).min(h - 1));
                let px = &image.as_bytes(0).unwrap()[(y * w + x) * 4..(y * w + x) * 4 + 3];
                px[0] as i32 + px[1] as i32 + px[2] as i32
            })
        };
        let click = |selector: &'static str, cx: &mut VisualTestContext| {
            let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no {selector}"));
            cx.simulate_click(bounds.center(), Modifiers::default());
            for _ in 0..5 {
                settle(cx);
            }
        };
        let shape_of = |mask: usize, component: usize, cx: &mut VisualTestContext| app.read_with(cx, |app, _| app.masks().masks[mask].components[component].shape.clone());
        let on_screen = |at: [f32; 2], cx: &mut VisualTestContext| app.read_with(cx, |app, cx| app.mask_space(cx).expect("the loupe").to_screen(at));

        let (photo, other, settings, stamp) = app.update(cx, |app, cx| {
            app.finder.detector = stand_in;
            app.finder.depth = |_| None;
            app.set_module(Module::Library, cx);
            app.set_library_view(crate::app::LibraryView::Grid, cx);
            app.set_source(Source::All, cx);
            app.set_filter(crate::filter::LibraryFilter::default(), cx);
            let id = app.visible_photos()[0];
            // Another photo whose pixels can be read: a sample. (Earlier sections left photos whose files have gone.)
            let other = app.catalog.photos().iter().find(|p| p.id != id && matches!(p.origin, crate::catalog::Origin::Sample(_))).expect("a second sample").id;
            app.select(id, cx);
            app.set_module(Module::Develop, cx);
            app.set_zoom(crate::app::Zoom::Fit, cx);
            let settings = app.photo().settings;
            app.edit(cx, |photo| photo.settings = Default::default());
            if !app.masking.on {
                app.toggle_masking(cx);
            }
            app.masking.overlay = false;
            app.masking.into = crate::masking::Destination::NewMask;
            (id, other, settings, app.source_stamp(id))
        });
        find_settle(cx);
        let (sky, subject, ground) = ([0.5, 0.1], [0.5, 0.6], [0.05, 0.95]);
        let plain = [sky, subject, ground].map(|at| pixel_at(at, cx));
        let steps = app.read_with(cx, |app, _| app.photo().history.len());
        let searches = SEARCHES.load(Ordering::SeqCst);

        // Select Sky: the component is there at once, the search runs in the background, and
        // its map is written into the masks without a history step of its own.
        click("mask-find-sky", cx);
        let Shape::Detected { what, map, of } = shape_of(0, 0, cx) else { panic!("a found component") };
        assert_eq!((what, of.as_str()), (Detect::Sky, stamp.as_str()));
        let sky_map = map.expect("the sky was found");
        assert_eq!(SEARCHES.load(Ordering::SeqCst), searches + 1);
        app.read_with(cx, |app, _| {
            assert_eq!(app.photo().history.len(), steps + 1);
            assert_eq!(app.photo().history[0].value, "New sky");
            assert_eq!(app.photo().history[0].settings.masks, app.photo().settings.masks, "the step holds the mask with its map");
            assert_eq!(crate::imaging::masks::known_map(&stamp, "sky"), Some(sky_map), "what was found is on record for the photo");
            assert_eq!(app.found_state(&app.masks().masks[0].components[0].shape).as_deref(), Some("Found for this photo"));
        });
        assert!(cx.debug_bounds("mask-found-state").is_some() && cx.debug_bounds("mask-find-again").is_some());
        // Its sliders work where the sky is, and nowhere else.
        app.update(cx, |app, cx| app.set_mask_local(Local::Exposure, -1.0, cx));
        find_settle(cx);
        let darkened = [sky, subject, ground].map(|at| pixel_at(at, cx));
        assert!(darkened[0] < plain[0] - 20, "the sky is a stop darker: {} from {}", darkened[0], plain[0]);
        assert_eq!(darkened[1..], plain[1..]);

        // The sky again, as another mask: it is on record, so nothing is searched for.
        app.update(cx, |app, cx| {
            app.masking.into = crate::masking::Destination::NewMask;
            app.find_in_photo(Detect::Sky, cx);
        });
        find_settle(cx);
        assert!(matches!(shape_of(1, 0, cx), Shape::Detected { map: Some(map), .. } if map == sky_map));
        assert_eq!(SEARCHES.load(Ordering::SeqCst), searches + 1, "found once for a photo");
        click("mask-delete", cx);

        // The subject, intersected with a luminance range: both kinds combine like any other.
        app.update(cx, |app, cx| {
            app.masking.into = crate::masking::Destination::NewMask;
            app.find_in_photo(Detect::Subject, cx);
        });
        find_settle(cx);
        app.update(cx, |app, cx| app.set_mask_local(Local::Exposure, 1.0, cx));
        find_settle(cx);
        let lit = [sky, subject, ground].map(|at| pixel_at(at, cx));
        assert!(lit[1] > plain[1] + 20, "the subject is a stop brighter: {} from {}", lit[1], plain[1]);
        assert_eq!((lit[0], lit[2]), (darkened[0], plain[2]));
        app.update(cx, |app, cx| app.masking.into = crate::masking::Destination::Selected(crate::imaging::masks::Blend::Intersect));
        click("mask-range-luminance", cx);
        let Shape::Range { range: Range::Luminance { low, high, .. }, .. } = shape_of(1, 1, cx) else { panic!("a luminance range") };
        assert!(low < high);
        assert_eq!(app.read_with(cx, |app, _| app.masks().masks[1].components[1].blend), crate::imaging::masks::Blend::Intersect);
        // A range that holds nothing leaves nothing of the mask: the subject is as it was.
        app.update(cx, |app, cx| {
            app.set_range("to", cx, |range| {
                if let Range::Luminance { low, high, feather } = range {
                    (*low, *high, *feather) = (0.0, 0.0, 0.0);
                }
            })
        });
        find_settle(cx);
        assert!((pixel_at(subject, cx) - plain[1]).abs() <= 3, "nothing is that dark: the intersection is empty");
        // The panel's sliders drive it: To, back up to everything.
        let range_slider = app.read_with(cx, |app, _| app.masking.controls.range[1].clone());
        range_slider.update(cx, |_, cx| cx.emit(mkit::precision_slider::ChangeRequested(100.0)));
        find_settle(cx);
        assert!(matches!(shape_of(1, 1, cx), Shape::Range { range: Range::Luminance { high, .. }, .. } if high == 1.0));
        assert!(pixel_at(subject, cx) > plain[1] + 20);

        // A colour range starts from a click on the photo, and another click picks again.
        app.update(cx, |app, cx| app.masking.into = crate::masking::Destination::NewMask);
        click("mask-range-colour", cx);
        assert_eq!(app.read_with(cx, |app, _| app.masking.picking), Some(crate::masking::Pick::Colour));
        let spot = on_screen(sky, cx);
        cx.simulate_mouse_move(spot, None, Modifiers::default());
        cx.simulate_click(spot, Modifiers::default());
        find_settle(cx);
        let Shape::Range { range: Range::Colour { like: first, tolerance }, .. } = shape_of(2, 0, cx) else { panic!("a colour range") };
        assert!(tolerance > 0.0 && tolerance < 1.0);
        assert!(cx.debug_bounds("mask-range-swatch").is_some());
        let spot = on_screen(ground, cx);
        cx.simulate_mouse_move(spot, None, Modifiers::default());
        cx.simulate_click(spot, Modifiers::default());
        find_settle(cx);
        let Shape::Range { range: Range::Colour { like: second, .. }, .. } = shape_of(2, 0, cx) else { panic!() };
        assert_ne!(first, second, "the ground is another colour than the sky");
        // Depth needs a file with a depth map: a sample has none, and no component is made.
        click("mask-range-depth", cx);
        assert_eq!(app.read_with(cx, |app, _| app.masks().masks.len()), 3);

        // An object: a box dragged on the photo.
        app.update(cx, |app, cx| app.masking.into = crate::masking::Destination::NewMask);
        click("mask-find-object", cx);
        let (a, b) = (on_screen([0.7, 0.2], cx), on_screen([0.9, 0.5], cx));
        cx.simulate_mouse_move(a, None, Modifiers::default());
        cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(point(a.x + (b.x - a.x) * 0.5, a.y + (b.y - a.y) * 0.5), Some(MouseButton::Left), Modifiers::default());
        assert!(app.read_with(cx, |app, _| app.masking.box_being_drawn().is_some()));
        cx.simulate_mouse_move(b, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(b, MouseButton::Left, Modifiers::default());
        find_settle(cx);
        let Shape::Detected { what: Detect::Object { rect }, map, .. } = shape_of(3, 0, cx) else { panic!("an object") };
        assert!((rect[0] - 0.7).abs() < 0.01 && (rect[1] - 0.2).abs() < 0.01 && (rect[2] - 0.9).abs() < 0.01 && (rect[3] - 0.5).abs() < 0.01, "{rect:?}");
        assert!(map.is_some() && app.read_with(cx, |app, _| app.masking.picking.is_none()));

        // People, and there are none: the component says so, and isn't searched for again
        // until Find again asks.
        let before = SEARCHES.load(Ordering::SeqCst);
        app.update(cx, |app, cx| {
            app.masking.into = crate::masking::Destination::NewMask;
            app.find_in_photo(Detect::Person(Part::Hair), cx);
        });
        find_settle(cx);
        find_settle(cx);
        assert!(matches!(shape_of(4, 0, cx), Shape::Detected { what: Detect::Person(Part::Hair), map: None, .. }));
        assert_eq!(SEARCHES.load(Ordering::SeqCst), before + 1, "what wasn't there isn't looked for on every frame");
        assert_eq!(app.read_with(cx, |app, _| app.found_state(&app.masks().masks[4].components[0].shape)), Some("No people were found in this photo".to_string()));
        click("mask-find-again", cx);
        assert_eq!(SEARCHES.load(Ordering::SeqCst), before + 2);
        click("mask-delete", cx);

        // History and the catalog hold the found masks with their maps.
        let masks_now = app.read_with(cx, |app, _| (*app.masks()).clone());
        cx.update(|window, cx| {
            let focus = app.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.simulate_keystrokes("secondary-z");
        cx.simulate_keystrokes("secondary-shift-z");
        find_settle(cx);
        assert_eq!(app.read_with(cx, |app, _| (*app.masks()).clone()), masks_now);
        app.update(cx, |app, cx| app.save_now(cx));
        find_settle(cx);
        app.read_with(cx, |app, _| {
            let stored = crate::save::lock(app.db.as_ref().unwrap()).load().unwrap().unwrap();
            assert_eq!(*stored.photo(photo).settings.masks.get(), masks_now);
            let map = crate::imaging::masks::map(sky_map).expect("the sky's map");
            assert!(map.data.first() == Some(&255) && map.data.last() == Some(&0), "sky at the top, none at the bottom");
        });

        // The same masks on another photo (a paste, a sync): what they find is found there.
        let before = SEARCHES.load(Ordering::SeqCst);
        app.update(cx, |app, cx| {
            let masks = app.photo().settings.masks;
            app.catalog.photo_mut(other).settings.masks = masks;
            app.ensure_found(other, cx);
        });
        find_settle(cx);
        app.read_with(cx, |app, _| {
            let theirs = app.catalog.photo(other).settings.masks.get();
            let Shape::Detected { what: Detect::Sky, map, of } = &theirs.masks[0].components[0].shape else { panic!() };
            assert!(map.is_some() && *of == app.source_stamp(other) && *of != stamp, "found for the photo it landed on");
            assert_ne!(app.catalog.photo(other).settings.masks, app.photo().settings.masks);
        });
        assert_eq!(SEARCHES.load(Ordering::SeqCst), before + 3, "its sky, its subject and its object");

        // Leave the catalog as it was found.
        app.update(cx, |app, cx| {
            app.finder = Default::default();
            app.catalog.photo_mut(other).settings.masks = Default::default();
            app.close_masking(cx);
            app.masking.overlay = true;
            app.select(photo, cx);
            app.edit(cx, |photo| photo.settings = settings);
        });
        find_settle(cx);
    }

    // L29: colour management. A photo in Display P3 keeps the colours sRGB can't hold, and
    // everything painted is written for the display the window is on.
    {
        use crate::catalog::{Origin, Photo, Source};
        use crate::imaging::encode::{self, CatalogFields, Encoding, Format, MetadataOptions, MetadataScope};
        use crate::imaging::output::{ColorSpace, Rgb16};
        use crate::imaging::space::{self, Target};
        let colour_settle = |cx: &mut VisualTestContext| {
            for _ in 0..6 {
                settle(cx);
            }
        };
        // A Display P3 file of two patches: P3's own red, and sRGB's red as P3 writes it.
        let root = dir.join("colour-test");
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let file = root.join("patches.png");
        let p3_profile = root.join("Display P3.icc");
        let srgb_profile = root.join("sRGB.icc");
        std::fs::write(&p3_profile, space::named_icc(ColorSpace::DisplayP3).unwrap()).unwrap();
        std::fs::write(&srgb_profile, space::named_icc(ColorSpace::Srgb).unwrap()).unwrap();
        let chart = Rgb16::from_fn(120, 80, |x, _| if x < 60 { image::Rgb([65535, 0, 0]) } else { image::Rgb([234 * 257, 51 * 257, 35 * 257]) });
        let encoding = Encoding {
            format: Format::Png,
            quality: 1.0,
            lossless: false,
            sixteen_bit: false,
            space: ColorSpace::DisplayP3,
            source: None,
            metadata: MetadataOptions { scope: MetadataScope::All, strip_location: false, strip_personal: false },
            fields: CatalogFields::default(),
        };
        std::fs::write(&file, encode::encode(&chart, &encoding).unwrap()).unwrap();
        let (id, tile_workers) = app.update(cx, |app, cx| {
            app.set_module(Module::Library, cx);
            app.set_library_view(crate::app::LibraryView::Grid, cx);
            app.set_filter(crate::filter::LibraryFilter::default(), cx);
            if app.proof.on {
                app.toggle_soft_proofing(cx);
            }
            let id = app.catalog.next_id();
            let photo = Photo {
                id,
                name: "patches.png".into(),
                folder: "colour-test".into(),
                origin: Origin::File { path: file.clone() },
                copy_of: None,
                copy_name: String::new(),
                settings: Default::default(),
                as_shot: None,
                proof: None,
                ..app.catalog.photos()[0].clone()
            };
            app.catalog.add_photos([photo]);
            let collection = app.catalog.create_collection("Colour test", None, false, None);
            app.catalog.add_to_collection(&collection, &[id]);
            app.set_source(Source::Collection(collection), cx);
            app.select(id, cx);
            // (Without the zoom tiles' threads, which a test's scheduler can't follow.)
            let workers = app.tile_workers.take();
            app.set_module(Module::Develop, cx);
            (id, workers)
        });
        colour_settle(cx);
        // The two patches in the loupe, and in the photo's thumbnail: red, green, blue.
        let patches = |bytes: &[u8], width: usize, height: usize| {
            let at = |x: usize| {
                let i = (height / 2 * width + x) * 4;
                [bytes[i + 2] as i32, bytes[i + 1] as i32, bytes[i] as i32]
            };
            (at(width / 4), at(width * 3 / 4))
        };
        let loupe = |cx: &mut VisualTestContext| {
            app.read_with(cx, |app, _| {
                let image = app.loupe.image.borrow().clone().expect("a developed photo");
                let size = image.size(0);
                patches(image.as_bytes(0).unwrap(), size.width.0 as usize, size.height.0 as usize)
            })
        };
        let thumb = |cx: &mut VisualTestContext| {
            app.read_with(cx, |app, _| {
                app.thumbs.get(&id).map(|thumb| {
                    let size = thumb.image.size(0);
                    patches(thumb.image.as_bytes(0).unwrap(), size.width.0 as usize, size.height.0 as usize)
                })
            })
        };
        let near = |got: [i32; 3], want: [i32; 3]| (0..3).all(|c| (got[c] - want[c]).abs() <= 1);

        // On an sRGB display there is one red for both, as there always was.
        assert!(app.read_with(cx, |app, _| app.preview.space.is_srgb() && space::display().is_srgb()));
        let (own, srgb_red) = loupe(cx);
        assert!(near(own, [255, 0, 0]) && near(srgb_red, [255, 0, 0]), "sRGB display: {own:?} {srgb_red:?}");
        let (own, srgb_red) = thumb(cx).expect("the filmstrip's thumbnail");
        assert!(near(own, [255, 0, 0]) && near(srgb_red, [255, 0, 0]), "sRGB thumbnail: {own:?} {srgb_red:?}");

        // The window moves to a Display P3 display: the loupe is developed again, into the
        // display's space, and the file's own values come out as they went in.
        let p3 = Target::of(ColorSpace::DisplayP3);
        app.update(cx, |app, cx| {
            app.use_display(p3.clone(), cx);
            assert!(app.thumbs.is_empty(), "every thumbnail was made for the other display");
        });
        colour_settle(cx);
        assert!(app.read_with(cx, |app, _| app.preview.space == p3 && space::display() == p3));
        let (own, srgb_red) = loupe(cx);
        assert!(near(own, [255, 0, 0]) && near(srgb_red, [234, 51, 35]), "Display P3: {own:?} {srgb_red:?}");
        // Thumbnails are sRGB's colours, written for the display: sRGB's red, not the display's.
        let (own, srgb_red) = thumb(cx).expect("the thumbnail, made again");
        assert!(near(own, [234, 51, 35]) && near(srgb_red, [234, 51, 35]), "P3 thumbnail: {own:?} {srgb_red:?}");

        // An edit keeps the wide colour wide: a third of a stop down, P3's red is still on
        // the display's red axis, which sRGB's red never was.
        app.update(cx, |app, cx| app.edit(cx, |photo| photo.set_param(Param::Exposure, -0.5)));
        colour_settle(cx);
        let (own, srgb_red) = loupe(cx);
        assert!(own[0] < 250 && own[0] > 150 && own[1] <= 2 && own[2] <= 2, "{own:?}");
        assert!(srgb_red[1] > 20 && srgb_red[2] > 15, "{srgb_red:?}");
        app.update(cx, |app, cx| app.edit(cx, |photo| photo.set_param(Param::Exposure, 0.0)));
        colour_settle(cx);

        // Soft proofing starts from the proofing space and ends in the display's: against
        // Display P3 itself both patches are inside the destination and shown as they are.
        app.update(cx, |app, cx| {
            app.use_proof_profile(&p3_profile, cx);
            if !app.proof.on {
                app.toggle_soft_proofing(cx);
            }
        });
        colour_settle(cx);
        colour_settle(cx);
        app.read_with(cx, |app, _| {
            let pass = app.proof_pass().expect("the proof's table");
            assert!(pass.proof.name().contains("P3"), "{}", pass.proof.name());
            assert!(app.preview.space.through_table() && app.preview.space == pass.space(), "developed through the proof");
        });
        let (own, srgb_red) = loupe(cx);
        assert!((0..3).all(|c| (own[c] - [255, 0, 0][c]).abs() <= 3), "proofed for P3: {own:?}");
        assert!((0..3).all(|c| (srgb_red[c] - [234, 51, 35][c]).abs() <= 3), "proofed for P3: {srgb_red:?}");
        // The gamut warning is asked about the photo's own colours now, not about what sRGB
        // had made of them: a colour between the two gamuts is inside Display P3 and
        // outside sRGB.
        app.update(cx, |app, cx| {
            if !app.proof.warn {
                app.toggle_gamut_warning(cx);
            }
            let pass = app.proof_pass().unwrap();
            // (The table takes the pipeline's values: sRGB-encoded, mirrored below zero.)
            let asked = |light: [f32; 3]| light.map(|c| if c < 0.0 { -crate::imaging::develop::encode_srgb(-c) } else { crate::imaging::develop::encode_srgb(c) });
            // A green well inside Display P3 and well outside sRGB: P3's (60, 220, 60).
            assert!(!pass.proof.outside(asked([-0.1055, 0.744, -0.0076])), "a P3 green is inside Display P3");
            assert!(!pass.proof.outside(asked([0.5, 0.2, 0.2])));
            app.use_proof_profile(&srgb_profile, cx);
        });
        colour_settle(cx);
        colour_settle(cx);
        app.read_with(cx, |app, _| {
            let pass = app.proof_pass().expect("the table for sRGB");
            let asked = |light: [f32; 3]| light.map(|c| if c < 0.0 { -crate::imaging::develop::encode_srgb(-c) } else { crate::imaging::develop::encode_srgb(c) });
            assert!(pass.proof.outside(asked([-0.1055, 0.744, -0.0076])), "the same green is outside sRGB");
            assert!(!pass.proof.outside(asked([0.5, 0.2, 0.2])));
        });
        // In the loupe, P3's red is painted as a warning (the warning colour is red itself,
        // so look at the other patch: sRGB's red is inside, and shown as the display has it).
        let (_, srgb_red) = loupe(cx);
        assert!((0..3).all(|c| (srgb_red[c] - [234, 51, 35][c]).abs() <= 3), "sRGB's red proofed for sRGB on P3: {srgb_red:?}");

        // Back on an sRGB display the proof's table is made again, for it.
        app.update(cx, |app, cx| {
            app.use_display(Target::SRGB, cx);
            assert!(app.proof_pass().is_none(), "the table ended in the other display's space");
        });
        colour_settle(cx);
        colour_settle(cx);
        assert!(app.read_with(cx, |app, _| app.proof_pass().is_some() && space::display().is_srgb()));
        let (_, srgb_red) = loupe(cx);
        assert!((0..3).all(|c| (srgb_red[c] - [255, 0, 0][c]).abs() <= 3), "{srgb_red:?}");
        app.update(cx, |app, cx| {
            if app.proof.warn {
                app.toggle_gamut_warning(cx);
            }
            app.toggle_soft_proofing(cx);
            app.set_module(Module::Library, cx);
            app.tile_workers = tile_workers;
        });
        colour_settle(cx);
    }

    // ------------------------------------------------------------ handed photos (webasm/plan.md)

    // Files handed over as bytes, as a browser page gets them: each becomes a photo whose
    // smart preview is all there is of it, the same bytes twice are one photo, and what is no
    // picture is left out. The develop is of the smart preview.
    {
        use crate::handed::Handed;
        let picture = |shade: u8| {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::RgbImage::from_fn(300, 200, |x, y| image::Rgb([x as u8, y as u8, shade])).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            bytes.into_inner()
        };
        let before = app.read_with(cx, |app, _| app.catalog.photos().len());
        app.update(cx, |app, cx| {
            let handed = [
                ("one.png", picture(10)),
                ("two.png", picture(200)),
                ("one again.png", picture(10)),
                ("notes.txt", b"not a picture".to_vec()),
                ("shot.jpg", crate::imaging::exif::tests::shot_jpeg()),
            ];
            app.take_in(handed.into_iter().map(|(name, bytes)| Handed { name: name.into(), bytes }).collect(), cx);
        });
        // (The reading steps aside after each file.)
        for _ in 0..8 {
            cx.executor().advance_clock(std::time::Duration::from_millis(1));
            settle(cx);
        }
        app.read_with(cx, |app, _| {
            assert_eq!(app.catalog.photos().len(), before + 3);
            // What a file says of how it was shot is in the catalog.
            let shot = app.catalog.photos().iter().find(|photo| photo.name == "shot.jpg").expect("the JPEG with EXIF");
            assert_eq!((shot.exif.camera.as_str(), shot.exif.iso.as_str(), shot.exif.aperture.as_str(), shot.exif.shutter.as_str()), ("FUJIFILM X100V", "ISO 400", "ƒ/2.8", "1/250 s"));
            assert_eq!((shot.captured.as_str(), shot.exif.lens.as_str()), ("Sep 28, 2026 · 19:00", "FUJINON 23mm F2"));
            let photo = app.photo();
            assert_eq!((photo.name.as_str(), photo.exif.dimensions.as_str()), ("one.png", "300 × 200"));
            assert!(matches!(&photo.origin, crate::catalog::Origin::File { path } if !path.exists()));
            assert_eq!(crate::smart_preview::status(&photo.origin), crate::smart_preview::Status::Preview);
            assert!(app.source == crate::catalog::Source::PreviousImport);
        });
        app.update(cx, |app, cx| app.set_module(Module::Develop, cx));
        settle(cx);
        let developed = app.read_with(cx, |app, _| app.loupe.image.borrow().as_ref().map(|image| image.size(0)));
        assert_eq!(developed.map(|size| (size.width.0, size.height.0)), Some((300, 200)));
        app.update(cx, |app, cx| app.set_module(Module::Library, cx));
        settle(cx);
    }

    // ------------------------------------------------------------ following a Photos library

    // A Photos library imported with "keep in sync" is followed from then on: what Photos
    // adds comes in, what it deletes shows as missing with its edits kept, the collections
    // follow its albums, and what was changed or taken out here stays as it was left.
    #[cfg(target_os = "macos")]
    {
        use crate::apple_photos::fixture;
        use crate::catalog::{Followed, Origin, Source};
        let library = std::path::absolute(fixture::library(&dir)).unwrap();
        let named = |app: &Laika, uuid: &str| app.catalog.library_photos().get(uuid).copied();
        let look = |cx: &mut VisualTestContext| {
            // Two looks five seconds apart: one that finds the library changed, one that finds it at rest.
            for _ in 0..2 {
                cx.executor().advance_clock(std::time::Duration::from_secs(5));
                settle(cx);
            }
        };
        let before = app.read_with(cx, |app, _| app.catalog.photos().len());
        // Through the import sheet's Apple Photos pane, where keeping in sync is offered, ticked.
        app.update(cx, |app, cx| app.open_import_with(Vec::new(), cx));
        settle(cx);
        let sheet = app.read_with(cx, |app, _| app.import_dialog.as_ref().expect("the import sheet").1.clone());
        sheet.update(cx, |sheet, cx| sheet.from_photos_library(library.clone(), cx));
        settle(cx);
        assert!(cx.debug_bounds("import-follow-photos").is_some(), "the pane offers to keep the catalog in sync");
        sheet.update(cx, |sheet, cx| sheet.start_apple(cx));
        settle(cx);
        assert!(app.read_with(cx, |app, _| app.import_dialog.is_none()), "the sheet closes once the library is in");
        let (first, second, third) = app.read_with(cx, |app, _| {
            assert_eq!(app.catalog.photos().len(), before + 3, "the three photos, not the video");
            assert_eq!(app.catalog.follows, Some(Followed { library: library.to_string_lossy().into_owned(), left_out: Default::default() }));
            assert!(app.photos_sync.last.is_some() && app.photos_sync.error.is_none(), "the library was read once more, as the one followed");
            let (first, second, third) = (named(app, "P1").unwrap(), named(app, "P2").unwrap(), named(app, "P3").unwrap());
            let album = app.catalog.collection("apple:AL-TRIPS").expect("the album's collection");
            assert_eq!((album.name.as_str(), album.members.len()), ("Trips", 2));
            assert_eq!((app.catalog.photo(first).title.as_str(), app.catalog.photo(first).keywords.as_slice()), ("Sunset", ["beach".to_string()].as_slice()));
            assert!(app.catalog.gone_from_library.is_empty());
            (first, second, third)
        });
        // The Catalogs dialog says which library, and how up to date the catalog is with it.
        app.update(cx, |app, cx| app.open_catalogs(cx));
        settle(cx);
        assert!(cx.debug_bounds("following-standing").is_some(), "the dialog shows the followed library");
        app.update(cx, |app, cx| {
            assert!(app.following().is_some_and(|following| following.standing.starts_with("3 photos from it, up to date at ")));
            app.catalog_dialog = None;
            cx.notify();
        });
        settle(cx);

        // Here: a title of this catalog's own, and the album's collection filed in a set. In
        // Photos: a photo added and put in the album, one deleted, the album renamed.
        app.update(cx, |app, cx| {
            app.catalog.photo_mut(first).title = "Mine".into();
            let set = app.catalog.create_collection("From Photos", None, true, None);
            assert!(app.catalog.move_collection("apple:AL-TRIPS", Some(&set)));
            cx.notify();
        });
        fixture::add_photo(&library, 7, "P7");
        fixture::run(
            &library,
            "UPDATE ZASSET SET ZTRASHEDSTATE = 1 WHERE ZUUID = 'P2';
             UPDATE ZGENERICALBUM SET ZTITLE = 'Journeys' WHERE ZUUID = 'AL-TRIPS';
             INSERT INTO Z_7ASSETS VALUES (53,7,3);",
        );
        look(cx);
        app.read_with(cx, |app, _| {
            let new = named(app, "P7").expect("the photo added in Photos came in by itself");
            assert_eq!(app.catalog.photos().len(), before + 4);
            assert!(app.catalog.contains(second) && app.is_missing(second), "the deleted photo stays, as missing");
            // (Photos handed over above have no files, and are missing for that.)
            assert_eq!(app.catalog.gone_from_library, [second].into_iter().collect());
            assert!(app.catalog.matcher(&Source::Missing)(app.catalog.photo(second)), "and is listed under Missing photos");
            let album = app.catalog.collection("apple:AL-TRIPS").unwrap();
            assert_eq!((album.name.as_str(), &album.members), ("Journeys", &[first, new].into_iter().collect()));
            assert!(album.parent.is_some(), "the collection stays in the set it was filed in");
            assert_eq!(app.catalog.photo(first).title, "Mine", "what was changed here is this catalog's own");
        });

        // A photo taken out of the catalog here stays out, and one restored in Photos is back.
        app.update(cx, |app, cx| app.finish_remove(vec![third], 0, Vec::new(), cx));
        fixture::run(&library, "UPDATE ZASSET SET ZTRASHEDSTATE = 0 WHERE ZUUID = 'P2';");
        look(cx);
        app.read_with(cx, |app, _| {
            assert!(app.catalog.follows.as_ref().is_some_and(|followed| followed.left_out.contains("P3")));
            assert_eq!(named(app, "P3"), None, "following the library doesn't bring it back");
            assert!(!app.is_missing(second) && app.catalog.gone_from_library.is_empty(), "the restored photo is no longer missing");
            assert_eq!(app.catalog.photos().len(), before + 3);
        });

        // An album deleted in Photos takes its collection with it. Importing the library by
        // hand brings back what was taken out. Letting go of the library keeps its photos.
        fixture::run(&library, "UPDATE ZGENERICALBUM SET ZTRASHEDSTATE = 1 WHERE ZUUID = 'AL-TRIPS';");
        look(cx);
        assert!(app.read_with(cx, |app, _| app.catalog.collection("apple:AL-TRIPS").is_none()));
        app.update(cx, |app, cx| app.import_apple_library(library.clone(), false, cx));
        settle(cx);
        app.read_with(cx, |app, _| {
            assert!(named(app, "P3").is_some());
            assert!(app.catalog.follows.as_ref().is_some_and(|followed| followed.left_out.is_empty()), "still followed, with nothing left out");
        });
        app.update(cx, |app, cx| app.stop_following_photos(cx));
        settle(cx);
        app.read_with(cx, |app, _| {
            assert!(app.catalog.follows.is_none() && app.following().is_none());
            assert_eq!(app.catalog.photos().len(), before + 4);
            assert!(app.catalog.photos().iter().any(|photo| matches!(&photo.origin, Origin::ApplePhotos { uuid, .. } if uuid == "P7")));
        });
        // Nothing looks at the library any more.
        fixture::add_photo(&library, 8, "P8");
        look(cx);
        assert_eq!(app.read_with(cx, |app, _| named(app, "P8")), None);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use crate::imaging::retouch::Kind;
        let id = app.update(cx, |app, cx| {
            let id = app.catalog.photos().iter().find(|p| matches!(p.origin, crate::catalog::Origin::Sample(_))).unwrap().id;
            app.select(id, cx);
            app.set_module(Module::Develop, cx);
            app.set_zoom(crate::app::Zoom::Fit, cx);
            id
        });
        settle(cx);
        cx.update(|window, cx| window.focus(&app.read(cx).focus.clone(), cx));
        cx.simulate_keystrokes("q");
        settle(cx);
        assert_eq!(app.read_with(cx, |app, _| app.retouch.mode()), Some(Kind::Heal));
        let at = app.read_with(cx, |app, cx| app.mask_space(cx).unwrap().to_screen([0.43, 0.36]));
        cx.simulate_click(at, Modifiers::default());
        settle(cx);
        let original = app.read_with(cx, |app, _| app.photo().settings.retouches.get());
        assert_eq!(original.len(), 1);
        let (from, to) = app.read_with(cx, |app, cx| {
            let space = app.mask_space(cx).unwrap();
            (space.to_screen(original[0].source), space.to_screen([0.61, 0.44]))
        });
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        settle(cx);
        let changed = app.read_with(cx, |app, _| app.photo().settings.retouches.get());
        assert_eq!(changed.len(), 1);
        assert!((changed[0].source[0] - 0.61).abs() < 0.01 && (changed[0].source[1] - 0.44).abs() < 0.01);
        cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-z" } else { "ctrl-z" });
        settle(cx);
        assert_eq!(app.read_with(cx, |app, _| app.photo().settings.retouches.get()), original);
        cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-shift-z" } else { "ctrl-shift-z" });
        settle(cx);
        assert_eq!(app.read_with(cx, |app, _| app.photo().settings.retouches.get()), changed);
        cx.simulate_keystrokes("/");
        settle(cx);
        assert!(app.read_with(cx, |app, _| matches!(app.show_mode(), crate::imaging::Show::Spots(_))));
        cx.simulate_keystrokes("escape");
        settle(cx);
        assert_eq!(app.read_with(cx, |app, _| app.retouch.mode()), None);
        app.update(cx, |app, cx| app.save_now(cx));
        settle(cx);
        app.read_with(cx, |app, _| {
            let store = crate::save::lock(app.db.as_ref().unwrap());
            let saved = store.load().unwrap().unwrap();
            assert_eq!(saved.photo(id).settings.retouches.get().as_ref(), changed.as_ref());
        });
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    app.update(cx, |app, cx| {
        use crate::app::LibraryView;
        use crate::ingest::{FileInfo, Imported, Report};
        app.set_library_view(LibraryView::Grid, cx);
        for (stem, automatic) in [("paired", true), ("unpaired", false)] {
            assert_eq!(app.prefs.value(&STACK_RAW_JPEG), automatic);
            let report = Report {
                imported: ["arw", "jpg"].into_iter().enumerate().map(|(index, extension)| Imported {
                    source: dir.join(format!("{stem}.{extension}")),
                    path: dir.join(format!("{stem}-{index}.{extension}")),
                    size: 0,
                    hash: format!("{stem}-{index}"),
                    info: FileInfo {
                        as_shot: None,
                        capture_time: None,
                        exif: Default::default(),
                        xmp: None,
                    },
                    created: true,
                    sidecar: None,
                }).collect(),
                ..Default::default()
            };
            let raw = app.catalog.next_id();
            assert_eq!(app.commit_file_import(&report, crate::importer::ImportEdits::default(), Module::Library, cx), Ok(2));
            assert_eq!(app.visible_photos(), if automatic { vec![raw] } else { vec![raw, raw + 1] });
            if automatic {
                assert_eq!(app.catalog.stacks.containing(raw).unwrap().members, [raw, raw + 1]);
                app.finish_remove(vec![raw + 1], 0, Vec::new(), cx);
                assert!(app.catalog.stacks.containing(raw).is_none());
                app.undo(cx);
                assert_eq!(app.catalog.stacks.containing(raw).unwrap().members, [raw, raw + 1]);
            }
            app.prefs.set(&STACK_RAW_JPEG, false);
        }
    });

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    metadata_preset_batch(&app, &dir, cx);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    straighten_a_rotated_horizon(&app, &dir, cx);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    import_play_and_trim_video(&app, &dir, cx);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    timeline_day_boundary_and_file_date(&app, &dir, cx);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    timeline_sticky_headings_and_pointer_anchor(&app, cx);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    timeline_event_edits(&app, cx);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    timeline_header_actions(&app, cx);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    timeline_scrubber_and_calendar(&app, cx);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    timeline_date_filter_everywhere(&app, cx);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    timeline_capture_time_batch(&app, &dir, cx);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    timeline_stack_overviews(&app, cx);

    // Let the app finish saving before its catalog folder goes.
    app.update(cx, |app, cx| app.save_now(cx));
    settle(cx);
    drop(app);
    std::fs::remove_dir_all(dir).ok();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn timeline_stack_overviews(app: &Entity<Laika>, cx: &mut VisualTestContext) {
    use crate::app::LibraryView;
    use crate::capture_time::CaptureTime;
    use crate::catalog::{Flag, Origin, Source};
    use crate::timeline::Level;

    let ids = app.update(cx, |app, cx| {
        let mut template = app.catalog.photos().iter().find(|photo| matches!(photo.origin, Origin::Sample(_))).unwrap().clone();
        template.copy_of = None;
        template.flag = Flag::Unflagged;
        let first = app.catalog.next_id();
        let stamps = [
            "2028-10-05T00:00:00", "2028-10-05T00:00:01", "2028-10-05T00:00:02", "2028-10-05T02:00:00",
            "2028-10-04T23:59:58", "2028-10-04T23:59:59", "2028-10-05T00:00:01",
            "2028-11-10T12:00:00", "2028-11-10T12:00:01",
        ];
        let ids: Vec<_> = (first..first + stamps.len()).collect();
        app.catalog.add_photos(stamps.into_iter().enumerate().map(|(i, stamp)| {
            let mut photo = template.clone();
            photo.id = ids[i];
            photo.name = format!("Burst {i}.jpg");
            photo.rating = [3, 5, 4, 0, 0, 0, 0, 0, 0][i];
            photo.set_capture_time(CaptureTime::parse_metadata(stamp));
            photo
        }));
        app.dirty.extend(&ids);
        let source = app.catalog.create_collection("Timeline bursts", None, false, None);
        let matching: Vec<_> = ids.iter().copied().filter(|&id| id != ids[6]).collect();
        app.catalog.add_to_collection(&source, &matching);
        app.timeline_starts_at_four = false;
        app.timeline_nav.events = false;
        app.set_source(Source::Collection(source), cx);
        app.set_filter(Default::default(), cx);
        app.set_library_view(LibraryView::Timeline, cx);
        app.select(ids[0], cx);
        ids
    });
    settle(cx);

    let menu_index = |header, cx: &mut VisualTestContext| app.read_with(cx, |app, _| {
        app.timeline_header_menu(header, app.selected).iter().position(|item| item.id == "header-auto-stack").unwrap()
    });
    right_click("timeline-heading-day-2028-10-05".into(), cx);
    choose(0, menu_index("day-2028-10-05", cx), cx);
    assert!(app.read_with(cx, |app, _| app.history_dialog.is_some()));
    cx.simulate_keystrokes("enter");
    settle(cx);

    app.read_with(cx, |app, _| {
        assert_eq!(app.catalog.stacks.containing(ids[0]).unwrap().members, ids[..3]);
        assert!(ids[3..].iter().all(|&id| app.catalog.stacks.containing(id).is_none()));
        assert_eq!(app.timeline.as_ref().unwrap().header_counts("day-2028-10-05").unwrap().0, 4);
    });
    assert!(cx.debug_bounds(name(format!("stack-badge-{}", ids[0]))).is_some());
    assert!(cx.debug_bounds(name(format!("timeline-photo-{}", ids[1]))).is_none());
    app.update(cx, |app, cx| app.undo(cx));
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.catalog.stacks.containing(ids[0]).is_none()));
    app.update(cx, |app, cx| app.redo(cx));
    settle(cx);

    let badge = cx.debug_bounds(name(format!("stack-badge-{}", ids[0]))).unwrap().center();
    cx.simulate_click(badge, Modifiers::default());
    settle(cx);
    assert!(cx.debug_bounds(name(format!("timeline-photo-{}", ids[1]))).is_some());
    app.update(cx, |app, cx| app.step_timeline_zoom(false, None, cx));
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.timeline_nav.level), Level::Months);
    assert!(cx.debug_bounds(name(format!("timeline-strip-stack-{}", ids[0]))).is_some());
    assert!(cx.debug_bounds(name(format!("timeline-strip-photo-{}", ids[1]))).is_none());
    menu_index("month-2028-10", cx);

    app.update(cx, |app, cx| app.step_timeline_zoom(false, None, cx));
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.timeline_nav.level), Level::Years);
    assert!(cx.debug_bounds(name(format!("timeline-year-stack-{}", ids[0]))).is_some());
    menu_index("year-2028", cx);
    app.update(cx, |app, _| {
        app.flush_blocking().unwrap();
        let saved = crate::save::lock(app.db.as_ref().unwrap()).load().unwrap().unwrap();
        let stack = saved.stacks.containing(ids[0]).unwrap();
        assert_eq!(stack.members, ids[..3]);
        assert!(stack.expanded);
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn timeline_capture_time_batch(app: &Entity<Laika>, dir: &std::path::Path, cx: &mut VisualTestContext) {
    use crate::app::LibraryView;
    use crate::capture_time::CaptureTime;
    use crate::catalog::{Origin, Source};

    let path = dir.join("capture-time-batch.jpg");
    image::RgbImage::from_pixel(24, 16, image::Rgb([50, 124, 189])).save(&path).unwrap();
    let original = std::fs::read(&path).unwrap();
    let initial = CaptureTime::parse_metadata("2026-10-03T22:00:00+02:00").unwrap();
    let ids = app.update(cx, |app, cx| {
        let mut template = app.catalog.photos().iter().find(|photo| {
            matches!(photo.origin, Origin::Sample(_))
        }).unwrap().clone();
        template.copy_of = None;
        let first = app.catalog.next_id();
        let photos: Vec<_> = (0..400).map(|i| {
            let mut photo = template.clone();
            photo.id = first + i;
            photo.name = format!("Capture batch {i}.jpg");
            photo.set_capture_time(CaptureTime::from_local_seconds(initial.local_seconds() + i as i64, initial.offset_seconds()));
            if i == 0 {
                photo.origin = Origin::File { path: path.clone() };
                photo.xmp = Default::default();
            }
            photo
        }).collect();
        let ids: Vec<_> = photos.iter().map(|photo| photo.id).collect();
        app.catalog.add_photos(photos);
        app.dirty.extend(&ids);
        app.auto_write_xmp = false;
        app.timeline_starts_at_four = true;
        let source = app.catalog.create_collection("Capture-time batch", None, false, None);
        app.catalog.add_to_collection(&source, &ids);
        app.set_source(Source::Collection(source), cx);
        app.set_filter(Default::default(), cx);
        app.set_library_view(LibraryView::Timeline, cx);
        app.select_all(cx);
        ids
    });
    settle(cx);
    cx.update(|window, cx| {
        window.focus(&app.read(cx).focus.clone(), cx);
        window.dispatch_action(Box::new(crate::shortcuts::EditCaptureTime), cx);
    });
    settle(cx);
    let apply_shift = |value, cx: &mut VisualTestContext| {
        let field = cx.debug_bounds("capture-shift").unwrap();
        cx.simulate_click(point(field.center().x, field.bottom() - px(12.0)), Modifiers::default());
        cx.simulate_input(value);
        settle(cx);
        assert!(cx.debug_bounds("capture-preview").is_some());
        let apply = cx.debug_bounds("capture-apply").unwrap().center();
        cx.simulate_click(apply, Modifiers::default());
        settle(cx);
    };
    apply_shift("+7", cx);
    let shifted = CaptureTime::from_local_seconds(initial.local_seconds() + 7 * 3600, initial.offset_seconds()).unwrap();
    assert_eq!(app.read_with(cx, |app, _| app.timeline.as_ref().unwrap().day_headers()), [Some(shifted.day(true))]);
    assert_eq!(app.read_with(cx, |app, _| ids.iter().filter(|&&id| {
        app.catalog.photo(id).capture_time.unwrap().day(true) == shifted.day(true)
    }).count()), 400);
    assert_eq!(crate::metadata::read(&path, None).unwrap().0.capture_time, Some(shifted));
    assert_eq!(std::fs::read(&path).unwrap(), original);

    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-z" } else { "ctrl-z" });
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.timeline.as_ref().unwrap().day_headers()), [Some(initial.day(true))]);
    app.update(cx, |app, _| {
        app.flush_blocking().unwrap();
        let saved = crate::save::lock(app.db.as_ref().unwrap()).load().unwrap().unwrap();
        for (i, &id) in ids.iter().enumerate() {
            assert_eq!(saved.photo(id).capture_time.unwrap().local_seconds(), initial.local_seconds() + i as i64);
            assert!(!saved.photo(id).xmp.capture_pending);
        }
    });
    assert_eq!(crate::metadata::read(&path, None).unwrap().0.capture_time, Some(initial));
    assert_eq!(std::fs::read(&path).unwrap(), original);

    app.update(cx, |app, cx| {
        app.selection = crate::selection::Selection::from_photos([ids[1], ids[2]]);
        app.activate(ids[1], cx);
        app.open_capture_time(cx);
    });
    settle(cx);
    let mode = cx.debug_bounds("segmented-control-item-3").unwrap();
    cx.simulate_click(mode.center(), Modifiers::default());
    settle(cx);
    for (selector, id, filename) in [
        ("capture-sync-clock", ids[1], "Capture batch 1.jpg"),
        ("capture-sync-reference", ids[12], "Capture batch 12.jpg"),
    ] {
        let picker = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(picker.center(), Modifiers::default());
        cx.simulate_input(filename);
        settle(cx);
        assert!(cx.debug_bounds(name(format!("combobox-option-{id}"))).is_some());
        cx.simulate_keystrokes("down enter");
        settle(cx);
    }
    let apply = cx.debug_bounds("capture-apply").unwrap().center();
    cx.simulate_click(apply, Modifiers::default());
    settle(cx);
    app.read_with(cx, |app, _| {
        assert_eq!(app.catalog.photo(ids[1]).capture_time, app.catalog.photo(ids[12]).capture_time);
        assert_eq!(app.catalog.photo(ids[2]).capture_time.unwrap().local_seconds(), initial.local_seconds() + 13);
        assert_eq!(app.catalog.photo(ids[12]).capture_time.unwrap().local_seconds(), initial.local_seconds() + 12);
    });

    app.update(cx, |app, cx| {
        app.select(ids[0], cx);
        app.catalog.photo_mut(ids[0]).xmp.digest = None;
        app.auto_write_xmp = true;
        app.open_capture_time(cx);
    });
    settle(cx);
    apply_shift("+1", cx);
    let after = CaptureTime::from_local_seconds(initial.local_seconds() + 3600, initial.offset_seconds());
    assert_eq!(crate::metadata::read(&path, None).unwrap().0.capture_time, after);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    app.update(cx, |app, _| app.auto_write_xmp = false);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn timeline_date_filter_everywhere(app: &Entity<Laika>, cx: &mut VisualTestContext) {
    use chrono::{Datelike, NaiveDate};
    use crate::app::LibraryView;
    use crate::capture_time::CaptureTime;
    use crate::catalog::Source;
    use crate::dates::{DatePeriod, DateRange};
    use crate::smart::{Field, Op, Rule, Smart};
    use crate::workspace::Edge;

    let today = chrono::Local::now().date_naive();
    let anniversary = (1..=8).find_map(|offset| today.with_year(today.year() - offset)).unwrap();
    let (ids, smart) = cx.update(|window, cx| app.update(cx, |app, cx| {
        let mut template = app.catalog.photos().iter().find(|photo| {
            matches!(photo.origin, crate::catalog::Origin::Sample(_))
        }).unwrap().clone();
        template.copy_of = None;
        let first = app.catalog.next_id();
        let photos: Vec<_> = [
            "2040-01-05T23:30:00-08:00".into(), "2040-02-02T02:30:00+14:00".into(),
            "2040-02-10T16:00:00-08:00".into(), "2040-03-15T18:00:00+02:00".into(),
            "2040-04-20T10:00:00".into(), String::new(), "2040-02-10T13:00:00".into(),
            format!("{anniversary}T02:00:00+14:00"), format!("{today}T02:00:00+14:00"),
        ].into_iter().enumerate().map(|(i, stamp)| {
            let mut photo = template.clone();
            photo.id = first + i;
            photo.name = format!("Date filter {i}.jpg");
            photo.set_capture_time(CaptureTime::parse_metadata(&stamp));
            photo.keywords = if i < 6 { vec!["V49Trip".into()] } else { Vec::new() };
            photo
        }).collect();
        let ids: Vec<_> = photos.iter().map(|photo| photo.id).collect();
        app.catalog.add_photos(photos);
        app.dirty.extend(&ids);
        let smart = app.catalog.create_collection("Date filter smart collection", None, false, Some(Smart {
            match_all: true,
            rules: vec![Rule { field: Field::Keywords, op: Op::Contains, value: "V49Trip".into() }],
        }));
        app.timeline_starts_at_four = true;
        app.set_source(Source::Collection(smart.clone()), cx);
        app.set_filter(Default::default(), cx);
        app.set_library_view(LibraryView::Timeline, cx);
        if !app.workspace.shown(Module::Library, Edge::Right) {
            app.toggle_workspace_edge(Edge::Right, window, cx);
        }
        window.focus(&app.focus, cx);
        (ids, smart)
    }));
    settle(cx);
    let click = |selector, cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    let expect = |expected: &[usize], cx: &mut VisualTestContext| {
        let actual = app.read_with(cx, |app, _| app.visible_order().iter().copied().collect::<std::collections::BTreeSet<_>>());
        assert_eq!(actual, expected.iter().copied().collect());
    };
    expect(&ids[..6], cx);
    click("timeline-range-mode", cx);
    let rail = cx.debug_bounds("timeline-scrubber").unwrap();
    let at = |fraction| point(rail.center().x, rail.top() + rail.size.height * fraction);
    cx.simulate_mouse_down(at(0.375), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(at(0.67), Some(MouseButton::Left), Modifiers::default());
    settle(cx);
    assert!(cx.debug_bounds("timeline-range-preview").is_some());
    cx.simulate_mouse_up(at(0.67), MouseButton::Left, Modifiers::default());
    settle(cx);
    let range = DateRange::new(NaiveDate::from_ymd_opt(2040, 2, 1).unwrap(), NaiveDate::from_ymd_opt(2040, 3, 15).unwrap(), true);
    assert_eq!(app.read_with(cx, |app, _| app.filter.date_range), Some(range));
    assert!(cx.debug_bounds("filter-date-range").is_some());
    expect(&ids[1..4], cx);

    cx.simulate_keystrokes("d");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| (app.module, app.source.clone())), (Module::Develop, Source::Collection(smart)));
    cx.update(|window, cx| app.update(cx, |app, cx| {
        if !app.workspace.shown(Module::Develop, Edge::Bottom) {
            app.toggle_workspace_edge(Edge::Bottom, window, cx);
        }
    }));
    settle(cx);
    assert!(cx.debug_bounds("filter-date-range").is_some());
    assert!(cx.debug_bounds(name(format!("filmstrip-{}", ids[1]))).is_some());
    assert!(cx.debug_bounds(name(format!("filmstrip-{}", ids[0]))).is_none());
    expect(&ids[1..4], cx);
    let stored = app.update(cx, |app, _| {
        app.flush_blocking().unwrap();
        crate::save::lock(app.db.as_ref().unwrap()).load_ui().unwrap()
    });
    assert_eq!(DateRange::from_json(&stored["filter"]["date_range"]), Some(range));
    cx.simulate_keystrokes("g");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.library_view), LibraryView::Grid);
    expect(&ids[1..4], cx);
    cx.simulate_keystrokes("e");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.library_view), LibraryView::Loupe);
    expect(&ids[1..4], cx);
    click("filter-date-range", cx);
    expect(&ids[..6], cx);

    let reveal_row = |selector, cx: &mut VisualTestContext| {
        let panel = cx.debug_bounds("workspace-left").unwrap();
        let row = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no row {selector}"));
        if !panel.contains(&row.center()) {
            cx.simulate_event(gpui_pre::ScrollWheelEvent {
                position: panel.center(),
                delta: gpui_pre::ScrollDelta::Pixels(point(px(0.0), panel.center().y - row.center().y)),
                touch_phase: gpui_pre::TouchPhase::Moved,
                ..Default::default()
            });
            settle(cx);
        }
        click(selector, cx);
    };
    reveal_row("tree-label-year:2040", cx);
    expect(&ids[..5].iter().copied().chain([ids[6]]).collect::<Vec<_>>(), cx);
    cx.simulate_keystrokes("right");
    settle(cx);
    reveal_row("tree-label-month:2040-02-01", cx);
    expect(&[ids[1], ids[2], ids[6]], cx);
    cx.simulate_keystrokes("right");
    settle(cx);
    reveal_row("tree-label-day:2040-02-01", cx);
    assert_eq!(app.read_with(cx, |app, _| app.source.clone()), Source::Dates(DatePeriod::Day(range.first), true));
    expect(&[ids[1]], cx);
    reveal_row("source-on-this-day", cx);
    assert_eq!(app.read_with(cx, |app, _| app.source.clone()), Source::OnThisDay);
    assert!(app.read_with(cx, |app, _| app.visible_order().contains(&ids[7]) && !app.visible_order().contains(&ids[8])));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn timeline_scrubber_and_calendar(app: &Entity<Laika>, cx: &mut VisualTestContext) {
    use crate::app::LibraryView;
    use crate::capture_time::CaptureTime;
    use crate::catalog::Source;
    use crate::timeline::Level;
    use crate::workspace::Edge;

    let ids = cx.update(|window, cx| app.update(cx, |app, cx| {
        let mut template = app.catalog.photos().iter().find(|photo| {
            matches!(photo.origin, crate::catalog::Origin::Sample(_))
        }).unwrap().clone();
        template.copy_of = None;
        let first = app.catalog.next_id();
        let photos: Vec<_> = [
            "2038-12-02T18:00:00", "2038-12-10T18:15:00", "2038-07-02T16:00:00",
            "2037-04-11T16:01:00", "2037-04-11T17:10:00", "2037-04-20T16:00:00",
            "2037-04-20T17:00:00", "2036-02-10T10:00:00", "", "2037-04-21T16:00:00",
        ].into_iter().enumerate().map(|(i, stamp)| {
            let mut photo = template.clone();
            photo.id = first + i;
            photo.name = format!("Scrubber {i}.jpg");
            photo.set_capture_time(CaptureTime::parse_metadata(stamp));
            photo
        }).collect();
        let ids: Vec<_> = photos.iter().map(|photo| photo.id).collect();
        app.catalog.add_photos(photos);
        app.dirty.extend(&ids);
        let collection = app.catalog.create_collection("Scrubber archive", None, false, None);
        app.catalog.add_to_collection(&collection, &ids[..9]);
        app.set_source(Source::Collection(collection), cx);
        app.set_library_view(LibraryView::Timeline, cx);
        if !app.workspace.shown(Module::Library, Edge::Right) {
            app.toggle_workspace_edge(Edge::Right, window, cx);
        }
        window.focus(&app.focus, cx);
        ids
    }));
    settle(cx);
    let readout = |hover, cx: &mut VisualTestContext| app.read_with(cx, |app, _| app.timeline_scrub_readout(hover));
    let expect = |label: &str, count, cx: &mut VisualTestContext| assert_eq!(readout(false, cx), Some((label.into(), count)));
    let key = |key, cx: &mut VisualTestContext| {
        cx.simulate_keystrokes(key);
        settle(cx);
    };
    let click = |selector, cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    let rail = cx.debug_bounds("timeline-scrubber").unwrap();
    let busy = rail.center();
    cx.simulate_mouse_move(busy, None, Modifiers::default());
    settle(cx);
    assert_eq!(readout(true, cx), Some(("Apr 2037".into(), 4)));
    assert!(cx.debug_bounds("timeline-scrub-tooltip").is_some());
    cx.simulate_mouse_down(busy, MouseButton::Left, Modifiers::default());
    settle(cx);
    expect("Apr 2037", 4, cx);
    let outside = point(rail.left() - px(28.0), rail.top() + rail.size.height * 0.72);
    cx.simulate_mouse_move(outside, Some(MouseButton::Left), Modifiers::default());
    settle(cx);
    expect("Feb 2036", 1, cx);
    assert!(cx.debug_bounds("timeline-scrub-tooltip").is_some(), "the tooltip follows dragging off the rail");
    cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::default());
    settle(cx);
    assert!(cx.debug_bounds("timeline-scrub-tooltip").is_none());

    key("home", cx);
    expect("Dec 2038", 2, cx);
    key("pagedown", cx);
    expect("Jul 2038", 1, cx);
    key("pageup", cx);
    expect("Dec 2038", 2, cx);
    key(if cfg!(target_os = "macos") { "cmd-down" } else { "ctrl-down" }, cx);
    expect("Apr 2037", 4, cx);
    key(if cfg!(target_os = "macos") { "cmd-up" } else { "ctrl-up" }, cx);
    expect("Dec 2038", 2, cx);
    key("end", cx);
    expect("Undated", 1, cx);
    key("pageup", cx);
    expect("Feb 2036", 1, cx);

    let scale = cx.debug_bounds("timeline-scale").unwrap();
    cx.simulate_click(point(scale.left() + scale.size.width / 6.0, scale.center().y), Modifiers::default());
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.timeline_nav.level), Level::Years);
    cx.update(|window, cx| window.focus(&app.read(cx).focus.clone(), cx));
    key("home", cx);
    cx.update(|window, cx| app.update(cx, |app, cx| app.toggle_workspace_edge(Edge::Right, window, cx)));
    settle(cx);
    key("pagedown", cx);
    expect("Jul 2038", 1, cx);
    key("pagedown", cx);
    expect("Apr 2037", 4, cx);
    cx.update(|window, cx| app.update(cx, |app, cx| app.toggle_workspace_edge(Edge::Right, window, cx)));
    settle(cx);
    key("home pagedown pagedown", cx);
    expect("Apr 2037", 4, cx);
    click("timeline-calendar-toggle", cx);
    assert!(cx.debug_bounds("timeline-calendar-popover").is_some());
    assert!(cx.debug_bounds("timeline-calendar-date-2037-04-21").is_none(), "a photo outside the current source adds no heat");
    click("timeline-calendar-older", cx);
    assert!(cx.debug_bounds("timeline-calendar-date-2036-02-10").is_some());
    click("timeline-calendar-newer", cx);
    click("timeline-calendar-date-2037-04-11", cx);
    assert_eq!(app.read_with(cx, |app, _| (app.timeline_nav.level, app.selected)), (Level::Days, ids[4]));
    assert!(cx.debug_bounds("timeline-calendar-popover").is_none());

    click("timeline-calendar-toggle", cx);
    key("escape", cx);
    assert!(cx.debug_bounds("timeline-calendar-popover").is_none());
    assert_eq!(app.read_with(cx, |app, _| app.library_view), LibraryView::Timeline);
    click("timeline-calendar-toggle", cx);
    click("timeline-calendar-date-2037-04-20", cx);
    assert_eq!(app.read_with(cx, |app, _| app.selected), ids[6]);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn timeline_header_actions(app: &Entity<Laika>, cx: &mut VisualTestContext) {
    use crate::app::LibraryView;
    use crate::capture_time::CaptureTime;
    use crate::catalog::{Flag, Source};

    let ids = app.update(cx, |app, cx| {
        let mut template = app.catalog.photos().iter().find(|photo| {
            matches!(photo.origin, crate::catalog::Origin::Sample(_))
        }).unwrap().clone();
        template.copy_of = None;
        let first = app.catalog.next_id();
        let photos: Vec<_> = [
            "2027-10-03T18:00:00", "2027-10-03T18:15:00", "2027-10-02T16:00:00",
            "2027-10-02T16:01:00", "2027-10-02T09:00:00", "2027-10-01T16:00:00",
            "2027-10-02T10:00:00",
        ].into_iter().enumerate().map(|(i, stamp)| {
            let mut photo = template.clone();
            photo.id = first + i;
            photo.name = format!("Header {i}.jpg");
            photo.set_capture_time(CaptureTime::parse_metadata(stamp));
            (photo.flag, photo.rating) = match i {
                2 => (Flag::Picked, 5),
                3 => (Flag::Rejected, 0),
                _ => (Flag::Unflagged, 0),
            };
            photo
        }).collect();
        let ids: Vec<_> = photos.iter().map(|photo| photo.id).collect();
        app.catalog.add_photos(photos);
        app.dirty.extend(&ids);
        let mut stacks = std::mem::take(&mut app.catalog.stacks);
        assert_eq!(stacks.group_by_time(&app.catalog, &ids[2..4], 60), 1);
        app.catalog.stacks = stacks;
        let collection = app.catalog.create_collection("Weekend", None, false, None);
        app.catalog.add_to_collection(&collection, &ids[..6]);
        app.set_source(Source::Collection(collection), cx);
        app.set_library_view(LibraryView::Timeline, cx);
        ids
    });
    settle(cx);
    let saturday = "timeline-heading-day-2027-10-02";
    let sunday = "timeline-heading-day-2027-10-03";
    let friday = "timeline-heading-day-2027-10-01";
    let click = |selector, shift, cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}"));
        cx.simulate_click(bounds.center(), Modifiers { shift, ..Modifiers::default() });
        settle(cx);
    };
    let assert_selected = |expected: &[usize], cx: &mut VisualTestContext| {
        let actual = app.read_with(cx, |app, _| app.selected_photos().into_iter().collect::<std::collections::BTreeSet<_>>());
        assert_eq!(actual, expected.iter().copied().collect());
    };
    assert_eq!(app.read_with(cx, |app, _| app.timeline.as_ref().unwrap().header_counts("day-2027-10-02")), Some((3, 1, 1, 2)));
    click(sunday, false, cx);
    assert_selected(&ids[..2], cx);
    click(friday, true, cx);
    assert_selected(&ids[..6], cx);
    click(saturday, false, cx);
    assert_selected(&ids[2..5], cx);

    right_click(saturday.into(), cx);
    choose(0, 3, cx);
    assert!(app.read_with(cx, |app, _| app.export_dialog.is_some()));
    assert_selected(&ids[2..5], cx);
    cx.simulate_keystrokes("escape");
    settle(cx);

    let hover = cx.debug_bounds(saturday).unwrap().center();
    cx.simulate_mouse_move(hover, None, Modifiers::default());
    settle(cx);
    click("timeline-heading-menu-day-2027-10-02", false, cx);
    choose(0, 1, cx);
    assert!(cx.debug_bounds(name(format!("timeline-photo-{}", ids[2]))).is_none());
    let stored_ui = app.update(cx, |app, _| {
        app.flush_blocking().unwrap();
        crate::save::lock(app.db.as_ref().unwrap()).load_ui().unwrap()
    });
    assert_eq!(stored_ui["timeline_collapsed"], serde_json::json!(["day-2027-10-02"]));
    app.update(cx, |app, cx| {
        app.timeline_nav.collapsed = Default::default();
        app.apply_ui_state(Some(&stored_ui), cx);
    });
    settle(cx);
    assert!(cx.debug_bounds(name(format!("timeline-photo-{}", ids[2]))).is_none());

    right_click(saturday.into(), cx);
    choose(0, 2, cx);
    cx.simulate_input("Saturday photos");
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| {
        let collection = app.catalog.collections.iter().find(|collection| collection.name == "Saturday photos").unwrap();
        collection.members.clone()
    }), ids[2..5].iter().copied().collect());

    right_click(saturday.into(), cx);
    choose(0, 1, cx);
    assert!(cx.debug_bounds(name(format!("timeline-photo-{}", ids[2]))).is_some());
    right_click(saturday.into(), cx);
    choose(0, 4, cx);
    assert_eq!(app.read_with(cx, |app, _| (app.module, app.selected)), (Module::Develop, ids[2]));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn timeline_event_edits(app: &Entity<Laika>, cx: &mut VisualTestContext) {
    use crate::app::LibraryView;
    use crate::capture_time::CaptureTime;
    use crate::catalog::Source;

    let (ids, collection) = app.update(cx, |app, cx| {
        let mut template = app.photo().clone();
        template.copy_of = None;
        let first = app.catalog.next_id();
        let photos: Vec<_> = [
            "2097-10-03T23:30:00", "2097-10-04T00:00:00", "2097-10-04T00:30:00",
            "2097-10-04T03:00:00", "2097-10-05T18:00:00", "2097-10-06T18:00:00",
        ].into_iter().enumerate().map(|(i, stamp)| {
            let mut photo = template.clone();
            photo.id = first + i;
            photo.name = format!("{stamp}.jpg");
            photo.set_capture_time(CaptureTime::parse_metadata(stamp));
            photo
        }).collect();
        let ids: Vec<_> = photos.iter().map(|photo| photo.id).collect();
        app.catalog.add_photos(photos);
        app.dirty.extend(&ids);
        let collection = app.catalog.create_collection("Event trip", None, false, None);
        app.catalog.add_to_collection(&collection, &ids);
        app.set_source(Source::Collection(collection.clone()), cx);
        app.set_library_view(LibraryView::Timeline, cx);
        (ids, collection)
    });
    settle(cx);
    let click = |selector, cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    click("timeline-events", cx);
    assert!(cx.debug_bounds("timeline-sparse-days").is_some());
    let together = |a, b, cx: &mut VisualTestContext| app.read_with(cx, |app, _| {
        let events = app.timeline_event_index();
        events.index(a).is_some() && events.index(a) == events.index(b)
    });
    assert!(!together(ids[0], ids[3], cx));
    click("timeline-event-gap", cx);
    assert!(cx.debug_bounds("mkit-dialog-surface").is_some());
    cx.simulate_input("180");
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert!(together(ids[0], ids[3], cx));

    app.update(cx, |app, cx| {
        // A selection within the event determines the cover or split point.
        app.select(ids[2], cx);
        app.reveal_pending = true;
        cx.notify();
    });
    settle(cx);
    let options = name(format!("timeline-event-options-{}", ids[3]));
    click(options, cx);
    choose(0, 5, cx);
    cx.simulate_input("Reception");
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.catalog.timeline_events.to_json()["edited"][0]["title"].clone()), "Reception");
    click(options, cx);
    choose(0, 6, cx);
    assert!(cx.debug_bounds(name(format!("timeline-event-cover-{}", ids[2]))).is_some());
    click(options, cx);
    choose(0, 7, cx);
    assert!(together(ids[2], ids[3], cx));
    assert!(!together(ids[1], ids[2], cx));
    click(options, cx);
    choose(0, 8, cx);
    assert!(together(ids[1], ids[2], cx));
    app.update(cx, |app, cx| app.undo(cx));
    settle(cx);
    assert!(!together(ids[1], ids[2], cx));
    app.update(cx, |app, cx| app.redo(cx));
    settle(cx);
    assert!(together(ids[1], ids[2], cx));
    app.update(cx, |app, cx| app.undo(cx));
    settle(cx);

    app.update(cx, |app, cx| {
        app.catalog.remove_from_collection(&collection, &[ids[1], ids[2], ids[3]]);
        cx.notify();
    });
    settle(cx);
    assert!(together(ids[2], ids[3], cx), "filtering leaves catalog event membership intact");
    click("timeline-events", cx);
    assert!(!app.read_with(cx, |app, _| app.in_timeline_events()));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn timeline_sticky_headings_and_pointer_anchor(app: &Entity<Laika>, cx: &mut VisualTestContext) {
    use crate::app::LibraryView;
    use crate::capture_time::CaptureTime;
    use crate::catalog::Source;
    use crate::timeline::Level;

    app.update(cx, |app, cx| {
        let mut template = app.photo().clone();
        template.copy_of = None;
        let first = app.catalog.next_id();
        let photos: Vec<_> = (2024..=2026).flat_map(|year| (1..=12).map(move |month| (year, month)))
            .flat_map(|(year, month)| [8, 20].map(|day| format!("{year}-{month:02}-{day:02}T17:00:00")))
            .enumerate().map(|(i, date)| {
                let mut photo = template.clone();
                photo.id = first + i;
                photo.name = format!("{date}.jpg");
                photo.set_capture_time(CaptureTime::parse_metadata(&date));
                photo
            }).collect();
        let ids: Vec<_> = photos.iter().map(|photo| photo.id).collect();
        app.catalog.add_photos(photos);
        let collection = app.catalog.create_collection("Timeline archive", None, false, None);
        app.catalog.add_to_collection(&collection, &ids);
        app.set_source(Source::Collection(collection), cx);
        app.set_library_view(LibraryView::Timeline, cx);
    });
    settle(cx);
    let choose_level = |level, index: f32, cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds("timeline-scale").unwrap();
        cx.simulate_click(point(bounds.left() + bounds.size.width * ((index + 0.5) / 3.0), bounds.center().y), Modifiers::default());
        settle(cx);
        assert_eq!(app.read_with(cx, |app, _| app.timeline_nav.level), level);
    };
    for (level, index) in [(Level::Years, 0.0), (Level::Months, 1.0), (Level::Days, 2.0)] {
        choose_level(level, index, cx);
        app.update(cx, |app, cx| {
            app.timeline_list.scroll_to(gpui_pre::ListOffset { item_ix: 1, offset_in_item: px(6.0) });
            cx.notify();
        });
        settle(cx);
        assert!(cx.debug_bounds("timeline-sticky-header").is_some(), "{level:?} heading stays visible");
    }

    choose_level(Level::Months, 1.0, cx);
    app.update(cx, |app, cx| {
        app.timeline_list.scroll_to(gpui_pre::ListOffset { item_ix: 20, offset_in_item: px(18.0) });
        cx.notify();
    });
    settle(cx);
    let bounds = cx.debug_bounds("timeline-viewport").unwrap();
    let pointer = point(bounds.center().x, bounds.top() + px(175.0));
    let before = app.read_with(cx, |app, _| app.timeline_date_at(pointer)).expect("a date under the pointer");
    cx.simulate_event(gpui_pre::PinchEvent {
        position: pointer, delta: 0.25, modifiers: Modifiers::default(), phase: gpui_pre::TouchPhase::Moved,
    });
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.timeline_nav.level), Level::Days);
    assert_eq!(app.read_with(cx, |app, _| app.timeline_date_at(pointer)), Some(before));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn timeline_day_boundary_and_file_date(app: &Entity<Laika>, dir: &std::path::Path, cx: &mut VisualTestContext) {
    use crate::app::LibraryView;
    use crate::capture_time::CaptureTime;
    use crate::ingest::{self, Known, Plan};

    let folder = dir.join("timeline-dates");
    std::fs::create_dir_all(&folder).unwrap();
    for (index, name) in ["evening.jpg", "morning.jpg", "scan.jpg"].into_iter().enumerate() {
        image::RgbImage::from_pixel(48, 32, image::Rgb([index as u8 * 64, 32, 64])).save(folder.join(name)).unwrap();
    }
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let candidates = ingest::scan(&[folder], &cancel);
    let plan = Plan::default();
    let mut report = ingest::run(&candidates, &plan, &Known::default(), &cancel, &|_| {});
    assert_eq!(report.imported.len(), 3);
    for file in &mut report.imported {
        let clock = match file.path.file_name().unwrap().to_str().unwrap() {
            "evening.jpg" => Some("2026-10-03T23:50:00+02:00"),
            "morning.jpg" => Some("2026-10-04T03:59:59+02:00"),
            _ => None,
        };
        file.info.capture_time = clock.and_then(CaptureTime::parse_metadata);
    }
    let scan = report.imported.iter().find(|file| file.info.capture_time.is_none()).unwrap().path.clone();
    let expected = CaptureTime::from_file_time(std::fs::metadata(&scan).unwrap().modified().unwrap()).unwrap();
    let id = app.update(cx, |app, cx| {
        app.set_library_view(LibraryView::Grid, cx);
        app.set_filter(crate::filter::LibraryFilter::default(), cx);
        app.timeline_starts_at_four = false;
        assert_eq!(app.commit_file_import(&report, crate::importer::ImportEdits::default(), Module::Library, cx), Ok(3));
        let id = app.catalog.photos().iter().find(|photo| photo.origin.path() == Some(&scan)).unwrap().id;
        app.select(id, cx);
        app.set_library_view(LibraryView::Timeline, cx);
        id
    });
    settle(cx);

    let headers = |app: &Laika| app.timeline.as_ref().unwrap().day_headers().len();
    assert_eq!(app.read_with(cx, |app, _| (headers(app), app.visible_photos().last().copied())), (3, Some(id)));
    let click = |selector, cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    click("timeline-day-start", cx);
    assert!(app.read_with(cx, |app, _| app.timeline_starts_at_four));
    assert_eq!(app.read_with(cx, |app, _| headers(app)), 2);
    click("timeline-use-file-dates", cx);
    assert_eq!(app.read_with(cx, |app, _| app.catalog.photo(id).capture_time), Some(expected));
    assert!(app.read_with(cx, |app, _| !app.timeline.as_ref().unwrap().day_headers().contains(&None)));
    app.update(cx, |app, cx| {
        app.flush_blocking().unwrap();
        {
            let db = crate::save::lock(app.db.as_ref().unwrap());
            assert_eq!(db.load_ui().unwrap()["timeline_starts_at_four"], true);
            assert_eq!(db.load().unwrap().unwrap().photo(id).capture_time, Some(expected));
        }
        app.undo(cx);
        assert_eq!(app.catalog.photo(id).capture_time, None);
        app.redo(cx);
        assert_eq!(app.catalog.photo(id).capture_time, Some(expected));
    });
    settle(cx);

    let switcher = cx.debug_bounds("timeline-scale").unwrap();
    cx.simulate_click(point(switcher.left() + switcher.size.width / 6.0, switcher.center().y), Modifiers::default());
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.timeline_nav.level), crate::timeline::Level::Years);
    click("timeline-month-2026-10", cx);
    assert_eq!(app.read_with(cx, |app, _| app.timeline_nav.level), crate::timeline::Level::Months);
    click("timeline-day-2026-10-03", cx);
    assert_eq!(app.read_with(cx, |app, _| app.timeline_nav.level), crate::timeline::Level::Days);
    assert_eq!(app.read_with(cx, |app, _| app.photo().name.clone()), "morning.jpg");

    let pointer = cx.debug_bounds("timeline-viewport").unwrap().center();
    cx.simulate_event(gpui_pre::ScrollWheelEvent {
        position: pointer, delta: gpui_pre::ScrollDelta::Lines(point(0.0, -1.0)),
        modifiers: Modifiers { control: true, ..Default::default() }, touch_phase: gpui_pre::TouchPhase::Moved,
    });
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.timeline_nav.level), crate::timeline::Level::Months);
    let pointer = cx.debug_bounds("timeline-viewport").unwrap().center();
    cx.simulate_event(gpui_pre::PinchEvent {
        position: pointer, delta: -0.23, modifiers: Modifiers::default(), phase: gpui_pre::TouchPhase::Moved,
    });
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.timeline_nav.level), crate::timeline::Level::Years);
    cx.update(|window, cx| window.focus(&app.read(cx).focus.clone(), cx));
    cx.simulate_keystrokes("=");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.timeline_nav.level), crate::timeline::Level::Months);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn import_play_and_trim_video(app: &Entity<Laika>, dir: &std::path::Path, cx: &mut VisualTestContext) {
    use crate::app::LibraryView;
    use crate::catalog::Source;
    use std::time::Duration;

    let card = dir.join("mixed-card/DCIM");
    std::fs::create_dir_all(&card).unwrap();
    let clip = card.join("moving-water.MOV");
    if !crate::video::test_clip(&clip) {
        eprintln!("Skipped video integration test because FFmpeg isn't installed");
        return;
    }
    image::RgbImage::from_pixel(80, 45, image::Rgb([90, 130, 170])).save(card.join("still.jpg")).unwrap();
    let click = |selector, cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    let tick = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_millis(100));
        settle(cx);
    };
    let before = app.update(cx, |app, cx| {
        app.set_library_view(LibraryView::Grid, cx);
        app.open_import_with(vec![card], cx);
        app.catalog.photos().len()
    });
    settle(cx);
    let importer = app.read_with(cx, |app, _| app.import_dialog.as_ref().unwrap().1.clone());
    importer.update(cx, |importer, cx| importer.start(cx));
    for _ in 0..50 {
        tick(cx);
        if app.read_with(cx, |app, _| app.catalog.photos().len() == before + 2) {
            break;
        }
    }
    let id = app.update(cx, |app, cx| {
        assert_eq!(app.catalog.photos().len(), before + 2);
        let photo = app.catalog.photos().iter().find(|photo| photo.name == "moving-water.MOV").unwrap();
        let id = photo.id;
        let info = photo.exif.video.unwrap();
        assert_eq!((info.width, info.height, info.duration_ms, info.audio), (160, 90, 3000, true));
        app.close_import(cx);
        app.filter_text_typed("moving-water", cx);
        assert_eq!(app.visible_photos(), [id]);
        app.select(id, cx);
        app.set_rating(4, false, cx);
        app.toggle_quick_collection(cx);
        app.mark_all("keywords", cx, |photo| photo.keywords.push("V36 river".into()));
        app.filter_text_typed("V36 river", cx);
        assert_eq!(app.visible_photos(), [id]);
        app.flush_blocking().unwrap();
        let db = crate::save::lock(app.db.as_ref().unwrap());
        let catalog = db.load().unwrap().unwrap();
        let saved = catalog.photo(id);
        assert_eq!(saved.exif.video, Some(info));
        assert_eq!(saved.rating, 4);
        assert!(saved.quick_collection);
        assert_eq!(saved.keywords, ["V36 river"]);
        id
    });
    settle(cx);
    assert!(cx.debug_bounds(name(format!("video-duration-{id}"))).is_some());
    app.update(cx, |app, cx| app.set_module(Module::Develop, cx));
    settle(cx);
    assert!(cx.debug_bounds("video-loupe").is_some());
    assert!(app.read_with(cx, |app, _| (app.module, app.library_view) == (Module::Library, LibraryView::Loupe)));

    click("video-play", cx);
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(25));
        tick(cx);
        if app.read_with(cx, |app, _| app.video_loupe.as_ref().unwrap().test_state().1 > 100) {
            break;
        }
    }
    assert!(app.read_with(cx, |app, _| {
        let (playing, position, _) = app.video_loupe.as_ref().unwrap().test_state();
        playing && position > 100
    }));
    click("video-play", cx);
    assert!(!app.read_with(cx, |app, _| app.video_loupe.as_ref().unwrap().test_state().0));

    let range = cx.debug_bounds("video-trim").unwrap();
    cx.simulate_click(point(range.origin.x + range.size.width * 0.78, range.center().y), Modifiers::default());
    settle(cx);
    let trim = app.read_with(cx, |app, _| app.video_loupe.as_ref().unwrap().test_state().2);
    assert!(trim.end < 3000 && trim.end > 1000, "{trim:?}");
    click("video-save", cx);
    let trimmed = dir.join("v36-trim.mp4");
    cx.simulate_new_path_selection(|_| Some(trimmed.clone()));
    settle(cx);
    let (info, _) = crate::video::probe(&trimmed).unwrap();
    assert!(info.duration_ms.abs_diff(trim.end - trim.start) < 100, "{info:?}, {trim:?}");
    assert!(info.audio && clip.is_file());

    click("video-capture", cx);
    let still = dir.join("v36-frame.png");
    cx.simulate_new_path_selection(|_| Some(still.clone()));
    settle(cx);
    for _ in 0..30 {
        tick(cx);
        if app.read_with(cx, |app, _| app.photo().name == "v36-frame.png") {
            break;
        }
    }
    let image = image::open(still).unwrap();
    assert_eq!((image.width(), image.height()), (160, 90));
    app.read_with(cx, |app, _| {
        assert_eq!(app.photo().name, "v36-frame.png");
        assert!(app.photo().exif.video.is_none());
        assert_eq!(app.source, Source::PreviousImport);
        assert!(app.video_loupe.is_none());
    });
}


#[cfg(any(target_os = "macos", target_os = "linux"))]
/// A01: an album made from the selection, duplicated, deleted and undone, and saved.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn albums_in_the_catalog(app: &Entity<Laika>, cx: &mut VisualTestContext) {
    use crate::album::layout::Span;
    use crate::app::LibraryView;
    use crate::catalog::Source;

    let (chosen, collections) = app.update(cx, |app, cx| {
        app.set_module(Module::Library, cx);
        app.set_library_view(LibraryView::Grid, cx);
        app.set_source(Source::All, cx);
        let shown = app.visible_photos();
        app.select(shown[2], cx);
        app.selection.select_all(&shown[..4]);
        (app.selected_photos(), app.catalog.collections.len())
    });
    settle(cx);
    assert_eq!(chosen.len(), 4);
    app.update(cx, |app, cx| app.new_album_from_selection(cx));
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.history_dialog.is_some()), "it asks for a name");
    cx.simulate_input("Hokkaidō");
    cx.simulate_keystrokes("enter");
    settle(cx);
    let id = app.read_with(cx, |app, _| {
        let collection = app.catalog.collections.iter().find(|c| c.name == "Hokkaidō").expect("the album's collection");
        assert_eq!(collection.group.as_deref(), Some(crate::album::GROUP));
        let album = app.catalog.albums.get(&collection.id).expect("the album");
        assert_eq!(album.cells.iter().map(|cell| cell.photo).collect::<Vec<_>>(), chosen, "in the order shown");
        assert_eq!(album.placed_count(), 4);
        collection.id.clone()
    });
    // Its row wears the album glyph and its menu offers Duplicate.
    assert!(cx.debug_bounds(name(format!("collection-{id}"))).is_some(), "the album is listed under Collections");
    let duplicate = app.read_with(cx, |app, _| app.collection_menu(&id).iter().position(|item| item.id == "duplicate-album"));
    assert!(duplicate.is_some());

    let page = app.update(cx, |app, cx| {
        app.catalog.albums.get_mut(&id).unwrap().set_span(chosen[0], Span::new(2, 1));
        app.collection_menu_chosen(&id, "duplicate-album", cx);
        let copy = app.catalog.collections.iter().find(|c| c.name == "Hokkaidō copy").expect("the duplicate").id.clone();
        assert_eq!(app.catalog.albums.get(&copy).unwrap().cells, app.catalog.albums.get(&id).unwrap().cells);
        app.undo(cx);
        assert!(app.catalog.collection(&copy).is_none() && app.catalog.albums.get(&copy).is_none(), "one undo takes the duplicate away");
        app.catalog.albums.get(&id).unwrap().clone()
    });
    settle(cx);

    // Deleting asks, then the album goes with its collection; one undo brings back its page.
    app.update(cx, |app, cx| {
        let delete = app.collection_menu(&id).iter().position(|item| item.id == "delete").unwrap();
        let item = app.collection_menu(&id)[delete].id.clone();
        app.collection_menu_chosen(&id, &item, cx);
    });
    settle(cx);
    cx.simulate_keystrokes("enter");
    settle(cx);
    app.update(cx, |app, cx| {
        assert!(app.catalog.collection(&id).is_none() && app.catalog.albums.get(&id).is_none());
        app.undo(cx);
        assert_eq!(app.catalog.albums.get(&id), Some(&page));
        assert_eq!(app.catalog.collection(&id).unwrap().members, chosen.iter().copied().collect());
        app.flush_blocking().unwrap();
        let loaded = crate::save::lock(app.db.as_ref().unwrap()).load().unwrap().unwrap();
        assert_eq!(loaded.albums, app.catalog.albums, "albums are saved");

        app.catalog.delete_collection(&id);
        assert_eq!(app.catalog.collections.len(), collections);
        app.catalog_dirty = true;
        app.undo_log = Default::default();
        app.save_now(cx);
    });
    settle(cx);
}

fn stacks_and_keywords(app: &Entity<Laika>, cx: &mut VisualTestContext) {
    use gpui_pre::Focusable;

    use crate::app::LibraryView;
    use crate::history::Ask;

    let original = app.read_with(cx, |app, _| app.selected);
    let (first, second, original_keywords) = app.update(cx, |app, cx| {
        app.set_library_view(LibraryView::Grid, cx);
        let ids = app.visible_photos();
        let first = ids[0];
        let second = ids[1];
        app.select(first, cx);
        app.click_photo(second, Modifiers { shift: true, ..Default::default() }, cx);
        (first, second, [first, second].map(|id| app.catalog.photo(id).keywords.clone()))
    });
    settle(cx);
    let focus = app.read_with(cx, |app, _| app.focus.clone());
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-g" } else { "ctrl-g" });
    settle(cx);
    let cover = app.read_with(cx, |app, _| {
        let stack = app.catalog.stacks.containing(first).unwrap();
        assert!(!stack.expanded);
        assert_eq!(stack.members.len(), 2);
        assert_eq!(app.visible_order().len() + 1, app.catalog.photos().len());
        stack.members[0]
    });
    let badge = cx.debug_bounds(name(format!("stack-badge-{cover}"))).unwrap();
    cx.simulate_click(badge.center(), Modifiers::default());
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.catalog.stacks.containing(first).unwrap().expanded));
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.simulate_keystrokes("s");
    settle(cx);
    app.update(cx, |app, cx| {
        app.set_library_view(LibraryView::Timeline, cx);
        assert_eq!(app.visible_order().len() + 1, app.catalog.photos().len());
        app.flush_blocking().unwrap();
        let loaded = crate::save::lock(app.db.as_ref().unwrap()).load().unwrap().unwrap();
        assert_eq!(loaded.stacks, app.catalog.stacks);
        app.unstack(cover, cx);
        app.set_library_view(LibraryView::Grid, cx);
        app.select(second, cx);
    });
    settle(cx);

    assert!(!original_keywords[1].iter().any(|word| word == "lake"));
    let editor = app.read_with(cx, |app, cx| app.keywords.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&editor, cx));
    cx.simulate_input("lak");
    settle(cx);
    assert!(cx.debug_bounds("tag-suggestion-0").is_some());
    cx.simulate_keystrokes("down enter");
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.photo().keywords.contains(&"lake".into())));

    let path = "Places|Iceland|Jökulsárlón";
    let renamed = "Places|Iceland|Glacier lagoon";
    app.update(cx, |app, cx| {
        app.finish_keyword_dialog(Ask::NewKeyword, path.to_owned(), cx);
    });
    settle(cx);
    app.update(cx, |app, cx| app.keyword_menu_chosen(Some(path.into()), "paint", cx));
    settle(cx);
    let at = |id, cx: &mut VisualTestContext| cx.debug_bounds(name(format!("grid-cell-{id}"))).unwrap().center();
    let start = at(first, cx);
    let end = at(second, cx);
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    settle(cx);
    app.update(cx, |app, cx| {
        assert!([first, second].iter().all(|&id| app.catalog.photo(id).keywords.contains(&path.into())));
        app.undo(cx);
        assert!([first, second].iter().all(|&id| !app.catalog.photo(id).keywords.contains(&path.into())));
        app.redo(cx);
        app.stop_keyword_painter(cx);
        app.finish_keyword_dialog(Ask::SaveKeywordSet, "Glacier shoot".into(), cx);
        app.finish_keyword_dialog(Ask::RenameKeyword, renamed.into(), cx);
        assert!([first, second].iter().all(|&id| app.catalog.photo(id).keywords.contains(&renamed.into())));
        app.flush_blocking().unwrap();
        let saved = crate::save::lock(app.db.as_ref().unwrap()).load().unwrap().unwrap();
        assert_eq!(saved.keyword_book, app.catalog.keyword_book);
        assert_eq!(saved.photo(first).keywords, app.catalog.photo(first).keywords);
        for (id, keywords) in [first, second].into_iter().zip(original_keywords) {
            app.catalog.photo_mut(id).keywords = keywords;
            app.dirty.insert(id);
        }
        app.catalog.keyword_book = Default::default();
        app.catalog_dirty = true;
        app.undo_log = Default::default();
        app.select(original, cx);
        app.set_module(Module::Develop, cx);
        app.save_now(cx);
    });
    settle(cx);
}


#[cfg(any(target_os = "macos", target_os = "linux"))]
fn metadata_preset_batch(app: &Entity<Laika>, dir: &std::path::Path, cx: &mut VisualTestContext) {
    use crate::app::LibraryView;
    use crate::ingest::{FileInfo, Imported, Report};
    use crate::photo_metadata::{Field, Values, View};

    let original = dir.join("batch-source.jpg");
    image::RgbImage::from_pixel(20, 16, image::Rgb([180, 130, 60])).save(&original).unwrap();
    let import = |count: usize, prefix: &str| Report {
        imported: (0..count).map(|index| {
            let path = dir.join(format!("{prefix}-{index:03}.jpg"));
            let size = std::fs::copy(&original, &path).unwrap();
            Imported {
                source: path.clone(),
                path,
                size,
                hash: format!("{prefix}-{index}"),
                info: FileInfo {
                    as_shot: None,
                    capture_time: crate::capture_time::CaptureTime::from_exif("2026:09:29 11:00:00", None, None),
                    exif: Default::default(),
                    xmp: Some(crate::metadata::Managed {
                        title: format!("Original {index}"),
                        aspect: 1.25,
                        ..Default::default()
                    }),
                },
                created: false,
                sidecar: None,
            }
        }).collect(),
        ..Default::default()
    };
    let report = import(300, "metadata-batch");
    let (first, second) = app.update(cx, |app, cx| {
        app.set_library_view(LibraryView::Grid, cx);
        app.auto_write_xmp = false;
        let first = app.catalog.next_id();
        assert_eq!(app.commit_file_import(&report, Default::default(), Module::Library, cx), Ok(300));
        app.metadata_panel.set_view(View::Iptc, cx);
        app.select(first, cx);
        app.click_photo(first + 1, Modifiers { shift: true, ..Default::default() }, cx);
        (first, first + 1)
    });
    settle(cx);
    assert!(cx.debug_bounds("metadata-mixed-title").is_some());
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.open_menu(MenuTarget::MetadataPresets, point(px(240.0), px(160.0)), window, cx);
        });
    });
    choose(0, 0, cx);
    assert!(cx.debug_bounds("metadata-preset-editor").is_some());
    cx.simulate_keystrokes("escape");
    settle(cx);
    let notice = "© 2026 Glacier Studio";
    let mut rights = Values::default();
    rights.insert(Field::Copyright, notice.into());
    app.update(cx, |app, cx| {
        app.prefs.edit(&METADATA_PRESETS).insert("Glacier rights".into(), rights.clone());
        app.select_all(cx);
        assert_eq!(app.selected_photos().len(), 300);
        app.metadata_presets_chosen("write:Glacier rights", cx);
    });
    settle(cx);
    for file in &report.imported {
        let packet = crate::metadata::read_packet(&file.path).unwrap();
        assert_eq!(packet.get("dc:rights").as_deref(), Some(notice), "{}", file.path.display());
    }
    app.update(cx, |app, cx| {
        assert!(app.xmp_writing.is_empty());
        app.flush_blocking().unwrap();
        let saved = crate::save::lock(app.db.as_ref().unwrap()).load().unwrap().unwrap();
        assert_eq!(saved.photo(first).title, "Original 0");
        assert_eq!(saved.photo(second).title, "Original 1");
        assert_eq!(saved.photo(first).details.get(Field::Copyright), Some(notice));
        app.undo(cx);
        assert!(app.selected_photos().iter().all(|&id| app.catalog.photo(id).details.get(Field::Copyright) == Some("")));
        app.redo(cx);
        assert!(app.selected_photos().iter().all(|&id| app.catalog.photo(id).details.get(Field::Copyright) == Some(notice)));
    });
    let next = import(1, "metadata-import");
    app.update(cx, |app, cx| {
        app.auto_write_xmp = true;
        let id = app.catalog.next_id();
        let mut edits = crate::importer::ImportEdits::default();
        edits.metadata = Some(rights);
        assert_eq!(app.commit_file_import(&next, edits, Module::Library, cx), Ok(1));
        assert_eq!(app.catalog.photo(id).details.get(Field::Copyright), Some(notice));
    });
    settle(cx);
    assert_eq!(crate::metadata::read_packet(&next.imported[0].path).unwrap().get("dc:rights").as_deref(), Some(notice));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn rotate_a_selection_in_library_and_develop(app: &Entity<Laika>, cx: &mut VisualTestContext) {
    use crate::app::LibraryView;
    use crate::imaging::orientation::Orientation;

    let (original, ids) = app.update(cx, |app, cx| {
        let original = app.selected;
        app.set_library_view(LibraryView::Grid, cx);
        app.set_source(crate::catalog::Source::All, cx);
        let ids = app.visible_photos();
        assert_eq!(ids.len(), 20);
        app.select(ids[0], cx);
        app.click_photo(ids[19], Modifiers { shift: true, ..Default::default() }, cx);
        (original, ids)
    });
    let has_orientation = |expected, cx: &mut VisualTestContext| {
        app.read_with(cx, |app, _| {
            assert_eq!(app.selected_photos().len(), 20);
            assert!(ids.iter().all(|&id| app.catalog.photo(id).settings.orientation == expected));
        });
    };
    let focus = app.read_with(cx, |app, _| app.focus.clone());
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-]" } else { "ctrl-]" });
    settle(cx);
    has_orientation(Orientation::Clockwise, cx);
    app.update(cx, |app, cx| app.set_module(Module::Develop, cx));
    settle(cx);
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-[" } else { "ctrl-[" });
    settle(cx);
    has_orientation(Orientation::Normal, cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-z" } else { "ctrl-z" });
    settle(cx);
    has_orientation(Orientation::Clockwise, cx);
    app.update(cx, |app, _| {
        app.flush_blocking().unwrap();
        let saved = crate::save::lock(app.db.as_ref().unwrap()).load().unwrap().unwrap();
        for &id in &ids {
            let photo = saved.photo(id);
            assert_eq!(photo.settings.orientation, Orientation::Clockwise);
            assert!((photo.display_aspect() * photo.photo_aspect() - 1.0).abs() < 0.001);
        }
    });
    cx.update(|window, cx| window.dispatch_action(Box::new(crate::shortcuts::FlipHorizontal), cx));
    settle(cx);
    has_orientation(Orientation::Transpose, cx);
    cx.update(|window, cx| window.dispatch_action(Box::new(crate::shortcuts::FlipVertical), cx));
    settle(cx);
    has_orientation(Orientation::Counterclockwise, cx);
    app.update(cx, |app, cx| {
        for _ in 0..3 {
            app.undo(cx);
        }
        assert!(ids.iter().all(|&id| app.catalog.photo(id).settings.orientation == Orientation::Normal));
        app.undo_log = Default::default();
        app.select(original, cx);
        app.set_module(Module::Develop, cx);
    });
    settle(cx);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn straighten_a_rotated_horizon(app: &Entity<Laika>, dir: &std::path::Path, cx: &mut VisualTestContext) {
    use crate::imaging::orientation::Orientation;
    use crate::ingest::{FileInfo, Imported, Report};

    let path = dir.join("tilted-horizon.jpg");
    let tilt = 4.0_f32;
    let slope = tilt.to_radians().tan();
    image::RgbImage::from_fn(450, 320, |x, y| {
        let horizon = 164.0 + (x as f32 - 225.0) * slope;
        let value = (45.0 + 155.0 * ((horizon - y as f32) / 6.0 + 0.5).clamp(0.0, 1.0)) as u8;
        image::Rgb([value; 3])
    }).save(&path).unwrap();
    let report = Report {
        imported: vec![Imported {
            source: path.clone(), path, size: 0, hash: "tilted-horizon".into(),
            info: FileInfo {
                as_shot: None, capture_time: None,
                exif: crate::catalog::Exif { dimensions: "450 × 320".into(), ..Default::default() }, xmp: None,
            },
            created: false, sidecar: None,
        }],
        ..Default::default()
    };
    app.update(cx, |app, cx| {
        app.auto_write_xmp = false;
        assert_eq!(app.commit_file_import(&report, Default::default(), Module::Develop, cx), Ok(1));
        app.orient_selection(Orientation::Clockwise, "Rotate Right", cx);
        app.orient_selection(Orientation::FlipHorizontal, "Flip Horizontal", cx);
        app.toggle_crop_tool(cx);
    });
    settle(cx);
    let auto = cx.debug_bounds("crop-auto-button").expect("Auto straighten button");
    cx.simulate_click(auto.center(), Modifiers::default());
    settle(cx);
    app.read_with(cx, |app, _| {
        let settings = app.photo().settings;
        assert_eq!(settings.orientation, Orientation::Transpose);
        assert!((settings.crop.angle - tilt).abs() < 0.4, "got {}", settings.crop.angle);
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_workspace_opens_and_restores_its_panels(cx: &mut TestAppContext) {
    use crate::catalog::{Catalog, Flag};
    use crate::db::{Db, WriteBatch};
    use crate::shortcuts::Command;
    use gpui_pre::{AppContext, Bounds, WindowBounds, WindowOptions, size};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.sqlite");
    let options = || WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.0), px(0.0)), size(px(1100.0), px(700.0))))),
        ..Default::default()
    };
    cx.update(crate::init);
    let db_path = path.clone();
    let window = cx.update(|cx| cx.open_window(options(), |window, cx| {
        cx.new(|cx| Laika::with_test_catalog(Catalog::sample(), db_path, window, cx))
    })).unwrap();
    let app = window.root(cx).unwrap();
    let mut window_cx = VisualTestContext::from_window(*window, cx);
    let visual = &mut window_cx;
    let click = |selector, visual: &mut VisualTestContext| {
        let bounds = visual.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}"));
        visual.simulate_click(bounds.center(), Modifiers::default());
        settle(visual);
    };
    settle(visual);

    let switcher = visual.debug_bounds("module-switcher").unwrap();
    visual.simulate_click(point(switcher.right() - px(22.0), switcher.center().y), Modifiers::default());
    settle(visual);
    assert_eq!(app.read_with(visual, |app, _| app.module), Module::Album);
    click("album-new", visual);
    assert!(app.read_with(visual, |app, _| app.history_dialog.is_some()));
    visual.simulate_keystrokes("enter");
    settle(visual);
    let album = app.read_with(visual, |app, _| app.active_album().unwrap().collection.clone());

    app.update(visual, |app, cx| {
        app.catalog.add_to_collection(&album, &[0, 1, 2]);
        let layout = app.catalog.albums.get_mut(&album).unwrap();
        layout.place(0, 0, None);
        layout.place(1, 1, None);
        app.catalog.photo_mut(0).flag = Flag::Unflagged;
        app.catalog.photo_mut(1).flag = Flag::Picked;
        app.catalog.photo_mut(2).flag = Flag::Unflagged;
        app.catalog.create_album("Newer album", None, &[3]);
        app.set_module(Module::Library, cx);
    });
    settle(visual);

    visual.update(|window, cx| app.update(cx, |app, cx| window.focus(&app.focus, cx)));
    visual.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-3" } else { "ctrl-3" });
    settle(visual);
    assert_eq!(app.read_with(visual, |app, _| app.module), Module::Album, "Album shortcut changes the module");
    assert_eq!(app.read_with(visual, |app, _| app.active_album().unwrap().collection.clone()), album);
    assert_eq!(app.read_with(visual, |app, _| app.active_album().unwrap().placed_count()), 2);
    assert!(visual.debug_bounds("album-card-0").is_some());
    click("album-tray-Unplaced", visual);
    assert_eq!(app.read_with(visual, |app, _| app.album_tray_order().to_vec()), [2]);
    click("album-tray-Picks", visual);
    assert_eq!(app.read_with(visual, |app, _| app.album_tray_order().to_vec()), [1]);
    click("album-tray-All", visual);
    assert_eq!(app.read_with(visual, |app, _| app.album_tray_order().to_vec()), [0, 1, 2]);

    app.update(visual, |app, cx| app.set_module(Module::Library, cx));
    settle(visual);
    #[cfg(target_os = "linux")]
    {
        click("menu-header-5", visual);
        click("menu-command-ShowAlbum", visual);
    }
    #[cfg(target_os = "macos")]
    {
        visual.update(|window, cx| {
            assert!(window.is_action_available(Command::ShowAlbum.menu_action().as_ref(), cx));
            window.dispatch_action(Command::ShowAlbum.menu_action(), cx);
        });
        settle(visual);
    }
    assert_eq!(app.read_with(visual, |app, _| app.module), Module::Album);
    assert_eq!(Command::ShowAlbum.group(), crate::shortcuts::Group::View);

    visual.simulate_keystrokes("f6");
    settle(visual);
    assert!(visual.debug_bounds("workspace-filmstrip").is_none());
    visual.simulate_keystrokes("tab");
    settle(visual);
    assert!(visual.debug_bounds("workspace-left").is_none() && visual.debug_bounds("workspace-right").is_none());
    visual.simulate_keystrokes("tab");
    settle(visual);
    for (selector, delta) in [("workspace-divider-left", 36.0), ("workspace-divider-right", 24.0)] {
        let grip = visual.debug_bounds(selector).unwrap().center();
        visual.simulate_mouse_down(grip, MouseButton::Left, Modifiers::default());
        let target = point(grip.x + px(delta), grip.y);
        visual.simulate_mouse_move(target, Some(MouseButton::Left), Modifiers::default());
        visual.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
        settle(visual);
    }
    let left = visual.debug_bounds("workspace-left").unwrap().size.width;
    let right = visual.debug_bounds("workspace-right").unwrap().size.width;
    assert_eq!((left, right), (px(272.0), px(252.0)));
    assert!(visual.debug_bounds("album-canvas").unwrap().size.width >= px(420.0));

    let mut db = Db::open(&path).unwrap();
    app.read_with(visual, |app, _| {
        db.save_all(&app.catalog).unwrap();
        db.write(&WriteBatch { ui: Some(app.ui_state()), ..Default::default() }).unwrap();
    });
    drop(db);
    visual.update(|window, _| window.remove_window());
    drop(window_cx);
    let db = Db::open(&path).unwrap();
    let restored = db.load().unwrap().unwrap();
    let state = db.load_ui().unwrap();
    drop(db);
    let window = cx.update(|cx| cx.open_window(options(), |window, cx| {
        cx.new(|cx| {
            let mut app = Laika::with_test_catalog(restored, path.clone(), window, cx);
            app.apply_ui_state(Some(&state), cx);
            app
        })
    })).unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    settle(&mut visual);
    assert_eq!(app.read_with(&visual, |app, _| app.module), Module::Album);
    assert_eq!(app.read_with(&visual, |app, _| app.active_album().unwrap().collection.clone()), album);
    assert_eq!(visual.debug_bounds("workspace-left").unwrap().size.width, left);
    assert_eq!(visual.debug_bounds("workspace-right").unwrap().size.width, right);
    assert!(visual.debug_bounds("workspace-filmstrip").is_none());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_help_walkthrough_goes_from_library_selection_to_export(cx: &mut TestAppContext) {
    use crate::catalog::{Catalog, Origin};
    use gpui_pre::{AppContext, Bounds, WindowBounds, WindowOptions, size};

    let _catalog_window = CATALOG_WINDOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut photos = Catalog::sample().photos()[..2].to_vec();
    for (i, photo) in photos.iter_mut().enumerate() {
        let image_file = dir.path().join(format!("photo-{i}.png"));
        image::RgbImage::from_pixel(96, 64, image::Rgb([40, 80 + i as u8, 120]))
            .save(&image_file)
            .unwrap();
        photo.origin = Origin::File { path: image_file };
        photo.settings = Default::default();
    }
    let catalog = Catalog::new("Album help", photos, Vec::new(), 0);
    cx.update(crate::init);
    let window = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(1440.), px(900.)),
                    ))),
                    ..Default::default()
                },
                |window, cx| {
                    cx.new(|cx| {
                        Laika::with_test_catalog(
                            catalog,
                            dir.path().join("catalog.sqlite"),
                            window,
                            cx,
                        )
                    })
                },
            )
        })
        .unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    settle(cx);

    cx.simulate_keystrokes("g secondary-a");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.selected_photos()).len(), 2);
    cx.dispatch_action(crate::shortcuts::NewAlbum);
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.history_dialog.is_some()));
    cx.simulate_input("Walkthrough");
    cx.simulate_keystrokes("enter");
    settle(cx);
    let switcher = cx.debug_bounds("module-switcher").expect("workspace switcher");
    cx.simulate_click(
        point(switcher.right() - px(22.0), switcher.center().y),
        Modifiers::default(),
    );
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.module), Module::Album);
    assert_eq!(
        app.read_with(cx, |app, _| app.active_album().unwrap().placed_count()),
        2
    );

    let click = |id, cx: &mut VisualTestContext| {
        let at = cx.debug_bounds(id).unwrap_or_else(|| panic!("Missing {id}")).center();
        cx.simulate_click(at, Modifiers::default());
        settle(cx);
    };
    click("panel-help-album", cx);
    assert!(cx.debug_bounds("laika-help").is_some());
    cx.simulate_keystrokes("escape");
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.help_dialog.is_none()));

    click("album-export", cx);
    assert_eq!(cx.pending_prompt().unwrap().0, "2 photos have no alt text.");
    cx.simulate_prompt_answer("Export Anyway");
    settle(cx);
    assert!(cx.did_prompt_for_paths());
    let parent = std::env::var_os("LAIKA_ALBUM_HELP_FIXTURE")
        .map_or_else(|| dir.path().join("publish"), std::path::PathBuf::from);
    std::fs::create_dir_all(&parent).unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![parent.clone()]));
    for _ in 0..200 {
        settle(cx);
        if app.read_with(cx, |app, _| {
            app.activity.latest_completed("Export Album").is_some()
        }) {
            break;
        }
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(200));
    }
    let folder = app.read_with(cx, |app, _| {
        app.active_album()
            .unwrap()
            .exported
            .as_ref()
            .unwrap()
            .folder
            .clone()
    });
    let page = std::fs::read_to_string(folder.join("index.html")).unwrap();
    assert!(page.contains("<h1>Walkthrough</h1>"));
    assert_eq!(page.matches("<figure ").count(), 2);
    assert!(folder.join("images/001-2048.jpg").is_file());
    assert!(folder.join("images/002-2048.jpg").is_file());
    eprintln!("Album help publishing fixture: {}", folder.display());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_empty_states_and_loading_preview(cx: &mut TestAppContext) {
    use crate::catalog::{Catalog, Flag};
    use gpui_pre::{AppContext, Bounds, WindowBounds, WindowOptions, size};

    let _catalog_window = CATALOG_WINDOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let window = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(1440.), px(900.)),
                    ))),
                    ..Default::default()
                },
                |window, cx| {
                    cx.new(|cx| {
                        let catalog = Catalog::new("Album states", Vec::new(), Vec::new(), 0);
                        let mut app = Laika::with_test_catalog(
                            catalog,
                            dir.path().join("catalog.sqlite"),
                            window,
                            cx,
                        );
                        app.set_module(Module::Album, cx);
                        app
                    })
                },
            )
        })
        .unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    let bounds = |selector, cx: &mut VisualTestContext| {
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("Missing {selector}"))
    };
    let click = |selector, cx: &mut VisualTestContext| {
        let at = bounds(selector, cx).center();
        cx.simulate_click(at, Modifiers::default());
        settle(cx);
    };
    settle(cx);
    bounds("Make an album from photos you've picked", cx);
    bounds(
        "Select photos in Library to create an album from the selection.",
        cx,
    );
    click("album-empty-selection", cx);
    assert!(app.read_with(cx, |app, _| app.history_dialog.is_none()));

    let sample = Catalog::sample();
    app.update(cx, |app, cx| {
        let mut photos = sample.photos()[..3].to_vec();
        photos[0].flag = Flag::Unflagged;
        photos[1].flag = Flag::Picked;
        photos[2].flag = Flag::Picked;
        app.catalog.add_photos(photos);
        app.select(0, cx);
    });
    settle(cx);
    assert!(
        cx.debug_bounds("Select photos in Library to create an album from the selection.")
            .is_none()
    );
    click("album-empty-selection", cx);
    cx.simulate_keystrokes("enter");
    settle(cx);
    let membership = |cx: &VisualTestContext| {
        app.read_with(cx, |app, _| {
            app.active_album()
                .unwrap()
                .cells
                .iter()
                .map(|cell| cell.photo)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(membership(cx), [0]);
    app.update(cx, |app, cx| {
        let id = app.active_album().unwrap().collection.clone();
        app.catalog.delete_collection(&id);
        cx.notify();
    });
    settle(cx);
    click("album-empty-picks", cx);
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert_eq!(membership(cx), [1, 2]);

    click("album-tray-Unplaced", cx);
    bounds("Every photo is on the page.", cx);
    click("album-tray-All", cx);
    cx.simulate_keystrokes("secondary-a backspace");
    settle(cx);
    assert!(cx.debug_bounds("Every photo is on the page.").is_none());
    assert!(bounds("album-empty-drop-target", cx).size.height > px(100.0));
    bounds("Drag photos here from the filmstrip", cx);
    bounds("album-page-title", cx);
    let from = bounds("filmstrip-1", cx).center();
    let to = bounds("album-empty-drop-target", cx).center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    for step in 1..=5 {
        let at = from + (to - from) * (step as f32 / 5.0);
        cx.simulate_mouse_move(at, Some(MouseButton::Left), Modifiers::default());
        settle(cx);
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.active_album().unwrap().placed_count() > 0));
    assert!(
        cx.debug_bounds("Drag photos here from the filmstrip")
            .is_none()
    );

    // Draw the first frame with a new photo before its thumbnail workers run.
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.catalog.add_photos([sample.photo(3).clone()]);
            let id = app.active_album().unwrap().collection.clone();
            app.catalog.add_to_collection(&id, &[3]);
            app.catalog.albums.get_mut(&id).unwrap().place(3, 0, None);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let status = bounds("Loading preview… 3", cx);
    assert_eq!(status.size, bounds("album-photo-3", cx).size);
    settle(cx);
    assert!(cx.debug_bounds("Loading preview… 3").is_none());
    assert!(app.read_with(cx, |app, _| app.current_thumb_image(3).is_some()));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_export_reports_destination_and_photo_errors(cx: &mut TestAppContext) {
    use crate::catalog::{Catalog, Origin};
    use gpui_pre::{AppContext, Bounds, WindowBounds, WindowOptions, size};
    use std::{io::ErrorKind, os::unix::fs::PermissionsExt};

    let _catalog_window = CATALOG_WINDOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("labelled.png");
    let corrupt = dir.path().join("damaged.png");
    let locked = dir.path().join("locked");
    let output = dir.path().join("output");
    image::RgbImage::from_pixel(48, 32, image::Rgb([40, 80, 120]))
        .save(&good)
        .unwrap();
    std::fs::write(&corrupt, b"invalid image").unwrap();
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    std::fs::create_dir(&output).unwrap();
    let mut catalog = Catalog::sample();
    for (id, path) in [&good, &corrupt].into_iter().enumerate() {
        let photo = catalog.photo_mut(id);
        photo.name = path.file_name().unwrap().to_string_lossy().into_owned();
        photo.origin = Origin::File { path: path.clone() };
        photo.settings = Default::default();
    }
    let album = catalog.create_album("Error report", None, &[0, 1]);
    let draft = catalog.albums.get_mut(&album).unwrap();
    for cell in &mut draft.cells {
        cell.alt = "Blue study".into();
    }
    cx.update(crate::init);
    let window = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(1440.), px(1000.)),
                    ))),
                    ..Default::default()
                },
                |window, cx| {
                    cx.new(|cx| {
                        let mut app = Laika::with_test_catalog(
                            catalog,
                            dir.path().join("catalog.sqlite"),
                            window,
                            cx,
                        );
                        app.set_module(Module::Album, cx);
                        app
                    })
                },
            )
        })
        .unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    settle(cx);

    let latest = |cx: &VisualTestContext| {
        app.read_with(cx, |app, _| app.activity.latest_completed("Export Album"))
    };
    let export = |parent: &std::path::Path, cx: &mut VisualTestContext| {
        let previous = latest(cx);
        cx.simulate_keystrokes("secondary-shift-enter");
        settle(cx);
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| Some(vec![parent.to_owned()]));
        for _ in 0..200 {
            settle(cx);
            if let Some(job) = latest(cx).filter(|id| Some(*id) != previous) {
                return job;
            }
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(200));
        }
        panic!("Export did not complete for {}", parent.display());
    };
    let unwritable = if std::fs::File::create(locked.join("probe")).is_ok() {
        // Test runners with elevated privileges may write to a directory with mode 0555.
        app.update(cx, |app, cx| {
            app.simulate_album_destination_failure(locked.clone(), ErrorKind::PermissionDenied, cx)
        });
        latest(cx).unwrap()
    } else {
        export(&locked, cx)
    };
    app.read_with(cx, |app, _| {
        let failure = &app.activity.failures(unwritable)[0];
        assert_eq!(failure.subject, "locked");
        assert_eq!(failure.reason, "The export folder is not writable.");
    });

    let partial = export(&output, cx);
    app.read_with(cx, |app, _| {
        assert!(app.activity.summary(partial).unwrap().contains("1 skipped"));
        let failure = &app.activity.failures(partial)[0];
        assert_eq!(failure.subject, "damaged.png");
        assert!(failure.reason.contains("Couldn't develop the photo."));
    });
    let published = output.join("error-report");
    let html = std::fs::read_to_string(published.join("index.html")).unwrap();
    assert_eq!(html.matches("<figure ").count(), 1);
    assert!(published.join("images/001-2048.jpg").is_file());

    app.update(cx, |app, cx| {
        app.simulate_album_destination_failure(output.clone(), ErrorKind::StorageFull, cx)
    });
    let full = latest(cx).unwrap();
    app.read_with(cx, |app, _| {
        let failure = &app.activity.failures(full)[0];
        assert_eq!(failure.subject, "output");
        assert_eq!(failure.reason, "The destination disk is full.");
    });
    assert_eq!(
        std::fs::read_to_string(published.join("index.html")).unwrap(),
        html
    );
    app.update(cx, |app, cx| app.open_activity(cx));
    settle(cx);
    for job in [unwritable, partial, full] {
        assert!(
            cx.debug_bounds(name(format!("activity-failure-{job}-0")))
                .is_some()
        );
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_exports_an_offline_archive_with_named_preview_caps(cx: &mut TestAppContext) {
    use crate::{
        album::output,
        catalog::{Catalog, Origin},
        smart_preview::{self, Proxies},
    };
    use gpui_pre::{AppContext, Bounds, WindowBounds, WindowOptions, size};

    let _catalog_window = CATALOG_WINDOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // The opt-in Mac run mounts a disposable APFS image on the system volume, even
    // when TMPDIR is on a mounted disk image. The default test moves the directory.
    let eject_disk =
        cfg!(target_os = "macos") && std::env::var_os("LAIKA_ALBUM_EJECT_ARCHIVE").is_some();
    let dir = if eject_disk {
        tempfile::tempdir_in("/private/tmp")
    } else {
        tempfile::tempdir()
    }
    .unwrap();
    let archive = dir.path().join("archive");
    let output_folder = dir.path().join("web");
    let catalog_path = dir.path().join("catalog.sqlite");
    std::fs::create_dir(&archive).unwrap();
    std::fs::create_dir(&output_folder).unwrap();

    let hdiutil = |args: &[&str]| {
        let result = std::process::Command::new("hdiutil")
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "hdiutil {args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    if eject_disk {
        let image = dir.path().join("album-test.sparseimage");
        hdiutil(&[
            "create",
            "-size",
            "256m",
            "-fs",
            "APFS",
            "-type",
            "SPARSE",
            "-volname",
            "Laika Album Test",
            image.to_str().unwrap(),
        ]);
        hdiutil(&[
            "attach",
            "-nobrowse",
            "-mountpoint",
            archive.to_str().unwrap(),
            image.to_str().unwrap(),
        ]);
    }

    let mut catalog = Catalog::sample();
    let files = [
        (archive.join("large.png"), 3200, 1600),
        (archive.join("smaller.png"), 1800, 900),
        (archive.join("no-preview.png"), 64, 48),
        (dir.path().join("local.png"), 96, 64),
    ];
    let proxies = Proxies::at(smart_preview::folder_for(&catalog_path));
    for (id, (path, width, height)) in files.iter().enumerate() {
        image::RgbImage::from_pixel(*width, *height, image::Rgb([36, 86, 128]))
            .save(path)
            .unwrap();
        let photo = catalog.photo_mut(id);
        photo.name = path.file_name().unwrap().to_string_lossy().into_owned();
        photo.origin = Origin::File { path: path.clone() };
        photo.settings = Default::default();
        photo.exif.dimensions = format!("{width} × {height}");
        if id < 2 {
            proxies.build(&photo.origin).unwrap();
        }
    }
    let id = catalog.create_album("Offline archive", None, &[0, 1, 2, 3]);
    let album = catalog.albums.get_mut(&id).unwrap();
    album.output = output::Settings::from_json(&serde_json::json!({
        "formats": "jpeg", "edge": "original", "full_size": "original", "widths": [640, 1280, 2800],
        "export": {"metadata": "all", "strip_location": false, "strip_personal": false}
    }));
    for cell in &mut album.cells {
        cell.alt = "Blue study".into();
    }
    cx.update(crate::init);
    let window = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(1560.), px(1120.)),
                    ))),
                    ..Default::default()
                },
                |window, cx| {
                    cx.new(|cx| {
                        let mut app = Laika::with_test_catalog(catalog, catalog_path, window, cx);
                        app.set_module(Module::Album, cx);
                        app
                    })
                },
            )
        })
        .unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    settle(cx);
    assert!(cx.debug_bounds("album-card-0").is_some());
    assert!(cx.debug_bounds("album-missing-badge-0").is_none());

    if eject_disk {
        hdiutil(&["detach", archive.to_str().unwrap()]);
        eprintln!("Ejected the disposable APFS archive before exporting the album");
    } else {
        std::fs::rename(&archive, dir.path().join("disconnected-archive")).unwrap();
    }
    assert!(files[..3].iter().all(|(path, _, _)| !path.exists()));
    app.update(cx, |app, cx| {
        app.set_module(Module::Library, cx);
        app.set_module(Module::Album, cx);
    });
    settle(cx);
    for photo in 0..3 {
        assert!(
            cx.debug_bounds(name(format!("album-missing-badge-{photo}")))
                .is_some()
        );
    }
    assert!(cx.debug_bounds("album-missing-badge-3").is_none());

    cx.simulate_keystrokes("secondary-shift-enter");
    settle(cx);
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![output_folder.clone()]));
    let wait_for_job = |kind, cx: &mut VisualTestContext| {
        for _ in 0..200 {
            settle(cx);
            if let Some(job) = app.read_with(cx, |app, _| app.activity.latest_completed(kind)) {
                return job;
            }
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(200));
        }
        panic!("{kind} did not finish");
    };
    let exported = wait_for_job("Export Album", cx);
    let check_report = |job, cx: &VisualTestContext| {
        app.read_with(cx, |app, _| {
            let notes = app.activity.notes(job);
            assert_eq!(notes.len(), 2);
            assert_eq!(notes[0].subject, "large.png");
            assert!(notes[0].detail.contains("2560 px"));
            assert_eq!(notes[1].subject, "smaller.png");
            assert!(notes[1].detail.contains("1800 px"));
            let failures = app.activity.failures(job);
            assert_eq!(failures.len(), 1);
            assert_eq!(failures[0].subject, "no-preview.png");
            assert!(
                failures[0]
                    .reason
                    .contains("Original is offline and no readable smart preview is available")
            );
        })
    };
    check_report(exported, cx);

    let folder = output_folder.join("offline-archive");
    let document = std::fs::read_to_string(folder.join("index.html")).unwrap();
    assert_eq!(document.matches("<figure ").count(), 3);
    assert!(document.contains("href=\"images/001-2560.jpg\""));
    assert!(document.contains("href=\"images/002-1800.jpg\""));
    for (prefix, cap) in [("001-", 2560), ("002-", 1800)] {
        let mut edges: Vec<_> = std::fs::read_dir(folder.join("images"))
            .unwrap()
            .filter_map(|entry| {
                let entry = entry.unwrap();
                entry
                    .file_name()
                    .to_str()
                    .unwrap()
                    .starts_with(prefix)
                    .then(|| {
                        let (w, h) = image::image_dimensions(entry.path()).unwrap();
                        w.max(h)
                    })
            })
            .collect();
        edges.sort_unstable();
        assert_eq!(edges, [640, 1280, cap]);
    }

    let at = cx.debug_bounds("album-reexport").unwrap().center();
    cx.simulate_click(at, Modifiers::default());
    let reexported = wait_for_job("Re-export Album", cx);
    check_report(reexported, cx);
    assert!(app.read_with(cx, |app, _| {
        app.activity
            .summary(reexported)
            .unwrap()
            .contains("3 unchanged photos reused")
    }));
    app.update(cx, |app, cx| app.open_activity(cx));
    settle(cx);
    for index in 0..2 {
        assert!(
            cx.debug_bounds(name(format!("activity-note-{reexported}-{index}")))
                .is_some()
        );
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_canvas_uses_page_pixels_at_each_breakpoint(cx: &mut TestAppContext) {
    use crate::album::layout::Span;
    use crate::catalog::Catalog;
    use gpui_pre::{AppContext, Bounds, WindowBounds, WindowOptions, size};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::sample();
    let id = catalog.create_album("Canvas geometry", None, &[0, 1, 2]);
    let album = catalog.albums.get_mut(&id).unwrap();
    album.set_span(0, Span::new(2, 1));
    album.cell_mut(0).unwrap().caption = Some("Fog above the harbour".into());
    album.cell_mut(1).unwrap().caption = Some(String::new());
    cx.update(crate::init);
    let window = cx.update(|cx| cx.open_window(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.0), px(0.0)), size(px(1440.0), px(900.0))))),
        ..Default::default()
    }, |window, cx| cx.new(|cx| Laika::with_test_catalog(catalog, dir.path().join("catalog.sqlite"), window, cx)))).unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    cx.update(|window, cx| app.update(cx, |app, cx| {
        app.set_module(Module::Album, cx);
        app.toggle_workspace_sides(window, cx);
        app.toggle_workspace_edge(crate::workspace::Edge::Bottom, window, cx);
    }));
    settle(cx);
    let click = |selector, cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    let measure = |selector, cx: &mut VisualTestContext| {
        cx.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}")).size
    };
    click("album-zoom-100%", cx);
    assert_eq!(measure("album-page", cx).width, px(1200.0));
    assert_eq!(measure("album-photo-0", cx), size(px(764.0), px(334.0)));
    assert_eq!(measure("album-photo-1", cx), size(px(376.0), px(376.0)));
    assert!(cx.debug_bounds("album-caption-0").is_some());
    assert!(cx.debug_bounds("album-caption-1").is_none());

    click("album-breakpoint-tablet", cx);
    assert_eq!(measure("album-page", cx).width, px(768.0));
    assert_eq!(measure("album-photo-0", cx), size(px(720.0), px(312.0)));
    click("album-breakpoint-phone", cx);
    assert_eq!(measure("album-page", cx).width, px(375.0));
    assert_eq!(measure("album-photo-0", cx), size(px(327.0), px(285.0)));
    click("album-zoom-50%", cx);
    assert_eq!(measure("album-page", cx).width, px(187.5));
    assert_eq!(measure("album-photo-0", cx), size(px(163.5), px(142.5)));
    click("album-zoom-Fit", cx);
    assert_eq!(measure("album-page", cx).width, px(375.0));

    let bounds = cx.debug_bounds("album-card-1").unwrap();
    cx.simulate_click(bounds.center(), Modifiers::default());
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.selected), 1);
    assert_eq!(app.read_with(cx, |app, _| app.catalog.albums.get(&id).unwrap().cell(0).unwrap().span), Some(Span::new(2, 1)));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_breakpoint_previews_lock_placement_until_desktop(cx: &mut TestAppContext) {
    use crate::{album::layout::Span, catalog::Catalog, shortcuts::Command};
    use gpui_pre::{AppContext, Bounds, WindowBounds, WindowOptions, size};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::sample();
    let id = catalog.create_album("Arrange on Desktop", None, &[0, 1, 2, 3]);
    let album = catalog.albums.get_mut(&id).unwrap();
    album.set_span(0, Span::new(2, 1));
    album.unplace(3);
    let original = album.clone();
    cx.update(crate::init);
    let window = cx.update(|cx| cx.open_window(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.0), px(0.0)), size(px(1520.0), px(1050.0))))),
        ..Default::default()
    }, |window, cx| cx.new(|cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("catalog.sqlite"), window, cx);
        app.set_module(Module::Album, cx);
        app
    }))).unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    settle(cx);

    let bounds = |selector, cx: &mut VisualTestContext| {
        cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"))
    };
    let click = |selector, cx: &mut VisualTestContext| {
        let at = bounds(selector, cx).center();
        cx.simulate_click(at, Modifiers::default());
        settle(cx);
    };
    let drag = |from, to, cx: &mut VisualTestContext| {
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        for step in 1..=5 {
            let at = from + (to - from) * (step as f32 / 5.0);
            cx.simulate_mouse_move(at, Some(MouseButton::Left), Modifiers::default());
            settle(cx);
        }
        assert!(!app.read_with(cx, |app, _| app.album_gesture_active()));
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        settle(cx);
    };

    click("album-card-0", cx);
    assert!(cx.debug_bounds("album-resize-0-se").is_some());
    assert!(cx.debug_bounds("album-breakpoint-note").is_none());
    for breakpoint in ["album-breakpoint-tablet", "album-breakpoint-phone"] {
        click(breakpoint, cx);
        assert!(cx.debug_bounds("album-breakpoint-note").is_some());
        assert!(cx.debug_bounds("album-resize-0-se").is_none());
        assert!(cx.debug_bounds("album-span-options").is_none());
        click("album-template-square-grid", cx);

        let unplaced = bounds("filmstrip-3", cx).center();
        let first = bounds("album-card-0", cx).center();
        drag(unplaced, first, cx);
        let second = bounds("album-card-1", cx).center();
        drag(first, second, cx);

        click("album-card-0", cx);
        cx.simulate_keystrokes("alt-right alt-down delete backspace");
        settle(cx);
        app.update(cx, |app, cx| {
            let enabled = app.enabled_commands(cx);
            assert!(!enabled.contains(&Command::AlbumSpanWider));
            assert!(!enabled.contains(&Command::UnplaceAlbumPhotos));
            assert!(!enabled.contains(&Command::RemoveFromAlbum));
            app.remove_album_selection(cx);
        });
        assert_eq!(app.read_with(cx, |app, _| app.active_album().unwrap().clone()), original);
    }

    let caption = bounds("album-photo-caption", cx);
    cx.simulate_click(point(caption.center().x, caption.top() + px(45.0)), Modifiers::default());
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("Fog on the shore");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.active_album().unwrap().cell(0).unwrap().caption.clone()), Some("Fog on the shore".into()));

    click("album-breakpoint-desktop", cx);
    assert!(cx.debug_bounds("album-breakpoint-note").is_none());
    click("album-card-0", cx);
    assert!(cx.debug_bounds("album-resize-0-se").is_some());
    assert!(cx.debug_bounds("album-span-options").is_some());
    cx.simulate_keystrokes("alt-right");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.active_album().unwrap().cell(0).unwrap().span), Some(Span::new(3, 1)));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_story_panel_edits_text_and_enables_breakpoint_overrides(cx: &mut TestAppContext) {
    use crate::{album::layout::Breakpoint, catalog::Catalog};
    use gpui_pre::{AppContext, Bounds, WindowBounds, WindowOptions, size};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::sample();
    catalog.create_album("Walking notes", None, &[0, 1]);
    cx.update(crate::init);
    let window = cx.update(|cx| cx.open_window(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.0), px(0.0)), size(px(1620.0), px(1300.0))))),
        ..Default::default()
    }, |window, cx| cx.new(|cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("catalog.sqlite"), window, cx);
        app.set_module(Module::Album, cx);
        app
    }))).unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    settle(cx);
    let bounds = |selector, cx: &mut VisualTestContext| {
        cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"))
    };
    let click = |selector, cx: &mut VisualTestContext| {
        let at = bounds(selector, cx).center();
        cx.simulate_click(at, Modifiers::default());
        settle(cx);
    };
    let photo_top = bounds("album-card-0", cx).top();
    click("album-panel-photo", cx);
    click("album-panel-page", cx);
    click("album-add-section", cx);
    let input = bounds("album-story-input-1", cx);
    cx.simulate_click(point(input.center().x, input.top() + px(32.0)), Modifiers::default());
    cx.simulate_input("Opening section");
    settle(cx);
    assert!(bounds("album-story-block-1", cx).top() >= photo_top);
    assert!(bounds("album-card-0", cx).top() > bounds("album-story-block-1", cx).bottom());

    click("album-panel-page", cx);
    click("album-panel-layout", cx);
    click("album-breakpoint-tablet", cx);
    click("album-breakpoint-override", cx);
    assert!(app.read_with(cx, |app, _| app.active_album().unwrap().grid_override(Breakpoint::Tablet).is_some()));
    assert!(app.read_with(cx, |app, _| app.active_album().unwrap().grid_override(Breakpoint::Phone).is_none()));
    click("album-breakpoint-override", cx);
    assert!(app.read_with(cx, |app, _| app.active_album().unwrap().grid_override(Breakpoint::Tablet).is_none()));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_template_cards_apply_and_undo_with_canvas_geometry(cx: &mut TestAppContext) {
    use crate::album::{layout::{Breakpoint, Span}, page::STUDIO};
    use crate::catalog::Catalog;
    use gpui_pre::{AppContext, Bounds, WindowBounds, WindowOptions, size};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::sample();
    let id = catalog.create_album("Templates", None, &[0, 1, 2, 3, 4, 5]);
    let album = catalog.albums.get_mut(&id).unwrap();
    album.set_span(0, Span::new(2, 3));
    let cell = album.cell_mut(1).unwrap();
    cell.caption = Some("Evening".into());
    cell.alt = "River below the bridge".into();
    cell.focal = (0.2, 0.74);
    let before = album.clone();
    cx.update(crate::init);
    let window = cx.update(|cx| cx.open_window(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.0), px(0.0)), size(px(1620.0), px(1050.0))))),
        ..Default::default()
    }, |window, cx| cx.new(|cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("catalog.sqlite"), window, cx);
        app.set_module(Module::Album, cx);
        app
    }))).unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    settle(cx);
    let click = |selector, cx: &mut VisualTestContext| {
        let at = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}")).center();
        cx.simulate_click(at, Modifiers::default());
        settle(cx);
    };
    click("album-zoom-100%", cx);
    for template in ["mixed-spans", "square-grid", "editorial-rows", "single-column",
        "contact-sheet", "masonry-pairs", "hero-grid", "filmstrip"] {
        click("album-breakpoint-desktop", cx);
        click(name(format!("album-template-{template}")), cx);
        app.read_with(cx, |app, _| {
            let album = app.active_album().unwrap();
            assert_eq!(album.template, template);
            for (cell, original) in album.cells.iter().zip(&before.cells) {
                let mut restored = cell.clone();
                assert!(restored.span.is_none());
                restored.span = original.span;
                assert_eq!(&restored, original);
            }
        });
        for breakpoint in Breakpoint::ALL {
            click(name(format!("album-breakpoint-{}", breakpoint.id())), cx);
            let rect = app.read_with(cx, |app, _| {
                let layout = app.active_album().unwrap().layout(&app.catalog, breakpoint);
                layout.rect(layout.find(0).unwrap(), STUDIO.content_width(breakpoint))
            });
            let painted = cx.debug_bounds("album-card-0").unwrap().size;
            assert!((f32::from(painted.width) - rect.width).abs() < 1.0, "{template} {breakpoint:?}");
            assert!((f32::from(painted.height) - rect.height).abs() < 1.0, "{template} {breakpoint:?}");
        }
        if template == "filmstrip" {
            assert!(cx.debug_bounds("album-page-filmstrip").is_none());
            app.update(cx, |app, cx| assert!(app.navigate_album(0, 1, cx)));
            settle(cx);
            assert_eq!(app.read_with(cx, |app, _| app.selected), 1);
            app.update(cx, |app, cx| app.select(0, cx));
            click("album-breakpoint-tablet", cx);
            assert!(cx.debug_bounds("album-page-filmstrip").is_some());
            app.update(cx, |app, cx| {
                assert!(app.navigate_album(1, 0, cx));
            });
            settle(cx);
            assert!(app.read_with(cx, |app, _| app.selected) > 0);
        }
        app.update(cx, |app, cx| app.undo(cx));
        settle(cx);
        app.read_with(cx, |app, _| assert_eq!(app.active_album().unwrap(), &before));
    }
    if cx.debug_bounds("album-panel-photo").is_some() && app.read_with(cx, |app, _| app.album_workspace.photo_open()) {
        click("album-panel-photo", cx);
    }
    click("album-panel-layout", cx);
    for selector in ["album-grid-columns", "album-grid-gutter", "album-grid-row-ratio"] {
        assert!(cx.debug_bounds(selector).is_some());
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_theme_controls_update_the_canvas_and_warn_about_contrast(cx: &mut TestAppContext) {
    use crate::catalog::{Catalog, Origin};
    use gpui_pre::{AppContext, Bounds, WindowBounds, WindowOptions, size};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("harbour.png");
    image::RgbImage::from_pixel(96, 64, image::Rgb([35, 100, 148])).save(&path).unwrap();
    let mut catalog = Catalog::sample();
    let photo = catalog.photo_mut(0);
    photo.origin = Origin::File { path };
    photo.settings = Default::default();
    let id = catalog.create_album("Theme test", None, &[0]);
    catalog.albums.get_mut(&id).unwrap().cell_mut(0).unwrap().caption = Some("Fog at sea".into());
    cx.update(crate::init);
    let window = cx.update(|cx| cx.open_window(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.0), px(0.0)), size(px(1600.0), px(1400.0))))),
        ..Default::default()
    }, |window, cx| cx.new(|cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("catalog.sqlite"), window, cx);
        app.set_module(Module::Album, cx);
        app
    }))).unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    settle(cx);
    let bounds = |selector, cx: &mut VisualTestContext| {
        cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"))
    };
    let click = |selector, cx: &mut VisualTestContext| {
        let at = bounds(selector, cx).center();
        cx.simulate_click(at, Modifiers::default());
        settle(cx);
    };
    let style = |cx: &VisualTestContext| app.read_with(cx, |app, _| app.active_album().unwrap().theme.page());
    if cx.debug_bounds("album-panel-photo").is_some() {
        click("album-panel-photo", cx);
    }
    click("album-panel-theme", cx);
    click("album-theme-preset-Paper", cx);
    assert_eq!(style(cx).background, 0xfffdf8);
    assert!(cx.debug_bounds("album-theme-contrast-accent").is_none());
    click("album-theme-pairing-mono", cx);
    assert_eq!(style(cx).caption_font, "IBM Plex Mono");
    click("album-theme-pairing-light", cx);
    assert_eq!(style(cx).title_weight, gpui_pre::FontWeight::LIGHT);
    click("album-theme-preset-Studio", cx);

    let accent = bounds("album-theme-accent", cx);
    cx.simulate_click(point(accent.left() + px(15.0), accent.top() + px(12.0)), Modifiers::default());
    settle(cx);
    click("album-theme-hex", cx);
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("#080147");
    settle(cx);
    assert_eq!(style(cx).accent, 0x080147);
    assert!(cx.debug_bounds("album-theme-contrast-accent").is_some());
    click("album-theme-fix-accent", cx);
    assert_ne!(style(cx).accent, 0x080147);
    assert!(cx.debug_bounds("album-theme-contrast-accent").is_none());

    let accent = bounds("album-theme-accent", cx);
    cx.simulate_click(point(accent.left() + px(15.0), accent.top() + px(12.0)), Modifiers::default());
    settle(cx);
    let captioned = bounds("album-photo-0", cx).size.height;
    click("album-theme-captions", cx);
    assert!(cx.debug_bounds("album-caption-0").is_none());
    assert!(bounds("album-photo-0", cx).size.height > captioned);
    click("album-theme-hover-zoom", cx);
    assert!(style(cx).hover_zoom);
    let title = bounds("album-theme-title-size", cx);
    cx.simulate_click(point(title.right() - px(8.0), title.bottom() - px(8.0)), Modifiers::default());
    settle(cx);
    assert!(style(cx).title_size > 42.0);
    let corners = bounds("album-theme-rounded-corners", cx);
    cx.simulate_click(point(corners.right() - px(3.0), corners.bottom() - px(8.0)), Modifiers::default());
    settle(cx);
    assert!(style(cx).radius > 4.0);

    click("album-theme-sample", cx);
    for _ in 0..100 {
        cx.run_until_parked();
        if cx.debug_bounds("album-theme-proposal").is_some() { break; }
    }
    assert!(cx.debug_bounds("album-theme-proposal").is_some());
    assert_eq!(style(cx).background, 0x121517);
    click("album-theme-name", cx);
    cx.simulate_input("Harbour");
    settle(cx);
    click("album-theme-save", cx);
    assert!(cx.debug_bounds("album-theme-preset-Harbour").is_some());
    click("album-theme-preset-Laika", cx);
    assert_eq!(style(cx).background, 0x17191f);
    click("album-theme-preset-Harbour", cx);
    assert_eq!(style(cx).background, 0x121517);
    assert!(style(cx).hover_zoom);
    assert!(cx.debug_bounds("album-caption-0").is_none());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_page_text_edits_in_place_and_in_the_sidebar_share_undo(cx: &mut TestAppContext) {
    use crate::{capture_time::CaptureTime, catalog::Catalog};
    use gpui_pre::{AppContext, Bounds, WindowBounds, WindowOptions, size};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::sample();
    for (index, id) in [0, 1].into_iter().enumerate() {
        catalog.photo_mut(id).capture_time =
            CaptureTime::parse_metadata(&format!("2026-02-0{}T12:00:00", index + 1));
    }
    let id = catalog.create_album("Field notes", None, &[0, 1]);
    let page = &mut catalog.albums.get_mut(&id).unwrap().page;
    page.eyebrow = "NORTH".into();
    page.lede = "An evening by the sea".into();
    page.meta = "{count} photographs · {dates}".into();
    let expected_meta = "2 photographs · Feb 1, 2026 – Feb 2, 2026";
    cx.update(crate::init);
    let window = cx.update(|cx| cx.open_window(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.0), px(0.0)), size(px(1620.0), px(1200.0))))),
        ..Default::default()
    }, |window, cx| cx.new(|cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("catalog.sqlite"), window, cx);
        app.set_module(Module::Album, cx);
        app
    }))).unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    settle(cx);
    let bounds = |selector, cx: &mut VisualTestContext| {
        cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"))
    };
    let click = |selector, cx: &mut VisualTestContext| {
        let at = bounds(selector, cx).center();
        cx.simulate_click(at, Modifiers::default());
        settle(cx);
    };
    let page = |cx: &VisualTestContext| app.read_with(cx, |app, _| app.active_album().unwrap().page.clone());
    let type_text = |cx: &mut VisualTestContext, chunks: &[&str]| {
        cx.simulate_keystrokes("secondary-a");
        for chunk in chunks {
            cx.simulate_input(chunk);
            settle(cx);
        }
    };
    if cx.debug_bounds("album-panel-photo").is_some() {
        click("album-panel-photo", cx);
    }
    click("album-panel-page", cx);
    assert_eq!(app.read_with(cx, |app, _| app.album_workspace.canvas.displayed_meta().unwrap().to_owned()), expected_meta);
    let title = bounds("album-page-title", cx);
    let gallery = bounds("album-card-0", cx);
    click("album-page-title", cx);
    assert!(cx.debug_bounds("album-page-inline-editor").is_some());
    assert_eq!(bounds("album-page-title", cx).size.height, title.size.height);
    assert_eq!(bounds("album-card-0", cx).origin.y, gallery.origin.y);
    type_text(cx, &["Around", " the bay"]);
    assert_eq!(page(cx).title, "Around the bay");
    cx.simulate_keystrokes("escape");
    settle(cx);
    assert!(cx.debug_bounds("album-page-inline-editor").is_none());
    assert_eq!(page(cx).title, "Around the bay");

    click("album-page-field-title", cx);
    type_text(cx, &["Winter", " shore"]);
    click("album-page-field-eyebrow", cx);
    assert_eq!(page(cx).title, "Winter shore");
    for expected in ["Around the bay", ""] {
        app.update(cx, |app, cx| app.undo(cx));
        settle(cx);
        assert_eq!(page(cx).title, expected);
    }
    for expected in ["Around the bay", "Winter shore"] {
        app.update(cx, |app, cx| app.redo(cx));
        settle(cx);
        assert_eq!(page(cx).title, expected);
    }

    click("album-page-eyebrow", cx);
    type_text(cx, &["WEST"]);
    click("album-page-lede", cx);
    type_text(cx, &["First line", "\nSecond line"]);
    click("album-page-meta", cx);
    cx.simulate_keystrokes("secondary-a secondary-c");
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("{count} photographs · {dates}"));
    type_text(cx, &["{count} prints"]);
    cx.simulate_keystrokes("escape");
    settle(cx);
    assert_eq!(page(cx).eyebrow, "WEST");
    assert_eq!(page(cx).lede, "First line\nSecond line");
    assert_eq!(page(cx).meta, "{count} prints");
    assert_eq!(app.read_with(cx, |app, _| app.album_workspace.canvas.displayed_meta().unwrap().to_owned()), "2 prints");

    for (selector, value) in [
        ("album-page-field-site-name", "Field & Shore"),
        ("album-page-field-back-label", "Other albums"),
        ("album-page-field-back-url", "https://example.test/albums"),
    ] {
        click(selector, cx);
        type_text(cx, &[value]);
    }
    assert_eq!(page(cx).site_name, "Field & Shore");
    assert_eq!(page(cx).back_label, "Other albums");
    assert_eq!(page(cx).back_url, "https://example.test/albums");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_pointer_edits_and_keyboard_commands_are_undoable(cx: &mut TestAppContext) {
    use crate::album::layout::Span;
    use crate::catalog::Catalog;
    use gpui_pre::{AppContext, Bounds, Pixels, Point, WindowBounds, WindowOptions, size};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::sample();
    let id = catalog.create_album("Album pointer test", None, &[0, 1]);
    catalog.add_to_collection(&id, &[2, 3]);
    let square = catalog.photo_mut(0);
    square.exif.dimensions = "1200 × 1200".into();
    square.settings = Default::default();
    cx.update(crate::init);
    let window = cx.update(|cx| cx.open_window(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.0), px(0.0)), size(px(1440.0), px(900.0))))),
        ..Default::default()
    }, |window, cx| cx.new(|cx| Laika::with_test_catalog(catalog, dir.path().join("catalog.sqlite"), window, cx)))).unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    cx.update(|window, cx| app.update(cx, |app, cx| {
        app.set_module(Module::Album, cx);
        window.focus(&app.focus, cx);
    }));
    settle(cx);
    let bounds = |what, cx: &mut VisualTestContext| cx.debug_bounds(what).unwrap_or_else(|| panic!("no element {what}"));
    let click = |what, cx: &mut VisualTestContext| {
        let at = bounds(what, cx).center();
        cx.simulate_click(at, Modifiers::default());
        settle(cx);
    };
    let drag_to = |from: Point<Pixels>, to: Point<Pixels>, mods: Modifiers, cx: &mut VisualTestContext| {
        cx.simulate_mouse_down(from, MouseButton::Left, mods);
        for step in 1..=5 {
            let t = step as f32 / 5.0;
            let at = from + (to - from) * t;
            cx.simulate_mouse_move(at, Some(MouseButton::Left), mods);
            settle(cx);
        }
    };
    let order = |cx: &VisualTestContext| app.read_with(cx, |app, _| {
        app.catalog.albums.get(&id).unwrap().items(&app.catalog).iter().map(|item| item.photo).collect::<Vec<_>>()
    });
    let span = |photo, cx: &VisualTestContext| app.read_with(cx, |app, _| {
        let album = app.catalog.albums.get(&id).unwrap();
        album.span_for(album.cell(photo).unwrap())
    });
    let undo = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("secondary-z");
        settle(cx);
    };

    click("album-tray-Unplaced", cx);
    cx.simulate_keystrokes("secondary-a");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.selected_photos()), [2, 3]);
    let source = bounds("filmstrip-2", cx).center();
    let target = bounds("album-card-0", cx);
    let at = point(target.left() + px(25.0), target.center().y);
    drag_to(source, at, Modifiers::default(), cx);
    assert!(app.read_with(cx, |app, _| app.album_gesture_active()));
    assert_eq!(order(cx), [0, 1], "hover previews the drop without editing");
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    settle(cx);
    assert_eq!(order(cx), [2, 3, 0, 1]);
    assert_eq!(span(2, cx), Span::ONE);
    assert_eq!(span(3, cx), Span::ONE);

    click("album-tray-All", cx);
    cx.simulate_keystrokes("secondary-d");
    settle(cx);
    click("album-panel-photo", cx);
    click("album-card-2", cx);
    assert!(app.read_with(cx, |app, _| app.album_workspace.photo_open()));
    let from = bounds("album-resize-2-se", cx).center();
    let pitch = bounds("album-card-3", cx).left() - bounds("album-card-2", cx).left();
    let at = point(from.x + pitch, from.y);
    drag_to(from, at, Modifiers::default(), cx);
    assert!(cx.debug_bounds("album-size-badge").is_some());
    assert_eq!(span(2, cx), Span::ONE, "resize preview keeps the stored span until release");
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    settle(cx);
    assert_eq!(span(2, cx), Span::new(2, 1));

    let source = bounds("album-card-2", cx).center();
    let target = bounds("album-card-1", cx);
    let at = point(target.right() - px(25.0), target.center().y);
    drag_to(source, at, Modifiers::default(), cx);
    assert_eq!(order(cx), [2, 3, 0, 1]);
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    settle(cx);
    assert_eq!(order(cx), [3, 0, 1, 2]);
    assert_eq!(span(2, cx), Span::new(2, 1), "moving keeps the span");

    undo(cx);
    assert_eq!(order(cx), [2, 3, 0, 1]);
    assert_eq!(span(2, cx), Span::new(2, 1));
    undo(cx);
    assert_eq!(span(2, cx), Span::ONE);
    undo(cx);
    assert_eq!(order(cx), [0, 1], "one undo restores the whole dropped batch");

    click("album-card-0", cx);
    let from = bounds("album-resize-0-se", cx).center();
    let pitch = bounds("album-card-1", cx).left() - bounds("album-card-0", cx).left();
    let at = point(from.x + pitch, from.y);
    let shift = Modifiers { shift: true, ..Default::default() };
    drag_to(from, at, shift, cx);
    assert!(cx.debug_bounds("album-size-badge").is_some());
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(at, MouseButton::Left, shift);
    settle(cx);
    assert_eq!(span(0, cx), Span::ONE, "Escape cancels an active resize");
    drag_to(from, at, shift, cx);
    cx.simulate_mouse_up(at, MouseButton::Left, shift);
    settle(cx);
    assert_eq!(span(0, cx), Span::new(2, 2), "Shift keeps the square photo square");
    undo(cx);

    cx.simulate_keystrokes("right alt-right");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.selected), 1);
    assert_eq!(span(1, cx), Span::new(2, 1));
    cx.simulate_keystrokes("backspace");
    settle(cx);
    assert_eq!(order(cx), [0]);
    assert!(app.read_with(cx, |app, _| app.catalog.albums.get(&id).unwrap().cell(1).is_some()));
    undo(cx);
    assert_eq!(order(cx), [0, 1]);
    cx.dispatch_action(crate::shortcuts::RemoveFromAlbum);
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.catalog.contains(1) && app.catalog.albums.get(&id).unwrap().cell(1).is_none()));
    undo(cx);
    assert_eq!(order(cx), [0, 1]);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_photo_inspector_batches_edits_and_saves_them(cx: &mut TestAppContext) {
    use crate::album::{Fit, layout::Span};
    use crate::catalog::Catalog;
    use crate::db::Db;
    use gpui_pre::{
        AppContext, Bounds, InputEvent, MouseDownEvent, MouseUpEvent, WindowBounds, WindowOptions,
        size,
    };
    use std::sync::{Arc, Mutex};

    let _catalog_window = CATALOG_WINDOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.sqlite");
    let mut catalog = Catalog::sample();
    let id = catalog.create_album("Album inspector test", None, &[0, 1]);
    catalog.photo_mut(0).caption = "Catalog caption".into();
    catalog.photo_mut(1).caption.clear();
    catalog.photo_mut(1).title = "Catalog title".into();
    for id in [0, 1] {
        let photo = catalog.photo_mut(id);
        photo.exif.dimensions = "1200 × 1200".into();
        photo.settings = Default::default();
        photo.file_size = Some(1050);
    }
    let mut db = Db::open(&path).unwrap();
    db.save_all(&catalog).unwrap();
    cx.update(crate::init);
    let window = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(1440.), px(1100.)),
                    ))),
                    ..Default::default()
                },
                |window, cx| {
                    cx.new(|cx| {
                        let mut app = Laika::with_test_catalog(catalog, path.clone(), window, cx);
                        app.db = Some(Arc::new(Mutex::new(db)));
                        app.set_module(Module::Album, cx);
                        app
                    })
                },
            )
        })
        .unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    settle(cx);
    let bounds = |selector, cx: &mut VisualTestContext| {
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"))
    };
    let click = |selector, cx: &mut VisualTestContext| {
        let at = bounds(selector, cx).center();
        cx.simulate_click(at, Modifiers::default());
        settle(cx);
    };
    let cells = |cx: &VisualTestContext| {
        app.read_with(cx, |app, _| app.active_album().unwrap().cells.clone())
    };
    let undo = |cx: &mut VisualTestContext| {
        app.update(cx, |app, cx| app.undo(cx));
        settle(cx);
    };
    let redo = |cx: &mut VisualTestContext| {
        app.update(cx, |app, cx| app.redo(cx));
        settle(cx);
    };
    let catalog_captions = |cx: &VisualTestContext| {
        app.read_with(cx, |app, _| {
            [0, 1].map(|id| app.catalog.photo(id).caption.clone())
        })
    };

    assert!(
        cells(cx)
            .iter()
            .all(|cell| cell.alt.is_empty() && cell.open_full)
    );
    click("album-card-0", cx);
    let initial_width = bounds("album-card-0", cx).size.width;
    cx.simulate_keystrokes("secondary-a");
    settle(cx);
    assert!(cx.debug_bounds("album-caption-mixed").is_some());

    let span = bounds("album-span-options", cx);
    cx.simulate_click(
        point(span.left() + px(16.), span.center().y),
        Modifiers::default(),
    );
    cx.simulate_keystrokes("right");
    settle(cx);
    assert!(cells(cx).iter().all(|cell| cell.span == Some(Span::new(2, 1))));
    assert!(bounds("album-card-0", cx).size.width > initial_width);
    undo(cx);
    assert!(cells(cx).iter().all(|cell| cell.span.is_none()));
    redo(cx);

    let fit = bounds("album-fit-options", cx);
    cx.simulate_click(
        point(fit.right() - px(12.), fit.center().y),
        Modifiers::default(),
    );
    settle(cx);
    assert!(cells(cx).iter().all(|cell| cell.fit == Fit::Fit));
    undo(cx);
    assert!(cells(cx).iter().all(|cell| cell.fit == Fit::Fill));
    redo(cx);
    click("album-photo-open-full", cx);
    assert!(cells(cx).iter().all(|cell| !cell.open_full));
    undo(cx);
    assert!(cells(cx).iter().all(|cell| cell.open_full));
    redo(cx);

    click("text-area", cx);
    cx.simulate_input("Album");
    settle(cx);
    cx.simulate_keystrokes("enter");
    cx.simulate_input("caption");
    settle(cx);
    assert!(
        cells(cx)
            .iter()
            .all(|cell| cell.caption.as_deref() == Some("Album\ncaption"))
    );
    assert_eq!(catalog_captions(cx), ["Catalog caption", ""]);
    assert!(cx.debug_bounds("album-caption-mixed").is_none());
    click("text-field", cx);
    cx.simulate_input("Temporary");
    settle(cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a backspace"
    } else {
        "ctrl-a backspace"
    });
    settle(cx);
    assert!(cells(cx).iter().all(|cell| cell.alt.is_empty()));
    cx.simulate_input("Blue hour");
    settle(cx);
    cx.simulate_input(" at sea");
    settle(cx);
    assert!(cells(cx).iter().all(|cell| cell.alt == "Blue hour at sea"));
    undo(cx);
    assert!(cells(cx).iter().all(|cell| cell.alt.is_empty()));
    undo(cx);
    assert!(cells(cx).iter().all(|cell| cell.caption.is_none()));
    assert!(cx.debug_bounds("album-caption-mixed").is_some());
    redo(cx);
    redo(cx);

    click("album-caption-options", cx);
    assert!(app.read_with(cx, |app, _| app.context_menu.is_some()));
    choose(0, 0, cx);
    assert_eq!(catalog_captions(cx), ["Album\ncaption", "Album\ncaption"]);
    undo(cx);
    assert_eq!(catalog_captions(cx), ["Catalog caption", ""]);
    assert!(
        cells(cx)
            .iter()
            .all(|cell| cell.caption.as_deref() == Some("Album\ncaption"))
    );

    let crop = bounds("album-focal-preview", cx);
    let target = point(crop.right() - px(2.), crop.top() - px(10.));
    cx.simulate_mouse_down(crop.center(), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(target, Some(MouseButton::Left), Modifiers::default());
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.album_gesture_active()));
    assert!(cells(cx).iter().all(|cell| cell.focal == (0.5, 0.5)));
    assert_eq!(
        app.read_with(cx, |app, _| app.album_focal(&id, 1, (0.5, 0.5))),
        (1., 0.)
    );
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
    settle(cx);
    assert!(cells(cx).iter().all(|cell| cell.focal == (0.5, 0.5)));

    cx.simulate_mouse_down(crop.center(), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(target, Some(MouseButton::Left), Modifiers::default());
    cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
    settle(cx);
    assert!(cells(cx).iter().all(|cell| cell.focal == (1., 0.)));
    undo(cx);
    assert!(cells(cx).iter().all(|cell| cell.focal == (0.5, 0.5)));
    redo(cx);
    click("album-focal-reset", cx);
    assert!(cells(cx).iter().all(|cell| cell.focal == (0.5, 0.5)));
    undo(cx);

    let image = bounds("album-photo-0", cx);
    let position = point(image.center().x, image.top() + image.size.height * 0.75);
    cx.update(|window, cx| {
        window.dispatch_event(
            MouseDownEvent {
                button: MouseButton::Left,
                position,
                click_count: 2,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        window.dispatch_event(
            MouseUpEvent {
                button: MouseButton::Left,
                position,
                click_count: 2,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
    });
    settle(cx);
    let focal = cells(cx)[0].focal;
    assert!(
        (focal.0 - 0.5).abs() < 0.02 && (focal.1 - 0.75).abs() < 0.02,
        "{focal:?}"
    );
    assert_eq!(cells(cx)[1].focal, (1., 0.));
    undo(cx);
    assert!(cells(cx).iter().all(|cell| cell.focal == (1., 0.)));
    redo(cx);

    let saved = cells(cx);
    settle(cx);
    app.update(cx, |app, _| {
        app.flush_blocking().unwrap();
        app.db = None;
    });
    cx.update(|window, _| window.remove_window());
    drop(app);
    drop(visual);
    let loaded = Db::open(&path).unwrap().load().unwrap().unwrap();
    assert_eq!(loaded.albums.get(&id).unwrap().cells, saved);
    assert_eq!(loaded.photo(0).caption, "Catalog caption");
    assert_eq!(loaded.photo(1).title, "Catalog title");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_keyboard_layout_places_moves_resizes_and_adjusts_focal_point(cx: &mut TestAppContext) {
    use crate::catalog::Catalog;
    use gpui_pre::{
        AppContext, Bounds, KeyUpEvent, Keystroke, PlatformInput, WindowBounds, WindowOptions, size,
    };

    let _catalog_window = CATALOG_WINDOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::sample();
    let id = catalog.create_album("Keyboard layout", None, &[0, 1, 2]);
    catalog.albums.get_mut(&id).unwrap().unplace(2);
    cx.update(crate::init);
    let window = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.0), px(0.0)),
                        size(px(1440.0), px(1000.0)),
                    ))),
                    ..Default::default()
                },
                |window, cx| {
                    cx.new(|cx| {
                        let mut app = Laika::with_test_catalog(
                            catalog,
                            dir.path().join("catalog.sqlite"),
                            window,
                            cx,
                        );
                        app.set_module(Module::Album, cx);
                        window.focus(&app.focus, cx);
                        app
                    })
                },
            )
        })
        .unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    settle(cx);

    let order = |cx: &VisualTestContext| {
        app.read_with(cx, |app, _| {
            app.active_album()
                .unwrap()
                .cells
                .iter()
                .filter(|cell| cell.placed)
                .map(|cell| cell.photo)
                .collect::<Vec<_>>()
        })
    };
    let key = |keys, cx: &mut VisualTestContext| {
        cx.simulate_keystrokes(keys);
        settle(cx);
    };
    let tab_to = |context, cx: &mut VisualTestContext| {
        for _ in 0..80 {
            key("ctrl-tab", cx);
            if cx.update(|window, _| {
                window
                    .context_stack()
                    .iter()
                    .any(|entry| entry.contains(context))
            }) {
                return;
            }
        }
        panic!("Ctrl+Tab did not reach {context}");
    };

    key("secondary-a shift-enter", cx);
    assert_eq!(order(cx), [0, 1, 2]);
    assert_eq!(app.read_with(cx, |app, _| app.selected), 2);
    key("alt-shift-left", cx);
    assert_eq!(order(cx), [0, 2, 1]);
    key("alt-shift-right", cx);
    assert_eq!(order(cx), [0, 1, 2]);
    key("secondary-z", cx);
    assert_eq!(order(cx), [0, 2, 1]);
    key("backspace shift-enter", cx);
    assert_eq!(order(cx), [0, 1, 2]);

    let span = |cx: &VisualTestContext| {
        app.read_with(cx, |app, _| {
            let album = app.active_album().unwrap();
            album.span_for(album.cell(2).unwrap())
        })
    };
    let original = span(cx);
    key("alt-down", cx);
    assert_eq!(span(cx).rows, original.rows + 1);

    tab_to("AlbumFocalPoint", cx);
    key("left down", cx);
    assert_eq!(app.read_with(cx, |app, _| app.selected), 2);
    assert_eq!(
        app.read_with(cx, |app, _| app
            .active_album()
            .unwrap()
            .cell(2)
            .unwrap()
            .focal),
        (0.45, 0.55)
    );
    key("ctrl-shift-tab", cx);
    assert!(!cx.update(|window, _| {
        window
            .context_stack()
            .iter()
            .any(|entry| entry.contains("AlbumFocalPoint"))
    }));
    tab_to("AlbumFocalPoint", cx);
    tab_to("TextField", cx);
    key("b l u e", cx);
    assert_eq!(
        app.read_with(cx, |app, _| app
            .active_album()
            .unwrap()
            .cell(2)
            .unwrap()
            .alt
            .clone()),
        "blue"
    );
    tab_to("Switch", cx);
    key("space", cx);
    assert!(app.read_with(cx, |app, _| {
        app.active_album().unwrap().cell(2).unwrap().decorative
    }));
    tab_to("AlbumLayoutCards", cx);
    key("ctrl-tab enter", cx);
    cx.update(|window, cx| {
        window.dispatch_event(
            PlatformInput::KeyUp(KeyUpEvent {
                keystroke: Keystroke::parse("enter").unwrap(),
            }),
            cx,
        );
    });
    settle(cx);
    assert_eq!(
        app.read_with(cx, |app, _| app.active_album().unwrap().template.clone()),
        "square-grid"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_export_toolbar_remembers_the_parent_and_replaces_the_previous_output(
    cx: &mut TestAppContext,
) {
    use crate::catalog::{Catalog, Origin};
    use gpui_pre::{AppContext, Bounds, WindowBounds, WindowOptions, size};

    let _catalog_window = CATALOG_WINDOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.png");
    image::RgbImage::from_pixel(48, 32, image::Rgb([40, 80, 120]))
        .save(&source)
        .unwrap();
    let mut catalog = Catalog::sample();
    let photo = catalog.photo_mut(0);
    photo.origin = Origin::File { path: source };
    photo.settings = Default::default();
    let id = catalog.create_album("Test album", None, &[0]);
    cx.update(crate::init);
    let window = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(1440.), px(900.)),
                    ))),
                    ..Default::default()
                },
                |window, cx| {
                    cx.new(|cx| {
                        let mut app = Laika::with_test_catalog(
                            catalog,
                            dir.path().join("catalog.sqlite"),
                            window,
                            cx,
                        );
                        app.set_module(Module::Album, cx);
                        app
                    })
                },
            )
        })
        .unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    settle(cx);

    let click_export = |cx: &mut VisualTestContext| {
        let at = cx.debug_bounds("album-export").unwrap().center();
        cx.simulate_click(at, Modifiers::default());
        settle(cx);
    };
    let wait_for_export = |cx: &mut VisualTestContext| {
        for _ in 0..200 {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(200));
            cx.run_until_parked();
            if app.read_with(cx, |app, _| !app.active_album().unwrap().changed) {
                break;
            }
        }
        assert!(!app.read_with(cx, |app, _| app.active_album().unwrap().changed));
        settle(cx);
    };

    cx.simulate_keystrokes("secondary-shift-enter");
    settle(cx);
    assert_eq!(cx.pending_prompt().unwrap().0, "1 photo has no alt text.");
    cx.simulate_prompt_answer("Review");
    settle(cx);
    assert!(!cx.did_prompt_for_paths());
    assert_eq!(app.read_with(cx, |app, _| app.album_workspace.filter), crate::album::module::TrayFilter::MissingAlt);
    assert_eq!(app.read_with(cx, |app, _| app.album_tray_order()).as_ref(), &[0]);

    click_export(cx);
    cx.simulate_prompt_answer("Export Anyway");
    settle(cx);
    assert!(cx.did_prompt_for_paths());
    let parent = dir.path().join("exports");
    std::fs::create_dir(&parent).unwrap();
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files && !options.multiple);
        Some(vec![parent.clone()])
    });
    wait_for_export(cx);
    let folder = parent.canonicalize().unwrap().join("test-album");
    let index = folder.join("index.html");
    assert!(
        std::fs::read_to_string(&index)
            .unwrap()
            .contains("<h1>Test album</h1>")
    );
    assert_eq!(
        app.read_with(cx, |app, _| {
            app.active_album()
                .unwrap()
                .exported
                .as_ref()
                .unwrap()
                .folder
                .clone()
        }),
        folder
    );

    app.update(cx, |app, cx| {
        let album = app.catalog.albums.get_mut(&id).unwrap();
        album.page.title = "Updated title".into();
        album.cells[0].alt = "A blue study".into();
        album.changed = true;
        cx.notify();
    });
    settle(cx);
    click_export(cx);
    assert!(
        cx.pending_prompt()
            .unwrap()
            .1
            .contains(&parent.to_string_lossy().to_string())
    );
    cx.simulate_prompt_answer("Export Here");
    wait_for_export(cx);
    assert!(
        std::fs::read_to_string(&index)
            .unwrap()
            .contains("<h1>Updated title</h1>")
    );
    app.update(cx, |app, cx| {
        let album = app.catalog.albums.get_mut(&id).unwrap();
        album.cells[0].caption = Some("Updated caption".into());
        album.cells[0].decorative = true;
        album.changed = true;
        cx.notify();
    });
    settle(cx);
    let at = cx.debug_bounds("album-reexport").unwrap().center();
    cx.simulate_click(at, Modifiers::default());
    settle(cx);
    assert!(cx.pending_prompt().is_none());
    assert!(!cx.did_prompt_for_paths());
    wait_for_export(cx);
    assert!(std::fs::read_to_string(&index).unwrap().contains("Updated caption"));
    assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 1);
    let report = app.read_with(cx, |app, _| {
        let id = app.activity.latest_completed("Re-export Album").unwrap();
        let summary = app.activity.summary(id).unwrap();
        assert!(summary.contains("1 file written"));
        assert!(summary.contains("0 from smart previews"));
        assert!(summary.contains("0 skipped"));
        id
    });
    let standalone = parent.join("standalone.html");
    let at = cx.debug_bounds("album-export-single-html").unwrap().center();
    cx.simulate_click(at, Modifiers::default());
    settle(cx);
    cx.simulate_new_path_selection(|directory| {
        assert_eq!(directory, parent.canonicalize().unwrap());
        Some(standalone.clone())
    });
    for _ in 0..200 {
        cx.executor().advance_clock(std::time::Duration::from_millis(200));
        cx.run_until_parked();
        if app.read_with(cx, |app, _| app.activity.latest_completed("Export Single HTML File").is_some()) {
            break;
        }
    }
    assert!(std::fs::read_to_string(standalone).unwrap().contains("src=\"data:image/jpeg;base64,"));
    assert_eq!(app.read_with(cx, |app, _| app.active_album().unwrap().exported.as_ref().unwrap().folder.clone()), folder);
    app.update(cx, |app, cx| app.open_activity(cx));
    settle(cx);
    assert!(cx.debug_bounds(name(format!("activity-output-{report}"))).is_some());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn album_output_applies_a_preset_and_records_it_in_the_catalog(cx: &mut TestAppContext) {
    use crate::catalog::{Catalog, Origin};
    use gpui_pre::{AppContext, Bounds, WindowBounds, WindowOptions, size};

    let _catalog_window = CATALOG_WINDOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::sample();
    let source = dir.path().join("estimate.png");
    image::RgbImage::from_pixel(96, 64, image::Rgb([40, 80, 120])).save(&source).unwrap();
    let photo = catalog.photo_mut(0);
    photo.origin = Origin::File { path: source };
    photo.settings = Default::default();
    let id = catalog.create_album("Encoding test", None, &[0]);
    let other = catalog.create_album("Different album", None, &[0, 1]);
    cx.update(crate::init);
    let window = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(1440.), px(1000.)),
                    ))),
                    ..Default::default()
                },
                |window, cx| {
                    cx.new(|cx| {
                        let mut app = Laika::with_test_catalog(
                            catalog,
                            dir.path().join("catalog.sqlite"),
                            window,
                            cx,
                        );
                        app.remember_album(&id);
                        app.set_module(Module::Album, cx);
                        app
                    })
                },
            )
        })
        .unwrap();
    let app = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    let cx = &mut visual;
    settle(cx);
    let click = |key, cx: &mut VisualTestContext| {
        let click = cx
            .debug_bounds(key)
            .unwrap_or_else(|| panic!("missing {key}"))
            .center();
        cx.simulate_click(click, Modifiers::default());
        settle(cx);
    };
    click("album-panel-photo", cx);
    click("album-panel-output", cx);
    assert!(cx.debug_bounds("album-output-estimate").is_some());
    let wait_for_estimate = |cx: &mut VisualTestContext| {
        for _ in 0..200 {
            cx.executor().advance_clock(std::time::Duration::from_millis(200));
            cx.run_until_parked();
            if let Some(bytes) = app.read_with(cx, |app, cx| app.album_estimated_bytes(cx)) {
                return bytes;
            }
        }
        panic!("expected a size estimate");
    };
    let balanced = wait_for_estimate(cx);
    click("album-encoding-presets", cx);
    choose(0, 1, cx);
    assert!(wait_for_estimate(cx) < balanced);
    app.read_with(cx, |app, _| {
        let output = app.catalog.albums.get(&id).unwrap().output.to_json();
        assert_eq!(output["formats"], "webp");
        assert_eq!(output["webp_quality"], 75);
        assert_eq!(output["edge"], "1600");
        assert_eq!(output["embed_fonts"], false);
        assert_eq!(
            app.catalog.albums.get(&other).unwrap().output.to_json()["formats"],
            "modern"
        );
    });
    app.update(cx, |app, cx| app.undo(cx));
    settle(cx);
    assert_eq!(
        app.read_with(cx, |app, _| {
            app.active_album().unwrap().output.to_json()["formats"].clone()
        }),
        "modern"
    );
    assert!(
        cx.debug_bounds("album-output-space").is_none(),
        "AVIF is always sRGB"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn map_places_a_batch(cx: &mut TestAppContext) {
    use crate::app::LibraryView;
    use crate::catalog::{Catalog, Origin, Source};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let (app, cx) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(Catalog::sample(), dir.path().join("catalog.sqlite"), window, cx)
    });
    settle(cx);
    let ids = cx.update(|window, cx| app.update(cx, |app, cx| {
        let first = app.catalog.next_id();
        let template = app.catalog.photos().iter().find(|photo| matches!(photo.origin, Origin::Sample(_))).unwrap().clone();
        let ids: Vec<_> = (first..first + 200).collect();
        app.catalog.add_photos(ids.iter().map(|&id| {
            let mut photo = template.clone();
            photo.id = id;
            photo.name = format!("Map placement {id}.jpg");
            photo.location_edit = None;
            photo.exif.location = None;
            photo.copy_of = None;
            photo
        }));
        app.dirty.extend(&ids);
        let collection = app.catalog.create_collection("Map placement batch", None, false, None);
        app.catalog.add_to_collection(&collection, &ids);
        app.set_module(Module::Library, cx);
        app.set_filter(Default::default(), cx);
        app.set_source(Source::Collection(collection), cx);
        app.set_library_view(LibraryView::Map, cx);
        app.show_map_filmstrip(window, cx);
        app.select(ids[0], cx);
        app.select_all(cx);
        ids
    }));
    settle(cx);
    let strip = cx.debug_bounds("filmstrip").expect("Map keeps the filmstrip");
    let from = cx.debug_bounds(name(format!("filmstrip-{}", ids[0])))
        .map(|tile| tile.center()).unwrap_or_else(|| point(strip.left() + px(60.0), strip.center().y));
    let to = cx.debug_bounds("map-viewport").expect("Map viewport").center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    for i in 1..=5 {
        let fraction = i as f32 / 5.0;
        let at = point(from.x + (to.x - from.x) * fraction, from.y + (to.y - from.y) * fraction);
        cx.simulate_mouse_move(at, Some(MouseButton::Left), Modifiers::default());
        settle(cx);
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| ids.iter().filter(|&&id| app.catalog.photo(id).gps().is_some()).count()), 200);
    app.update(cx, |app, cx| app.undo(cx));
    settle(cx);
    assert!(app.read_with(cx, |app, _| ids.iter().all(|&id| app.catalog.photo(id).gps().is_none())));
    app.update(cx, |app, cx| app.redo(cx));
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| ids.iter().filter(|&&id| app.catalog.photo(id).gps().is_some()).count()), 200);
    app.update(cx, |app, cx| app.select(ids[100], cx));
    settle(cx);
    let pin = app.read_with(cx, |app, _| app.selected_map_pin(ids[100])).expect("selected photo's cluster is highlighted");
    cx.simulate_click(pin, Modifiers::default());
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.selection.len()), ids.len());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_general_switches_language_live_and_restores_warnings(cx: &mut TestAppContext) {
    use crate::{catalog::Catalog, region::UiLanguage, settings::{DEVELOP_HINTS, UI_LANGUAGE}};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(Catalog::sample(), dir.path().join("Studio.sqlite"), window, cx)
    });
    app.update(main, |app, cx| {
        app.set_module(Module::Develop, cx);
        app.change_preferences(cx, |prefs| {
            prefs.set(&UI_LANGUAGE, UiLanguage::Us);
            prefs.set(&DEVELOP_HINTS, 3);
        });
        app.open_preferences(cx);
    });
    settle(main);
    assert!(main.debug_bounds("mixer-heading-Color mixer").is_some());
    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    let click = |selector, cx: &mut VisualTestContext| {
        settle(cx);
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    click("settings-search", &mut settings);
    settings.simulate_input("language");
    click("settings-choice-Language", &mut settings);
    click("mkit-select-option-1", &mut settings);
    assert_eq!(app.read_with(&settings, |app, _| app.prefs.value(&UI_LANGUAGE)), UiLanguage::Uk);
    settle(main);
    assert!(main.debug_bounds("mixer-heading-Colour mixer").is_some());

    click("settings-search", &mut settings);
    settings.simulate_keystrokes("secondary-a");
    settings.simulate_input("reset all warnings");
    settle(&mut settings);
    assert!(settings.debug_bounds("settings-notice-1-hidden").is_some());
    assert!(settings.debug_bounds("settings-notice-2-hidden").is_some());
    click("settings-reset-all-warnings", &mut settings);
    assert!(settings.debug_bounds("settings-notice-1-shown").is_some());
    assert!(settings.debug_bounds("settings-notice-2-shown").is_some());
    assert_eq!(app.read_with(&settings, |app, _| app.prefs.value(&DEVELOP_HINTS)), 0);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_general_region_updates_timeline_and_export_preview(cx: &mut TestAppContext) {
    use crate::{
        app::LibraryView, capture_time::CaptureTime, catalog::Catalog, region::DateOrder,
        settings::DATE_ORDER, workspace::Edge,
    };
    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut photo = Catalog::sample().photos()[0].clone();
    photo.name = "April.jpg".into();
    photo.set_capture_time(CaptureTime::parse_metadata("2026-04-17T18:04:00+14:00"));
    let catalog = Catalog::new("Studio", vec![photo], Vec::new(), 1);
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(catalog, dir.path().join("Studio.sqlite"), window, cx)
    });
    app.update(main, |app, cx| {
        app.change_preferences(cx, |prefs| prefs.set(&DATE_ORDER, DateOrder::MonthDayYear));
        app.set_library_view(LibraryView::Timeline, cx);
        app.open_preferences(cx);
    });
    settle(main);
    assert!(main.debug_bounds("timeline-heading-label-Apr 17, 2026").is_some());
    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    let click = |selector, cx: &mut VisualTestContext| {
        settle(cx);
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    click("settings-search", &mut settings);
    settings.simulate_input("date order");
    click("settings-choice-DateOrder", &mut settings);
    click("mkit-select-option-2", &mut settings);
    settings.simulate_keystrokes("secondary-w");
    drop(settings);
    settle(main);
    assert!(main.debug_bounds("timeline-heading-label-17 Apr 2026").is_some());
    app.update(main, |app, cx| {
        assert_eq!(app.prefs.region().order, DateOrder::DayMonthYear);
        assert!(app.photo().capture_label(app.prefs.region()).starts_with("17 Apr 2026 ·"));
        app.set_library_view(LibraryView::Grid, cx);
    });
    main.update(|window, cx| {
        app.update(cx, |app, cx| {
            if !app.workspace.shown(Module::Library, Edge::Right) {
                app.toggle_workspace_edge(Edge::Right, window, cx);
            }
        })
    });
    settle(main);
    let captured = app.read_with(main, |app, _| app.photo().capture_label(app.prefs.region()));
    assert!(main.debug_bounds(name(format!("metadata-captured-{captured}"))).is_some());
    app.update(main, |app, cx| app.export(cx));
    click("export-filename-template", main);
    click("mkit-select-option-2", main);
    assert!(main.debug_bounds("export-example-17042026-April.jpg").is_some());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_general_startup_restores_review_views(cx: &mut TestAppContext) {
    use crate::{app::LibraryView, catalog::Catalog, startup::workspace_at_launch};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(Catalog::sample(), dir.path().join("Studio.sqlite"), window, cx)
    });
    app.update(main, |app, cx| {
        app.set_library_view(LibraryView::Compare, cx);
        app.compare_focus_other(cx);
        let pair = app.review.compare.unwrap();
        let state = workspace_at_launch(&app.prefs, Some(app.ui_state()));
        app.set_library_view(LibraryView::Grid, cx);
        app.apply_ui_state(state.as_ref(), cx);
        assert_eq!(app.library_view, LibraryView::Compare);
        assert_eq!(app.review.compare, Some(pair));
        assert_eq!(app.selected, pair.1);

        app.select_all(cx);
        app.set_library_view(LibraryView::Survey, cx);
        let photos = app.selected_photos();
        assert!(photos.len() > 2);
        let state = workspace_at_launch(&app.prefs, Some(app.ui_state()));
        app.set_library_view(LibraryView::Grid, cx);
        app.apply_ui_state(state.as_ref(), cx);
        assert_eq!(app.library_view, LibraryView::Survey);
        assert_eq!(app.selected_photos(), photos);
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_appearance_restores_grid_and_proof_surround_after_reopen(cx: &mut TestAppContext) {
    use crate::{
        app::LibraryView,
        appearance::{AccessMode, GridCells, InfoField, Surround},
        catalog::{Catalog, Flag, LABEL_COLORS},
        settings::*,
    };

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let catalog_path = dir.path().join("Studio.sqlite");
    let prefs_path = dir.path().join("preferences.json");
    let fixture = || {
        let mut catalog = Catalog::sample();
        let photo = catalog.photo_mut(0);
        photo.flag = Flag::Picked;
        photo.rating = 4;
        photo.label = LABEL_COLORS[0].0.into();
        photo.settings.set(Param::Exposure, 0.5);
        catalog.stacks.stack_edit(0, 1);
        catalog
    };
    Prefs::modify(&prefs_path, |prefs| {
        prefs.set(&GRID_DIMENSIONS, true);
        prefs.set(&GRID_EDITED, true);
        prefs.set(&GRID_KEYWORDS, true);
    }).unwrap();

    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_preference_file(fixture(), catalog_path.clone(), prefs_path.clone(), window, cx)
    });
    app.update(main, |app, cx| {
        app.set_library_view(LibraryView::Grid, cx);
        app.open_preferences(cx);
    });
    settle(main);
    for badge in ["grid-rating-0", "grid-label-0", "grid-flag-0", "stack-badge-0", "grid-edited-0", "grid-keywords-0"] {
        assert!(main.debug_bounds(badge).is_some(), "fixture would not show {badge}");
    }

    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    let click = |selector, cx: &mut VisualTestContext| {
        settle(cx);
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    let search = |query: &str, settings: &mut VisualTestContext| {
        click("settings-search", settings);
        settings.simulate_keystrokes("secondary-a");
        settings.simulate_input(query);
        settle(settings);
    };
    search("soft proofing surround", &mut settings);
    click("settings-choice-ProofSurround", &mut settings);
    click("mkit-select-option-4", &mut settings);
    let switches = [
        &GRID_NAME, &GRID_RATING, &GRID_LABEL, &GRID_FLAG, &GRID_DIMENSIONS,
        &GRID_STACK, &GRID_EDITED, &GRID_KEYWORDS, &GRID_STATUS,
        &FILMSTRIP_RATING, &FILMSTRIP_BADGES, &FILMSTRIP_STACK,
    ];
    for setting in switches {
        search(setting.definition.label, &mut settings);
        let selector = name(format!("settings-switch-{}", setting.definition.id));
        assert!(settings.debug_bounds(selector).is_some());
        click("mkit-switch", &mut settings);
        assert!(!app.read_with(&settings, |app, _| app.prefs.value(setting)));
    }
    search("UI scale", &mut settings);
    click("settings-number-appearance.ui_scale", &mut settings);
    settings.simulate_keystrokes("secondary-a");
    settings.simulate_input("112.75");
    settings.simulate_keystrokes("enter");
    settle(&mut settings);
    assert_eq!(app.read_with(&settings, |app, _| app.prefs.value(&UI_SCALE)), 112.75);

    app.update(&mut settings, |app, cx| {
        app.change_preferences(cx, |prefs| {
            prefs.set(&GRID_CELLS, GridCells::Expanded);
            prefs.set(&INFO_ONE, [InfoField::Lens, InfoField::None, InfoField::None]);
            prefs.set(&REDUCE_MOTION, AccessMode::On);
        });
    });
    settings.simulate_keystrokes("secondary-w");
    drop(settings);
    settle(main);
    main.update(|window, _| window.remove_window());

    let saved = Prefs::load(&prefs_path);
    assert_eq!(saved.value(&PROOF_SURROUND), Surround::White);
    assert_eq!(saved.value(&UI_SCALE), 112.75);
    for setting in switches {
        assert!(!saved.value(setting));
    }
    let (app, reopened) = cx.add_window_view(|window, cx| {
        Laika::with_test_preference_file(fixture(), catalog_path, prefs_path, window, cx)
    });
    app.update(reopened, |app, cx| app.set_library_view(LibraryView::Grid, cx));
    settle(reopened);
    assert!(reopened.update(|_, cx| cx.reduce_motion()));
    assert!(reopened.debug_bounds("grid-image-expanded-0").is_some());
    for badge in [
        "grid-rating-0", "grid-label-0", "grid-flag-0", "stack-badge-0",
        "grid-edited-0", "grid-keywords-0", "grid-dimensions-0", "grid-name-0",
        "filmstrip-rating-0", "filmstrip-flag-0", "filmstrip-stack-0",
    ] {
        assert!(reopened.debug_bounds(badge).is_none(), "reopen displayed {badge}");
    }

    app.update(reopened, |app, cx| {
        app.set_library_view(LibraryView::Loupe, cx);
        app.cycle_info(cx);
    });
    settle(reopened);
    assert!(reopened.debug_bounds("library-surround-dark").is_some());
    assert!(reopened.debug_bounds("loupe-info-line-24–70 mm ƒ/2.8").is_some());

    app.update(reopened, |app, cx| app.set_module(Module::Develop, cx));
    settle(reopened);
    assert!(reopened.debug_bounds("develop-surround-dark").is_some());
    app.update(reopened, |app, cx| app.toggle_soft_proofing(cx));
    settle(reopened);
    assert!(reopened.debug_bounds("proof-surround-white").is_some());
    assert_eq!(app.read_with(reopened, |app, _| app.loupe.paper.get()), Some(Surround::White.color().into()));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_library_never_advances_across_catalogs(cx: &mut TestAppContext) {
    use crate::{
        app::{LibraryView, Sort},
        catalog::{Catalog, Flag},
        db::Db,
        library_behavior::Advance,
        settings::*,
    };

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("First.laika");
    let next = dir.path().join("Next.laika");
    let prefs_path = dir.path().join("preferences.json");
    let sample = Catalog::sample();
    let (mut next_db, _) = Db::create(&next, "Next").unwrap();
    next_db.insert_photos(sample.photos()).unwrap();
    drop(next_db);

    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_preference_file(sample, first, prefs_path.clone(), window, cx)
    });
    app.update(main, |app, cx| {
        app.set_library_view(LibraryView::Grid, cx);
        app.open_preferences(cx);
    });
    settle(main);
    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    let click = |selector, cx: &mut VisualTestContext| {
        settle(cx);
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    click("settings-section-library", &mut settings);
    click("settings-search", &mut settings);
    settings.simulate_input("auto-advance");
    click("settings-choice-Advance", &mut settings);
    click("mkit-select-option-2", &mut settings);
    settings.simulate_keystrokes("secondary-w");
    drop(settings);
    settle(main);
    assert_eq!(Prefs::load(&prefs_path).value(&AUTO_ADVANCE), Advance::Never);

    let pick = |main: &mut VisualTestContext| {
        app.update(main, |app, cx| {
            assert!(app.visible_photos().len() > 1);
            app.set_module(Module::Library, cx);
            app.select(0, cx);
            app.set_flag(Flag::Unflagged, cx);
        });
        let focus = app.read_with(main, |app, _| app.focus.clone());
        main.update(|window, cx| window.focus(&focus, cx));
        settle(main);
        main.simulate_capslock_change(true);
        main.simulate_keystrokes("p");
        settle(main);
        assert_eq!(app.read_with(main, |app, _| (app.selected, app.photo().flag)), (0, Flag::Picked));
    };
    pick(main);

    app.update(main, |app, cx| {
        app.change_preferences(cx, |prefs| {
            prefs.set(&DEFAULT_SORT, Sort::Rating);
            prefs.set(&DEFAULT_LIBRARY_VIEW, LibraryView::Timeline);
            prefs.set(&DEFAULT_COLUMNS, 3);
        });
        app.columns = 8;
        app.open_catalog_at(next, false, cx);
        assert_eq!(app.catalog.name, "Next");
        assert_eq!((app.sort, app.library_view, app.columns), (Sort::Rating, LibraryView::Timeline, 3));
    });
    settle(main);
    pick(main);

    app.update(main, |app, cx| {
        app.change_preferences(cx, |prefs| prefs.set(&AUTO_ADVANCE, Advance::Always));
        app.set_library_view(LibraryView::Grid, cx);
        let id = app.visible_photos()[0];
        app.select(id, cx);
    });
    let expected = app.read_with(main, |app, _| app.visible_photos()[1]);
    main.simulate_capslock_change(false);
    main.simulate_keystrokes("x");
    settle(main);
    assert_eq!(app.read_with(main, |app, _| app.selected), expected);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_library_routes_open_ratings_and_batch_culling(cx: &mut TestAppContext) {
    use crate::{app::LibraryView, catalog::{Catalog, Flag}, library_behavior::{Advance, OpenPhoto}, settings::*};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::sample();
    catalog.stacks.stack_edit(0, 1);
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(catalog, dir.path().join("Studio.laika"), window, cx)
    });
    app.update(main, |app, cx| {
        app.change_preferences(cx, |prefs| {
            prefs.set(&RETURN_OPENS, OpenPhoto::Develop);
            prefs.set(&DOUBLE_CLICK_OPENS, OpenPhoto::Develop);
            prefs.set(&AUTO_ADVANCE, Advance::Never);
            prefs.set(&REPEAT_RATING_CLEARS, true);
        });
        app.change_catalog_preferences(cx, |prefs| prefs.set(&RATE_FLAG_STACK, true));
        app.set_library_view(LibraryView::Grid, cx);
    });
    let focus = app.read_with(main, |app, _| app.focus.clone());
    main.update(|window, cx| window.focus(&focus, cx));
    settle(main);
    main.simulate_keystrokes("enter");
    settle(main);
    assert_eq!(app.read_with(main, |app, _| app.module), Module::Develop);

    app.update(main, |app, cx| app.set_library_view(LibraryView::Grid, cx));
    settle(main);
    let position = main.debug_bounds("grid-cell-0").unwrap().center();
    main.simulate_event(gpui_pre::MouseDownEvent { position, button: MouseButton::Left, click_count: 2, ..Default::default() });
    main.simulate_event(gpui_pre::MouseUpEvent { position, button: MouseButton::Left, click_count: 2, ..Default::default() });
    settle(main);
    assert_eq!(app.read_with(main, |app, _| app.module), Module::Develop);

    main.simulate_keystrokes("5");
    settle(main);
    assert_eq!(app.read_with(main, |app, _| (app.catalog.photo(0).rating, app.catalog.photo(1).rating)), (5, 5));
    main.simulate_keystrokes("5 x");
    settle(main);
    assert_eq!(app.read_with(main, |app, _| (app.catalog.photo(0).rating, app.catalog.photo(1).rating)), (0, 0));
    assert_eq!(app.read_with(main, |app, _| app.catalog.photo(1).flag), Flag::Rejected);

    app.update(main, |app, cx| {
        app.set_library_view(LibraryView::Grid, cx);
        app.set_flag(Flag::Unflagged, cx);
        app.change_catalog_preferences(cx, |prefs| prefs.set(&RATE_FLAG_STACK, false));
        app.click_photo(1, Modifiers::secondary_key(), cx);
        app.set_library_view(LibraryView::Loupe, cx);
        assert_eq!(app.selection.len(), 2);
        app.set_flag(Flag::Picked, cx);
        assert_eq!(app.photo().flag, Flag::Picked);
        assert_eq!(app.catalog.photo(0).flag, Flag::Unflagged);
        app.change_preferences(cx, |prefs| prefs.set(&LOUPE_BATCH, true));
    });
    main.simulate_keystrokes("p");
    settle(main);
    assert_eq!(app.read_with(main, |app, _| app.catalog.photo(0).flag), Flag::Picked);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_library_delete_threshold_is_undoable_and_keeps_files(cx: &mut TestAppContext) {
    use crate::{
        app::LibraryView,
        catalog::{Catalog, Flag, Origin},
        library_behavior::DeleteConfirmation,
        settings::{DELETE_CONFIRMATION, DELETE_THRESHOLD},
    };

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("Original.jpg");
    image::save_buffer(&original, &[80; 12], 2, 2, image::ColorType::Rgb8).unwrap();
    let original_bytes = std::fs::read(&original).unwrap();
    let mut catalog = Catalog::sample();
    catalog.photo_mut(0).origin = Origin::File { path: original.clone() };
    for id in 0..catalog.photos().len() {
        catalog.photo_mut(id).flag = if id == 0 { Flag::Rejected } else { Flag::Unflagged };
    }
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(catalog, dir.path().join("Studio.laika"), window, cx)
    });
    app.update(main, |app, cx| {
        app.set_library_view(LibraryView::Grid, cx);
        app.delete_rejected(cx);
        assert!(app.reject_dialog.is_some());
        app.close_reject_dialog(cx);
        app.change_preferences(cx, |prefs| {
            prefs.set(&DELETE_CONFIRMATION, DeleteConfirmation::AboveThreshold);
            prefs.set(&DELETE_THRESHOLD, 1);
        });
        app.delete_rejected(cx);
        assert!(app.reject_dialog.is_none());
        assert!(!app.catalog.contains(0));
        app.undo(cx);
        assert!(app.catalog.contains(0));

        app.catalog.photo_mut(1).flag = Flag::Rejected;
        app.delete_rejected(cx);
        assert!(app.reject_dialog.is_some());
        assert!(app.catalog.contains(0) && app.catalog.contains(1));
        app.close_reject_dialog(cx);
    });
    assert_eq!(std::fs::read(original).unwrap(), original_bytes);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_library_saves_label_set_and_day_boundary_per_catalog(cx: &mut TestAppContext) {
    use crate::{
        catalog::Catalog, db::Db, library_behavior::{DayBoundary, bridge_label_names},
        settings::{LABEL_NAMES, TIMELINE_DAY_BOUNDARY},
    };

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("First.laika");
    let second = dir.path().join("Second.laika");
    let mut sample = Catalog::sample();
    sample.photo_mut(0).label = "Red".into();
    for path in [&first, &second] {
        let (mut db, _) = Db::create(path, "Studio").unwrap();
        db.insert_photos(sample.photos()).unwrap();
    }
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(sample, dir.path().join("Scratch.laika"), window, cx)
    });
    app.update(main, |app, cx| {
        app.open_catalog_at(first.clone(), false, cx);
        let old_workspace = serde_json::json!({
            "module": "library", "view": "timeline", "sort": "name", "columns": 8,
            "timeline_starts_at_four": true,
        });
        app.apply_ui_state(Some(&old_workspace), cx);
        assert_eq!(app.catalog.settings.override_value(&TIMELINE_DAY_BOUNDARY), Some(DayBoundary::Four));
        assert_eq!(app.columns, 8);
        app.change_catalog_preferences(cx, |prefs| prefs.set(&TIMELINE_DAY_BOUNDARY, DayBoundary::Midnight));
        assert!(!app.timeline_starts_at_four);
        app.open_preferences(cx);
    });
    settle(main);
    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    let click = |selector, settings: &mut VisualTestContext| {
        settle(settings);
        let bounds = settings.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        settings.simulate_click(bounds.center(), Modifiers::default());
        settle(settings);
    };
    let search = |query: &str, settings: &mut VisualTestContext| {
        click("settings-search", settings);
        settings.simulate_keystrokes("secondary-a");
        settings.simulate_input(query);
        settle(settings);
    };
    click("settings-section-this-catalog", &mut settings);
    search("bridge", &mut settings);
    click("settings-label-bridge", &mut settings);
    search("timeline day boundary", &mut settings);
    click("settings-choice-DayBoundary", &mut settings);
    click("mkit-select-option-1", &mut settings);
    settings.simulate_keystrokes("secondary-w");
    drop(settings);
    settle(main);

    app.update(main, |app, cx| {
        assert_eq!(app.catalog.settings.override_value(&LABEL_NAMES), Some(bridge_label_names()));
        assert_eq!(app.catalog.photo(0).label, "Select");
        assert!(app.timeline_starts_at_four);
        app.open_catalog_at(second, false, cx);
        assert_eq!(app.catalog.photo(0).label, "Red");
        assert!(!app.timeline_starts_at_four);
        app.open_catalog_at(first, false, cx);
        assert_eq!(app.catalog.photo(0).label, "Select");
        assert_eq!(app.catalog.settings.override_value(&TIMELINE_DAY_BOUNDARY), Some(DayBoundary::Four));
        assert!(app.timeline_starts_at_four);
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_develop_raw_import_reset_and_history(cx: &mut TestAppContext) {
    use crate::{
        develop_defaults::{CameraRule, DevelopDefaults, Recipe},
        settings::{AUTO_TONE_IMPORT, DEVELOP_DEFAULTS, HISTORY_LIMIT, Prefs},
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("camera-defaults.nef");
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/welcome-samples/Frozen-harbor.nef"),
        &path,
    ).unwrap();
    let info = crate::ingest::probe(&path).expect("Nikon RAW metadata");
    assert!(info.exif.camera.to_ascii_lowercase().contains("d70s"), "{:?}", info.exif.camera);
    let iso = info.exif.iso.strip_prefix("ISO ").unwrap().parse::<u32>().unwrap();
    let camera = info.exif.camera;
    let prefs_path = dir.path().join("prefs.json");
    let mut defaults = DevelopDefaults::default();
    defaults.global.profile = "portrait";
    defaults.insert(CameraRule::new(&camera, None).unwrap(), Recipe {
        profile: "vivid", ..Recipe::default()
    }).unwrap();
    defaults.insert(CameraRule::new(&camera, Some((iso, iso))).unwrap(), Recipe {
        profile: "neutral", sharpening: 70.0, luminance: 24.0, color: 31.0, ..Recipe::default()
    }).unwrap();
    Prefs::modify(&prefs_path, |prefs| {
        prefs.set(&DEVELOP_DEFAULTS, defaults.clone());
        prefs.set(&AUTO_TONE_IMPORT, true);
        prefs.set(&HISTORY_LIMIT, 2);
    }).unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_preference_file(crate::catalog::Catalog::sample(), dir.path().join("test.laika"), prefs_path.clone(), window, cx)
    });
    app.update(main, |app, cx| app.open_photo(path.clone(), cx));
    settle(main);
    app.update(main, |app, cx| {
        let photo = app.photo();
        let white = photo.as_shot;
        assert!(matches!(&photo.origin, crate::catalog::Origin::File { path: original } if original == &path));
        assert_eq!(photo.settings.profile, "neutral");
        assert_eq!(photo.settings.get(Param::SharpenAmount), 70.0);
        assert_eq!(photo.settings.get(Param::NoiseLuminance), 24.0);
        assert_eq!(photo.settings.get(Param::NoiseColor), 31.0);
        assert_eq!(photo.settings.get(Param::Vibrance), 12.0, "Auto Tone was applied by the import worker");
        assert_eq!((photo.history[0].label.as_str(), photo.history[0].value.as_str()), ("Default settings", "Auto Tone on import"));
        app.set_profile("landscape", cx);
        app.reset(cx);
        let photo = app.photo();
        assert_eq!(photo.settings, defaults.recipe(&camera, Some(iso)).apply(white));
        assert_eq!(photo.history.len(), 2);
        assert_eq!(photo.history[0].label, "Default settings");
        assert_eq!(photo.history[1].label, "Profile");
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn merge_hdr_command_writes_a_dng_and_stacks_its_sources(cx: &mut TestAppContext) {
    use crate::{catalog::{Catalog, Origin}, settings::MERGE_ALIGN};
    let dir = tempfile::tempdir().unwrap();
    let mut photos = Catalog::sample().photos()[..3].to_vec();
    for (i, photo) in photos.iter_mut().enumerate() {
        let name = format!("bracket-{i}.png");
        let path = dir.path().join(&name);
        let gain = [0.25f32, 1.0, 4.0][i];
        image::RgbImage::from_fn(42, 30, |x, _| {
            let light = if x < 20 { 0.08 } else { 2.1 };
            let v = crate::imaging::develop::encode_srgb((light * gain).min(1.0_f32));
            image::Rgb([(v * 255.0).round() as u8; 3])
        }).save(&path).unwrap();
        photo.name = name;
        photo.captured_at = i as i64;
        photo.origin = Origin::File { path };
        photo.exif.shutter = ["1/400 s", "1/100 s", "1/25 s"][i].into();
        photo.exif.aperture = "ƒ/8".into();
        photo.exif.iso = "ISO 100".into();
    }
    let ids: Vec<_> = photos.iter().map(|photo| photo.id).collect();
    let catalog = Catalog::new("HDR", photos, Vec::new(), 1);
    let path = dir.path().join("merge.laika");
    let mut db = crate::db::Db::open(&path).unwrap();
    db.save_all(&catalog).unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, path, window, cx);
        app.db = Some(std::sync::Arc::new(std::sync::Mutex::new(db)));
        app.prefs.set(&MERGE_ALIGN, false);
        app
    });
    app.update(main, |app, cx| {
        app.set_module(Module::Library, cx);
        app.set_library_view(crate::app::LibraryView::Grid, cx);
        app.select_all(cx);
    });
    settle(main);
    main.update(|window, cx| {
        window.focus(&app.read(cx).focus.clone(), cx);
        window.dispatch_action(Box::new(crate::shortcuts::MergeHdr), cx);
    });
    for _ in 0..20 {
        settle(main);
        if app.read_with(main, |app, _| app.activity.latest_completed("Merge").is_some()) {
            break;
        }
    }
    app.update(main, |app, _| app.flush_blocking().unwrap());
    app.read_with(main, |app, _| {
        let activity = app.activity.latest_completed("Merge").expect("completed HDR job");
        assert!(app.activity.failures(activity).is_empty(), "{:?}", app.activity.failures(activity));
        let store = crate::save::lock(app.db.as_ref().unwrap());
        let saved = store.load().unwrap().unwrap();
        let stack = saved.stacks.containing(ids[0]).unwrap();
        assert_eq!(&stack.members[..3], ids);
        let merged = saved.photo(stack.members[3]);
        assert!(merged.history[0].value.contains("bracket-1.png"));
        assert_eq!(merged.origin.path().unwrap(), dir.path().join("bracket-0-HDR.dng"));
        let reopened = crate::imaging::decode::decode_file(merged.origin.path().unwrap(), None).unwrap();
        assert_eq!((reopened.width, reopened.height), (42, 30));
        assert!(reopened.linear.unwrap().last().unwrap() > &2.0);
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
#[ignore = "requires the pinned Super Resolution model in LAIKA_ENHANCE_TEST_MODELS"]
fn enhance_command_adds_a_linear_tiff_to_the_original_stack(cx: &mut TestAppContext) {
    use crate::{
        catalog::{Catalog, Origin},
        settings::{ENHANCE_FOLDER, MODEL_FOLDER, Prefs},
    };
    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let model_root = std::path::PathBuf::from(std::env::var_os("LAIKA_ENHANCE_TEST_MODELS").unwrap());
    let original = dir.path().join("original.png");
    image::RgbImage::from_fn(21, 15, |x, y| image::Rgb([(100 + x) as u8, (120 + y) as u8, 150]))
        .save(&original).unwrap();
    let output = dir.path().join("enhanced");
    std::fs::create_dir(&output).unwrap();
    let mut photo = Catalog::sample().photos()[0].clone();
    photo.origin = Origin::File { path: original.clone() };
    let source_id = photo.id;
    let original_settings = photo.settings;
    let catalog = Catalog::new("Enhance", vec![photo], Vec::new(), 1);
    let path = dir.path().join("enhance.laika");
    let mut db = crate::db::Db::open(&path).unwrap();
    db.save_all(&catalog).unwrap();

    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, path, window, cx);
        app.db = Some(std::sync::Arc::new(std::sync::Mutex::new(db)));
        app.prefs.set(&ENHANCE_FOLDER, Some(output.clone()));
        app
    });
    let mut storage = Prefs::default();
    storage.set(&MODEL_FOLDER, Some(model_root));
    crate::storage::configure(&storage);
    settle(main);
    main.update(|window, cx| {
        window.focus(&app.read(cx).focus.clone(), cx);
        window.dispatch_action(Box::new(crate::shortcuts::Enhance), cx);
    });
    main.run_until_parked();
    main.simulate_prompt_answer("Super Resolution (2×)");
    for _ in 0..20 {
        settle(main);
        if app.read_with(main, |app, _| app.activity.latest_completed("Enhance").is_some()) {
            break;
        }
    }
    storage.set(&MODEL_FOLDER, None);
    crate::storage::configure(&storage);
    app.update(main, |app, _| app.flush_blocking().unwrap());
    app.read_with(main, |app, _| {
        let activity = app.activity.latest_completed("Enhance").expect("completed Enhance job");
        assert!(app.activity.failures(activity).is_empty(), "{:?}", app.activity.failures(activity));
        let store = crate::save::lock(app.db.as_ref().unwrap());
        let saved = store.load().unwrap().unwrap();
        assert_eq!(saved.photo(source_id).settings, original_settings);
        let stack = saved.stacks.containing(source_id).unwrap();
        assert_eq!(stack.members.len(), 2);
        let result = saved.photo(stack.members[1]).origin.path().unwrap();
        assert_eq!(result, output.join("original-Enhanced.tif"));
        let rendered = image::open(result).unwrap();
        assert_eq!(rendered.as_rgb16().unwrap().dimensions(), (42, 30));
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn develop_remove_records_a_painted_stroke(cx: &mut TestAppContext) {
    use crate::{
        app::Zoom,
        imaging::retouch::{Fill, Kind},
        settings::{REMOVE_FILL, REMOVE_SOURCE_OVERLAY},
        shortcuts::ToggleRemove,
    };
    cx.update(crate::init);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("remove.laika");
    let catalog = crate::catalog::Catalog::sample();
    let mut db = crate::db::Db::open(&path).unwrap();
    db.save_all(&catalog).unwrap();
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, path, window, cx);
        app.db = Some(std::sync::Arc::new(std::sync::Mutex::new(db)));
        app
    });
    let photo = app.update(main, |app, cx| {
        app.set_module(Module::Develop, cx);
        app.set_zoom(Zoom::Fit, cx);
        app.prefs.set(&REMOVE_FILL, Fill::Copy);
        app.prefs.set(&REMOVE_SOURCE_OVERLAY, true);
        app.photo().id
    });
    settle(main);
    main.update(|window, cx| {
        window.focus(&app.read(cx).focus.clone(), cx);
        window.dispatch_action(Box::new(ToggleRemove), cx);
    });
    settle(main);
    assert_eq!(app.read_with(main, |app, _| app.retouch.mode()), Some(Kind::Remove));
    assert!(main.debug_bounds("retouch-panel").is_some());
    let [from, middle, to] = app.read_with(main, |app, cx| {
        let space = app.mask_space(cx).unwrap();
        [[0.42, 0.37], [0.45, 0.45], [0.48, 0.53]].map(|at| space.to_screen(at))
    });
    main.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    main.simulate_mouse_move(middle, Some(MouseButton::Left), Modifiers::default());
    main.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
    main.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    settle(main);
    let edits = app.read_with(main, |app, _| app.photo().settings.retouches.get());
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].kind, Kind::Remove);
    assert_eq!(edits[0].fill, Fill::Copy);
    assert_eq!(edits[0].points.len(), 3);
    let click = |selector, cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    app.update(main, |app, cx| app.undo(cx));
    settle(main);
    assert!(app.read_with(main, |app, _| app.photo().settings.retouches.is_empty()));
    app.update(main, |app, cx| app.redo(cx));
    settle(main);
    assert_eq!(app.read_with(main, |app, _| app.photo().settings.retouches.get()), edits);
    click("remove-stroke-0", main);
    click("remove-fill-blend", main);
    click("retouch-visibility", main);
    let hidden = app.read_with(main, |app, _| app.photo().settings.retouches.get());
    assert_eq!(hidden[0].points, edits[0].points);
    assert_eq!(hidden[0].fill, Fill::Blend);
    assert!(!hidden[0].enabled);
    click("retouch-visibility", main);
    assert!(app.read_with(main, |app, _| app.photo().settings.retouches.get()[0].enabled));
    click("retouch-delete", main);
    assert!(app.read_with(main, |app, _| app.photo().settings.retouches.is_empty()));
    app.update(main, |app, cx| app.undo(cx));
    settle(main);
    let restored = app.read_with(main, |app, _| app.photo().settings.retouches.get());
    assert!(restored[0].enabled);
    assert_eq!(restored[0].fill, Fill::Blend);
    app.update(main, |app, _| app.flush_blocking().unwrap());
    app.read_with(main, |app, _| {
        let store = crate::save::lock(app.db.as_ref().unwrap());
        let saved = store.load().unwrap().unwrap();
        assert_eq!(saved.photo(photo).settings.retouches.get(), restored);
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_develop_viewing_and_slider_preferences(cx: &mut TestAppContext) {
    use crate::{
        app::Zoom, before_after::Mode, crop::Guides,
        develop_defaults::{FineDrag, OverlayColor, ZoomTarget},
        settings::*,
    };
    cx.update(crate::init);
    let dir = tempfile::tempdir().unwrap();
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(crate::catalog::Catalog::sample(), dir.path().join("test.laika"), window, cx)
    });
    app.update(main, |app, cx| {
        app.set_module(Module::Develop, cx);
        app.basic_open = true;
        app.change_preferences(cx, |prefs| {
            prefs.set(&CLICK_ZOOM, ZoomTarget::Two);
            prefs.set(&SPACE_ZOOM, ZoomTarget::Fill);
            prefs.set(&SHADOW_CLIP_COLOR, OverlayColor::Cyan);
            prefs.set(&HIGHLIGHT_CLIP_COLOR, OverlayColor::Yellow);
            prefs.set(&MASK_COLOR, OverlayColor::Green);
            prefs.set(&MASK_OPACITY, 73);
            prefs.set(&CROP_GUIDE, Guides::Golden);
            prefs.set(&COMPARISON_MODE, Mode::SideTopBottom);
        });
        assert_eq!(app.clip_overlay.shadow_color, [0, 255, 255]);
        assert_eq!(app.clip_overlay.highlight_color, [255, 255, 0]);
        assert_eq!(crate::masking::OVERLAYS[app.masking.overlay_colour].0, "green");
        assert_eq!(app.masking.overlay_opacity, 73.0);
        assert_eq!(app.before_after.mode(), Mode::SideTopBottom);
        app.set_zoom(Zoom::Fit, cx);
        app.toggle_develop_zoom(None, cx);
        assert_eq!(app.zoom, Zoom::Fill);
        app.toggle_develop_zoom(None, cx);
        assert_eq!(app.zoom, Zoom::Fit);
        app.toggle_develop_zoom(Some(point(px(100.0), px(100.0))), cx);
        assert_eq!(app.zoom, Zoom::Ratio(2));
        app.toggle_crop_tool(cx);
        assert_eq!(app.crop_tool.as_ref().unwrap().guides, Guides::Golden);
        app.toggle_crop_tool(cx);
        app.set_zoom(Zoom::Fit, cx);
    });
    settle(main);
    let scroll_exposure = |main: &mut VisualTestContext| {
        let slider = main.debug_bounds("develop-slider-exposure").expect("Exposure slider").center();
        main.simulate_event(gpui_pre::ScrollWheelEvent {
            position: slider,
            delta: gpui_pre::ScrollDelta::Lines(point(0.0, 1.0)),
            ..Default::default()
        });
        settle(main);
    };
    let before = app.read_with(main, |app, _| app.photo().settings.get(Param::Exposure));
    scroll_exposure(main);
    assert_eq!(app.read_with(main, |app, _| app.photo().settings.get(Param::Exposure)), before);
    app.update(main, |app, cx| {
        app.change_preferences(cx, |prefs| {
            prefs.set(&SLIDER_WHEEL, true);
            prefs.set(&SLIDER_FINE, FineDrag::Alt);
            prefs.set(&SLIDER_DOUBLE_RESET, false);
        });
    });
    settle(main);
    scroll_exposure(main);
    let exposure = |main: &mut VisualTestContext| app.read_with(main, |app, _| app.photo().settings.get(Param::Exposure));
    let after_wheel = exposure(main);
    assert!(after_wheel > before);
    let bounds = main.debug_bounds("develop-slider-exposure").unwrap();
    let position = point(bounds.origin.x + bounds.size.width * 0.8, bounds.center().y);
    let alt = Modifiers { alt: true, ..Default::default() };
    main.simulate_mouse_down(position, MouseButton::Left, alt);
    main.simulate_mouse_up(position, MouseButton::Left, alt);
    settle(main);
    assert_eq!(exposure(main), after_wheel, "Alt begins a fine drag from the existing value");

    let double_click = |main: &mut VisualTestContext| {
        main.simulate_event(gpui_pre::MouseDownEvent {
            position, button: MouseButton::Left, click_count: 2, ..Default::default()
        });
        main.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
        settle(main);
    };
    double_click(main);
    assert_ne!(exposure(main), Param::Exposure.default_value());
    app.update(main, |app, cx| {
        app.change_preferences(cx, |prefs| prefs.set(&SLIDER_DOUBLE_RESET, true));
    });
    settle(main);
    double_click(main);
    assert_eq!(exposure(main), Param::Exposure.default_value());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_develop_capture_action_saves_a_reusable_recipe(cx: &mut TestAppContext) {
    use crate::settings::DEVELOP_DEFAULTS;

    cx.update(crate::init);
    let dir = tempfile::tempdir().unwrap();
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(crate::catalog::Catalog::sample(), dir.path().join("test.laika"), window, cx)
    });
    app.update(main, |app, cx| {
        app.set_module(Module::Develop, cx);
        app.set_profile("neutral", cx);
        app.edit(cx, |photo| photo.set_param(Param::Exposure, 0.75));
        app.set_default_from_photo(cx);
    });
    settle(main);
    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    settle(&mut settings);
    let use_photo = settings.debug_bounds("settings-develop-captured").expect("capture action opened the rule editor");
    settings.simulate_click(use_photo.center(), Modifiers::default());
    settle(&mut settings);
    app.update(&mut settings, |app, cx| {
        assert_eq!(app.prefs.get(&DEVELOP_DEFAULTS).global.preset.as_ref().unwrap().profile, Some("neutral"));
        app.set_profile("portrait", cx);
        app.reset(cx);
        assert_eq!(app.photo().settings.profile, "neutral");
        assert_eq!(app.photo().settings.get(Param::Exposure), 0.75);
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_import_opens_a_new_card_with_all_defaults_ready(cx: &mut TestAppContext) {
    use crate::{catalog::Catalog, db::Db, import_sources::ImportSource, ingest::Naming,
        photo_metadata::{Field, Values}, settings::*};
    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let catalog = dir.path().join("Import.laika");
    let prefs_file = dir.path().join("preferences.json");
    let destination = dir.path().join("Photos");
    let mount = dir.path().join("Camera Card");
    let dcim = mount.join("DCIM");
    std::fs::create_dir_all(dcim.join(".private")).unwrap();
    std::fs::create_dir(&destination).unwrap();
    let photo = |name: &str| {
        let mut state = 23u32;
        let pixels = image::RgbImage::from_fn(96, 72, |x, y| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgb([state as u8, x as u8, y as u8])
        });
        pixels.save(dcim.join(name)).unwrap();
    };
    photo("DSC_0001.jpg");
    photo("ignore-copy.JPG");
    photo(".private/hidden.jpg");
    std::fs::write(dcim.join("short.jpg"), b"small").unwrap();
    std::fs::write(dcim.join("clip.mov"), [0u8; 8192]).unwrap();
    drop(Db::create(&catalog, "Import").unwrap());
    Prefs::modify(&prefs_file, |prefs| {
        let mut metadata = Values::default();
        metadata.insert(Field::Title, "Studio title".into());
        prefs.set(&METADATA_PRESETS, [("Studio".into(), metadata)].into_iter().collect());
        prefs.set(&IMPORT_DESTINATION, Some(destination.clone()));
        prefs.set(&IMPORT_DATE_PATTERN, Some("{year}/{month}".into()));
        prefs.set(&IMPORT_NAMING, Some(Naming::Template { pattern: "{text}-{seq}".into(), text: "Card".into() }));
        prefs.set(&IMPORT_MODE, Some("copy".into()));
        prefs.set(&IMPORT_DEVELOP_PRESET, Some("warm".into()));
        prefs.set(&IMPORT_METADATA_PRESET, Some("Studio".into()));
        prefs.set(&IMPORT_KEYWORDS, Some("holiday, coast".into()));
        prefs.set(&IMPORT_CREATOR, Some("Default author".into()));
        prefs.set(&IMPORT_COPYRIGHT, Some("Default copyright".into()));
        prefs.set(&IMPORT_SMART_PREVIEWS, Some(true));
        prefs.set(&IMPORT_PAIR, Some(true));
        prefs.set(&IMPORT_JPEG_ON_TOP, Some(true));
        prefs.set(&IMPORT_PATTERNS, Some("ignore-*.jpg".into()));
        prefs.set(&IMPORT_MINIMUM_KB, Some(1));
        prefs.set(&IMPORT_HIDE_FOLDERS, Some(true));
        prefs.set(&IMPORT_INCLUDE_VIDEO, Some(false));
        prefs.set(&IMPORT_EJECT, Some(false));
        prefs.set(&IMPORT_VERIFY, Some(true));
    }).unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_preference_file(Catalog::sample(), dir.path().join("Scratch.laika"), prefs_file.clone(), window, cx)
    });
    app.update(main, |app, cx| {
        app.open_catalog_at(catalog.clone(), false, cx);
        app.save_import_options(&serde_json::json!({"mode": "move", "open_card": false, "skip_duplicates": false}), cx);
        app.change_catalog_preferences(cx, |prefs| prefs.set(&IMPORT_OPEN_CARD, Some(true)));
        app.import_sources_changed(Vec::new(), cx);
        app.import_sources_changed(vec![ImportSource::mounted(mount.clone(), "fixture-card".into(), "Fixture Card".into())], cx);
    });
    settle(main);
    let start = main.debug_bounds("import-start").expect("inserting the card should open Import");
    main.simulate_click(start.center(), Modifiers::default());
    settle(main);
    app.read_with(main, |app, _| {
        assert_eq!(app.catalog.photos().len(), 1);
        let photo = &app.catalog.photos()[0];
        assert_eq!(photo.name, "Card-0001.jpg");
        assert_eq!(photo.title, "Studio title");
        assert_eq!(photo.details.get(Field::Creator), Some("Default author"));
        assert_eq!(photo.details.get(Field::Copyright), Some("Default copyright"));
        assert_eq!(photo.keywords, ["holiday", "coast"]);
        assert!(photo.history.iter().any(|step| step.label == "Preset: Warm evening"));
        let crate::catalog::Origin::File { path } = &photo.origin else { panic!("file import expected") };
        assert_eq!(path.strip_prefix(&destination).unwrap().components().count(), 3);
        assert!(path.is_file());
        assert!(dcim.join("DSC_0001.jpg").is_file(), "Copy leaves the card original");
        let import = app.activity.latest_completed("Import").expect("completed card import");
        let notes = app.activity.notes(import);
        assert_eq!(notes[0].subject, "Do not format");
        assert!(notes[0].detail.contains("has no verified copy"));
        let last = app.last_import_options().unwrap();
        assert_eq!(last["smart_previews"], true);
        assert_eq!(last["jpeg_on_top"], true);
        assert_eq!(last["skip_duplicates"], false, "this setting uses the last import");
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_import_preference_can_use_an_explicit_value_or_the_last_import(cx: &mut TestAppContext) {
    use crate::{catalog::Catalog, settings::IMPORT_INCLUDE_VIDEO};
    let dir = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(Catalog::sample(), dir.path().join("Scratch.laika"), window, cx)
    });
    app.update(main, |app, cx| app.open_settings_at(IMPORT_INCLUDE_VIDEO.definition.id, cx));
    settle(main);
    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    let click = |selector, settings: &mut VisualTestContext| {
        settle(settings);
        let target = settings.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        settings.simulate_click(target.center(), Modifiers::default());
        settle(settings);
    };
    let picker = "settings-import-option-import.include_video";
    click(picker, &mut settings);
    click("mkit-select-option-2", &mut settings);
    assert_eq!(app.read_with(&settings, |app, _| app.prefs.value(&IMPORT_INCLUDE_VIDEO)), Some(false));
    click(picker, &mut settings);
    click("mkit-select-option-0", &mut settings);
    assert_eq!(app.read_with(&settings, |app, _| app.prefs.value(&IMPORT_INCLUDE_VIDEO)), None);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_metadata_reads_external_changes_and_keeps_conflicts(cx: &mut TestAppContext) {
    use crate::{catalog::Catalog, db::Db, metadata::{self, Managed, Status}, settings::XMP_READ_AUTO};
    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let catalog = dir.path().join("Metadata.laika");
    let file = dir.path().join("coast.jpg");
    image::RgbImage::from_pixel(40, 32, image::Rgb([46, 108, 143])).save(&file).unwrap();
    let external_rating = |rating| {
        metadata::write(&file, &Managed { rating, ..Default::default() }, None).unwrap();
    };
    external_rating(1);
    drop(Db::create(&catalog, "Metadata").unwrap());
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(Catalog::sample(), dir.path().join("Scratch.laika"), window, cx)
    });
    app.update(main, |app, cx| app.open_catalog_at(catalog.clone(), false, cx));
    app.update(main, |app, cx| app.open_photo(file.clone(), cx));
    settle(main);
    let id = app.read_with(main, |app, _| {
        assert_eq!(app.photo().rating, 1);
        app.selected
    });

    external_rating(2);
    app.update(main, |app, cx| app.check_files(Some(id), cx));
    settle(main);
    app.read_with(main, |app, _| {
        assert_eq!(app.photo().rating, 1);
        assert_eq!(app.metadata_status(app.photo()), Status::FileNewer);
    });
    app.update(main, |app, cx| {
        app.change_catalog_preferences(cx, |prefs| prefs.set(&XMP_READ_AUTO, true));
        app.check_files(Some(id), cx);
    });
    settle(main);
    app.read_with(main, |app, _| {
        assert_eq!(app.photo().rating, 2);
        assert_eq!(app.metadata_status(app.photo()), Status::InSync);
    });
    app.update(main, |app, cx| {
        app.catalog.photo_mut(id).rating = 5;
        app.dirty.insert(id);
        app.save_now(cx);
    });
    metadata::write(&file, &Managed {
        rating: 3, caption: "Caption from the file".into(), ..Default::default()
    }, None).unwrap();
    app.update(main, |app, cx| app.check_files(Some(id), cx));
    settle(main);
    app.read_with(main, |app, _| {
        assert_eq!(app.photo().rating, 5);
        assert_eq!(app.metadata_status(app.photo()), Status::Conflict);
        assert_eq!(metadata::read(&file, None).unwrap().0.rating, 3);
    });

    app.update(main, |app, cx| app.review_xmp_differences(cx));
    settle(main);
    let click = |selector, main: &mut VisualTestContext| {
        let target = main.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        main.simulate_click(target.center(), Modifiers::default());
        settle(main);
    };
    click("xmp-keep-all", main);
    click("xmp-choice-Caption", main);
    click("mkit-select-option-1", main);
    click("apply-xmp-review", main);

    app.read_with(main, |app, _| {
        assert!(app.xmp_review_dialog.is_none());
        assert_eq!(app.photo().rating, 5);
        assert_eq!(app.photo().caption, "Caption from the file");
    });
    let (saved, _) = metadata::read(&file, None).unwrap();
    assert_eq!(saved.rating, 5);
    assert_eq!(saved.caption, "Caption from the file");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_editors_keep_separate_menu_handoffs_and_shortcuts(cx: &mut TestAppContext) {
    use crate::catalog::{Catalog, Origin};
    use crate::external::{EditorPreset, HandoffFormat};
    use crate::imaging::output::ColorSpace;
    use crate::settings::{EDITOR_PRESETS, Prefs};
    use crate::shortcuts::{Binding, Platform};
    use gpui_pre::Keystroke;
    use image::ImageDecoder;
    use std::os::unix::fs::PermissionsExt;

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let source = root.join("portrait.png");
    image::RgbImage::from_pixel(120, 80, image::Rgb([180, 65, 120])).save(&source).unwrap();
    let mut catalog = Catalog::sample();
    let photo = catalog.photo_mut(0);
    photo.name = "portrait.png".into();
    photo.origin = Origin::File { path: source };
    photo.settings = Default::default();
    let editor = |name: &str| {
        let path = root.join(name);
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    };
    let press = "alt-shift-9";
    let tiff = EditorPreset {
        id: 1, name: "Retouch".into(), application: editor("Retouch"), format: HandoffFormat::Tiff,
        sixteen_bit: true, space: ColorSpace::DisplayP3, long_edge: Some(60), suffix: "-Retouch".into(),
        stack: true, shortcut: Binding::record(&Keystroke::parse(press).unwrap(), Platform::CURRENT),
    };
    assert!(tiff.shortcut.is_some());
    let jpeg = EditorPreset {
        id: 2, name: "Review".into(), application: editor("Review"), format: HandoffFormat::Jpeg,
        sixteen_bit: false, space: ColorSpace::Srgb, long_edge: None, suffix: "-Review".into(),
        stack: false, shortcut: None,
    };
    let prefs_path = root.join("preferences.json");
    cx.update(crate::init);
    let (app, visual) = cx.add_window_view(|window, cx| {
        Laika::with_test_preference_file(catalog, root.join("studio.sqlite"), prefs_path.clone(), window, cx)
    });
    app.update(visual, |app, cx| {
        assert!(app.change_preferences(cx, |prefs| prefs.set(&EDITOR_PRESETS, vec![tiff.clone(), jpeg.clone()])));
        app.set_module(Module::Library, cx);
        app.set_library_view(crate::app::LibraryView::Grid, cx);
        app.select(0, cx);
    });
    settle(visual);
    let loaded = Prefs::load_for_app(&prefs_path).0;
    assert_eq!(loaded.get(&EDITOR_PRESETS), &[tiff.clone(), jpeg.clone()]);
    app.read_with(visual, |app, _| {
        let menu = app.photo_menu(0).into_iter().find(|item| item.id == "edit-in-menu").unwrap();
        assert_eq!(menu.children.iter().map(|item| item.label.as_str()).take(2).collect::<Vec<_>>(), ["Retouch", "Review"]);
        assert!(menu.children[0].shortcut.is_some());
    });

    app.update(visual, |app, cx| app.photo_menu_chosen(0, "edit-in-preset-2", cx));
    for _ in 0..5 { settle(visual); }
    app.update(visual, |app, cx| app.select(0, cx));
    visual.update(|window, cx| {
        let focus = app.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    visual.simulate_keystrokes(press);
    for _ in 0..5 { settle(visual); }

    let jpg_path = root.join("portrait-Review.jpg");
    let tiff_path = root.join("portrait-Retouch.tif");
    let jpeg_file = std::fs::File::open(&jpg_path).unwrap();
    let mut jpg_decoder = image::codecs::jpeg::JpegDecoder::new(std::io::BufReader::new(jpeg_file)).unwrap();
    let tiff_file = std::fs::File::open(&tiff_path).unwrap();
    let mut tiff_decoder = image::codecs::tiff::TiffDecoder::new(std::io::BufReader::new(tiff_file)).unwrap();
    assert_eq!(jpg_decoder.dimensions(), (120, 80));
    assert_eq!(tiff_decoder.dimensions(), (60, 40));
    assert_eq!(jpg_decoder.color_type(), image::ColorType::Rgb8);
    assert_eq!(tiff_decoder.color_type(), image::ColorType::Rgb16);
    let srgb = jpg_decoder.icc_profile().unwrap().expect("JPEG colour profile");
    let p3 = tiff_decoder.icc_profile().unwrap().expect("TIFF colour profile");
    assert_ne!(srgb, p3);
    app.read_with(visual, |app, _| {
        assert_eq!(app.edit_in.opened, [(jpeg.application, vec![jpg_path]), (tiff.application, vec![tiff_path])]);
        let original_stack = app.catalog.stacks.containing(0).unwrap();
        let rendered_tiff = app.catalog.photos().iter().find(|photo| photo.name == "portrait-Retouch.tif").unwrap();
        let rendered_jpeg = app.catalog.photos().iter().find(|photo| photo.name == "portrait-Review.jpg").unwrap();
        assert_eq!(app.catalog.stacks.containing(rendered_tiff.id), Some(original_stack));
        assert!(app.catalog.stacks.containing(rendered_jpeg.id).is_none());
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_storage_moves_the_cache_and_persists_the_location(cx: &mut TestAppContext) {
    use crate::settings::{Prefs, PREVIEW_PIXELS, THUMBNAIL_FOLDER, WORKER_CORES_FREE};
    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("original");
    let destination = root.path().join("destination");
    for folder in [&cache, &destination] {
        std::fs::create_dir(folder).unwrap();
    }
    let sample = cache.join("file-sample.jpg");
    image::RgbImage::from_pixel(64, 48, image::Rgb([120, 50, 80])).save(&sample).unwrap();
    let expected = std::fs::read(&sample).unwrap();
    let prefs = root.path().join("preferences.json");
    Prefs::modify(&prefs, |prefs| prefs.set(&THUMBNAIL_FOLDER, Some(cache.clone()))).unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_preference_file(crate::catalog::Catalog::sample(), root.path().join("studio.laika"), prefs.clone(), window, cx)
    });
    app.update(main, |app, cx| {
        assert!(app.change_preferences(cx, |prefs| {
            prefs.set(&PREVIEW_PIXELS, 1024);
            prefs.set(&WORKER_CORES_FREE, 1);
        }));
        app.open_preferences(cx);
    });
    settle(main);
    assert_eq!(app.read_with(main, |app, _| app.standard_preview_edge), 1024);
    assert_eq!(crate::imaging::cores(), std::thread::available_parallelism().unwrap().get().saturating_sub(1).max(1));
    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    let click = |selector, cx: &mut VisualTestContext| {
        settle(cx);
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    click("settings-section-storage", &mut settings);
    assert!(settings.debug_bounds("settings-storage-thumbnails").is_some());
    click("settings-storage-move-thumbnails", &mut settings);
    settings.simulate_path_prompt_response(|_| Some(vec![destination.clone()]));
    let moved = destination.join("Laika Thumbnails");
    for _ in 0..300 {
        settings.executor().advance_clock(std::time::Duration::from_millis(25));
        settle(&mut settings);
        if !sample.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!sample.exists(), "the source was removed after the settings commit");
    assert_eq!(std::fs::read(moved.join("file-sample.jpg")).unwrap(), expected);
    assert_eq!(Prefs::load(&prefs).get(&THUMBNAIL_FOLDER).as_ref(), Some(&moved));
    app.update(&mut settings, |app, cx| {
        assert!(app.change_preferences(cx, |prefs| {
            prefs.set(&THUMBNAIL_FOLDER, None);
            prefs.set(&WORKER_CORES_FREE, 0);
        }));
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn settings_display_keeps_monitor_and_proof_defaults_independent(cx: &mut TestAppContext) {
    use crate::{
        display::{Monitor, MonitorStatus},
        imaging::{output::ColorSpace, proof::Intent},
        settings::{DisplayPreference, DISPLAY_OVERRIDES, EDITOR_COLOR_SPACE, Prefs,
            PROOF_DEFAULT_BPC, PROOF_DEFAULT_INTENT, PROOF_DEFAULT_PROFILE},
    };

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let proof = dir.path().join("Proof P3.icc");
    std::fs::write(&proof, crate::imaging::space::named_icc(ColorSpace::DisplayP3).unwrap()).unwrap();
    let prefs_path = dir.path().join("preferences.json");
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_preference_file(crate::catalog::Catalog::sample(), dir.path().join("studio.laika"),
            prefs_path.clone(), window, cx)
    });
    app.update(main, |app, cx| {
        app.set_test_monitors([("xdr", "Built-in XDR", true), ("other", "Other Display", false)]
            .into_iter().map(|(key, name, hdr)| MonitorStatus {
                monitor: Monitor { key: key.into(), name: name.into(), hdr: Some(hdr) },
                current: key == "xdr", profile: "sRGB".into(), source: "System", detail: None, allows_profile: true,
            }).collect());
        assert!(app.change_preferences(cx, |prefs| {
            prefs.set(&PROOF_DEFAULT_PROFILE, Some(proof.clone()));
            prefs.set(&PROOF_DEFAULT_INTENT, Intent::Relative);
            prefs.set(&PROOF_DEFAULT_BPC, false);
            prefs.set(&EDITOR_COLOR_SPACE, Some(ColorSpace::AdobeRgb));
        }));
        let setup = app.proof_setup().unwrap();
        assert_eq!((setup.path.clone(), setup.intent, setup.black_point_compensation), (proof.clone(), Intent::Relative, false));
        app.create_proof_copy(cx);
        assert_eq!(app.photo().proof.as_ref(), Some(&setup));
        assert!(app.change_preferences(cx, |prefs| prefs.set(&PROOF_DEFAULT_BPC, true)));
        assert!(!app.proof_setup().unwrap().black_point_compensation, "a tagged proof copy keeps its settings");
        app.edit_in(cx);
    });
    settle(main);
    app.read_with(main, |app, cx| {
        let (_, panel, _) = app.edit_in.dialog.as_ref().unwrap();
        assert_eq!(panel.read(cx).space.read(cx).value(), Some("adobe-rgb"));
    });
    app.update(main, |app, cx| app.open_settings_at(DISPLAY_OVERRIDES.definition.id, cx));
    settle(main);
    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    let click = |selector, cx: &mut VisualTestContext| {
        settle(cx);
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        settle(cx);
    };
    click("settings-monitor-srgb-xdr", &mut settings);
    click("settings-monitor-hdr-xdr", &mut settings);
    click("settings-monitor-system-other", &mut settings);
    let prefs = Prefs::load(&prefs_path);
    let displays = prefs.get(&DISPLAY_OVERRIDES);
    assert_eq!(displays["xdr"].profile, Some(DisplayPreference::Srgb));
    assert!(displays["xdr"].hdr_preview);
    assert_eq!(displays["other"].profile, Some(DisplayPreference::System));
    assert!(!displays["other"].hdr_preview);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn catalog_transfer_file_commands_export_and_merge(cx: &mut TestAppContext) {
    use crate::{catalog::Catalog, db::Db, shortcuts::Command};
    use std::sync::{Arc, Mutex};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("Main.laika");
    let package = dir.path().join("Shoot");
    let (mut db, _) = Db::create(&base, "Main").unwrap();
    let catalog = Catalog::sample();
    db.save_all(&catalog).unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(Catalog::sample(), base.clone(), window, cx)
    });
    app.update(main, |app, cx| {
        app.replace_catalog(Arc::new(Mutex::new(db)), catalog, base.clone(), cx);
        app.select(0, cx);
        let commands = app.enabled_commands(cx);
        assert!(commands.contains(&Command::ExportCatalogPackage));
        assert!(commands.contains(&Command::ImportCatalogPackage));
    });
    settle(main);
    main.dispatch_action(crate::app::ExportCatalogPackage);
    settle(main);
    let export = main.debug_bounds("catalog-transfer-export").unwrap().center();
    main.simulate_click(export, Modifiers::default());
    settle(main);
    assert!(main.did_prompt_for_new_path());
    main.simulate_new_path_selection(|_| Some(package.clone()));
    settle(main);
    let (mut branch, mut photos) = {
        let db = Db::open(&package.join("Catalog.laika")).unwrap();
        let photos = db.load().unwrap().unwrap();
        (db, photos)
    };
    assert_eq!(photos.photos().len(), 1);
    photos.photo_mut(0).set_param(Param::Exposure, 1.0);
    branch.save_all(&photos).unwrap();
    drop(branch);

    main.update(|window, cx| {
        let focus = app.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    main.dispatch_action(crate::app::ImportCatalogPackage);
    settle(main);
    main.simulate_path_prompt_response(|options| {
        assert!(options.files);
        Some(vec![package.join("Catalog.laika")])
    });
    settle(main);
    let merge = main.debug_bounds("catalog-transfer-merge").unwrap().center();
    main.simulate_click(merge, Modifiers::default());
    settle(main);
    app.read_with(main, |app, _| {
        assert!(app.catalog_transfer_dialog.is_none());
        assert_eq!(app.catalog.photos().len(), 20);
        assert_eq!(app.catalog.photo(0).settings.get(Param::Exposure), 1.0);
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn watched_folder_imports_into_grid_and_reviews_changes(cx: &mut TestAppContext) {
    use crate::{
        catalog::{Catalog, Source}, db::Db, imaging::Settings,
        photo_metadata::{Field, Values}, presets::DevelopPreset, sync_settings::Group,
        settings::WATCHED_FOLDERS,
    };
    use std::{path::Path, sync::{Arc, Mutex}, time::{Duration, Instant}};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("Main.laika");
    let inbox = root.path().join("Inbox");
    std::fs::create_dir(&inbox).unwrap();
    let inbox = inbox.canonicalize().unwrap();
    let nested = inbox.join("Scanner");
    std::fs::create_dir(&nested).unwrap();
    let catalog = Catalog::new("Main", Catalog::sample().photos()[..1].to_vec(), Vec::new(), 1);
    let (mut db, _) = Db::create(&path, "Main").unwrap();
    db.save_all(&catalog).unwrap();

    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(Catalog::sample(), path.clone(), window, cx)
    });
    app.update(main, |app, cx| {
        app.replace_catalog(Arc::new(Mutex::new(db)), catalog, path, cx);
        app.set_library_view(crate::app::LibraryView::Grid, cx);
        app.set_source(Source::Folder(inbox.to_string_lossy().into_owned()), cx);
        app.open_settings_at(WATCHED_FOLDERS.definition.id, cx);
    });
    settle(main);
    let settings = app.read_with(main, |app, _| app.preferences.unwrap());
    {
        let mut prefs = VisualTestContext::from_window(*settings, main);
        settle(&mut prefs);
        let button = prefs.debug_bounds("settings-add-watched-folder").unwrap().center();
        prefs.simulate_click(button, Modifiers::default());
        settle(&mut prefs);
        prefs.simulate_path_prompt_response(|options| {
            assert!(options.directories && !options.files);
            Some(vec![inbox.clone()])
        });
        settle(&mut prefs);
        assert!(prefs.debug_bounds("settings-pause-watched-folders").is_some());
        prefs.simulate_keystrokes("secondary-w");
    }
    let preset = app.update(main, |app, cx| {
        assert!(app.watch_folder_label(&inbox).is_some());
        let recipe = Settings::default().with(&[(Param::Exposure, 0.75)]);
        let preset = app.presets.add(DevelopPreset::capture("Inbox look", USER_FOLDER, &recipe, None, &[Group::Tone]));
        let mut metadata = Values::default();
        metadata.insert(Field::Copyright, "Inbox credit".into());
        app.prefs.edit(&METADATA_PRESETS).insert("Inbox rights".into(), metadata);
        app.edit_folder_watches(cx, |config| {
            config.folders[0].develop = Some(preset.clone());
            config.folders[0].metadata = Some("Inbox rights".into());
        });
        preset
    });
    settle(main);
    let write = |path: &Path, value| image::RgbImage::from_pixel(64, 40, image::Rgb([value, 80, 120])).save(path).unwrap();
    let first = inbox.join("first.png");
    let second = nested.join("scan.png");
    let start = Instant::now();
    write(&first, 40);
    write(&second, 80);
    let tick = |main: &mut VisualTestContext| {
        main.executor().advance_clock(Duration::from_millis(750));
        settle(main);
    };
    for _ in 0..4 {
        if app.read_with(main, |app, _| app.catalog.photos().len() == 2) { break; }
        // Let the real interval elapse as well as advancing GPUI's test clock.
        std::thread::sleep(Duration::from_millis(750));
        tick(main);
    }
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_secs(5), "watched file took {elapsed:?}");
    eprintln!("Watched folder file reached the Grid in {:.2} s", elapsed.as_secs_f64());
    app.read_with(main, |app, _| {
        assert_eq!(app.catalog.photos().len(), 2);
        assert_eq!(app.visible_photos(), vec![1]);
        let photo = app.catalog.photo(1);
        assert_eq!(photo.settings.get(Param::Exposure), 0.75);
        assert_eq!(photo.details.get(Field::Copyright), Some("Inbox credit"));
        let activity = app.activity.latest_completed("Import").unwrap();
        assert!(app.activity.summary(activity).unwrap().contains("Added 1"));
        assert!(app.activity.notes(activity).iter().any(|note| note.detail == inbox.display().to_string()));
        assert!(matches!(app.source, Source::Folder(_)));
    });
    app.update(main, |app, cx| {
        app.set_source(Source::PreviousImport, cx);
        assert_eq!(app.visible_photos(), vec![1]);
        app.edit_folder_watches(cx, |config| {
            config.paused = true;
            config.folders[0].recursive = true;
        });
    });
    tick(main);
    tick(main);
    assert_eq!(app.read_with(main, |app, _| app.catalog.photos().len()), 2);
    app.update(main, |app, cx| app.edit_folder_watches(cx, |config| config.paused = false));
    settle(main);
    for _ in 0..3 { tick(main); }
    assert_eq!(app.read_with(main, |app, _| app.catalog.photos().len()), 3);

    let renamed = inbox.join("renamed.png");
    std::fs::rename(&first, &renamed).unwrap();
    for _ in 0..3 { tick(main); }
    app.update(main, |app, cx| {
        assert_eq!(app.folder_watch_reviews(), 1);
        assert_eq!(app.catalog.photos().len(), 3);
        assert_eq!(app.catalog.photo(1).origin.path(), Some(first.as_path()));
        app.open_watch_review(cx);
    });
    settle(main);
    let relink = main.debug_bounds("watched-change-1-Relink").unwrap().center();
    main.simulate_click(relink, Modifiers::default());
    settle(main);
    app.read_with(main, |app, _| {
        assert_eq!(app.catalog.photo(1).origin.path(), Some(renamed.as_path()));
        assert_eq!(app.catalog.photo(1).settings.get(Param::Exposure), 0.75);
        assert_eq!(app.catalog.photos().len(), 3);
    });

    std::fs::remove_file(renamed).unwrap();
    for _ in 0..3 { tick(main); }
    app.update(main, |app, cx| {
        assert_eq!(app.folder_watch_reviews(), 1);
        assert_eq!(app.catalog.photos().len(), 3);
        app.open_watch_review(cx);
    });
    settle(main);
    let remove = main.debug_bounds("watched-change-1-Remove from Catalog").unwrap().center();
    main.simulate_click(remove, Modifiers::default());
    settle(main);
    app.update(main, |app, cx| {
        assert_eq!(app.catalog.photos().len(), 2);
        app.flush_blocking().unwrap();
        let db = crate::save::lock(app.db.as_ref().unwrap());
        let reopened = db.load().unwrap().unwrap();
        let rule = reopened.settings.override_value(&WATCHED_FOLDERS).unwrap().folders.remove(0);
        assert_eq!(rule.path, inbox);
        assert!(rule.recursive);
        assert_eq!(rule.develop.as_deref(), Some(preset.as_str()));
        assert_eq!(rule.metadata.as_deref(), Some("Inbox rights"));
        drop(db);
        app.stop_folder_watches(cx);
    });
}

#[gpui::test]
fn point_colour_picker_adds_swatches_to_the_photo_and_to_the_active_mask(cx: &mut TestAppContext) {
    use crate::catalog::{Catalog, Origin};
    use crate::imaging::masks::{Blend, Component, Mask, MaskSet, Masks, Shape};
    use crate::imaging::point_colour::tests::{JACKET, SKIN};
    use crate::point_colour_panel::ColourScope;

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("jacket.png");
    image::RgbImage::from_fn(300, 200, |x, _| image::Rgb(if x < 150 { JACKET } else { SKIN }))
        .save(&source).unwrap();
    let mut photo = Catalog::sample().photos()[0].clone();
    photo.origin = Origin::File { path: source };
    photo.settings = Default::default();
    photo.settings.masks = MaskSet::of(Masks { masks: vec![Mask {
        preset: None,
        name: "Jacket".into(), on: true, invert: false,
        components: vec![Component { shape: Shape::Linear { from: [0.4, 0.5], to: [0.5, 0.5] }, blend: Blend::Add, invert: false }],
        adjust: Default::default(),
    }] });
    let catalog = Catalog::new("Point Colour", vec![photo], Vec::new(), 1);
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("catalog.sqlite"), window, cx);
        app.set_module(Module::Develop, cx);
        app.show_adjustment(crate::workspace::Section::ColorMixer, cx);
        app.basic_open = false;
        app
    });
    settle(main);
    let click = |key, main: &mut VisualTestContext| {
        let at = main.debug_bounds(key).unwrap_or_else(|| panic!("missing {key}")).center();
        main.simulate_click(at, Modifiers::default());
        settle(main);
    };
    click("point-colour-expand", main);
    click("point-colour-pick", main);
    let left_of_centre = |main: &mut VisualTestContext| {
        let bounds = main.debug_bounds("target-tool").expect("picker over the photo");
        point(bounds.center().x - px(64.0), bounds.center().y)
    };
    assert!(app.read_with(main, |app, _| app.preview.point_reference.is_some()));
    let at = left_of_centre(main);
    main.simulate_click(at, Modifiers::default());
    settle(main);
    app.read_with(main, |app, _| {
        assert!(app.target.is_none(), "one click takes the sample");
        let swatches = app.photo().settings.point_colours.get();
        assert_eq!(swatches.len(), 1);
        assert_eq!(app.photo().history[0].value, "Added swatch");
        assert!(swatches[0].display_rgb().iter().zip(JACKET).all(|(a, b)| a.abs_diff(b) <= 3));
    });
    assert!(main.debug_bounds("point-colour-swatch-0").is_some());
    assert!(main.debug_bounds("point-colour-hue-range").is_some());

    app.update(main, |app, cx| {
        app.toggle_masking(cx);
        app.select_mask(Some(0), None, cx);
        app.toggle_target(TargetTool::PointColour(ColourScope::Mask(0)), cx);
    });
    settle(main);
    app.read_with(main, |app, _| {
        assert!(app.masking.on, "the picker leaves the mask tool open");
        assert_eq!(app.target, Some(TargetTool::PointColour(ColourScope::Mask(0))));
        assert!(app.mask_show().is_none());
    });
    let at = left_of_centre(main);
    main.simulate_click(at, Modifiers::default());
    settle(main);
    app.read_with(main, |app, _| {
        assert!(app.target.is_none());
        assert_eq!(app.photo().settings.point_colours.get().len(), 1);
        assert_eq!(app.masks().masks[0].adjust.point_colours.get().len(), 1);
        assert!(app.mask_show().is_some(), "mask overlay has returned");
    });
}

#[cfg(not(target_family = "wasm"))]
#[gpui::test]
fn creative_lut_import_has_a_photo_thumbnail_hover_and_amount(cx: &mut TestAppContext) {
    use crate::catalog::Catalog;
    use crate::imaging::profile::{DEFAULT, LutSpace};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Studio.cube");
    let store = dir.path().join("develop-presets.json");
    std::fs::write(&file, crate::imaging::creative_lut::tests::ONE_D).unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(Catalog::sample(), dir.path().join("catalog.sqlite"), window, cx);
        app.presets.save(&store).unwrap();
        app.set_module(Module::Develop, cx);
        app.toggle_profile_browser(cx);
        app
    });
    settle(main);
    assert!(main.debug_bounds("lut-import-space").is_some());
    let button = main.debug_bounds("profile-import-lut").expect("Import .cube button").center();
    main.simulate_click(button, Modifiers::default());
    settle(main);
    assert!(main.did_prompt_for_paths());
    main.simulate_path_prompt_response(|_| None);

    let imported = crate::look_panels::read_cube_profile(&file, LutSpace::LinearSrgb).unwrap();
    let id = imported.id();
    let shown = |app: &Laika| app.loupe.image.borrow().as_ref().unwrap().as_bytes(0).unwrap().to_vec();
    let before = app.read_with(main, |app, _| shown(app));
    app.update(main, |app, cx| app.install_luts(vec![Ok(imported)], &store, cx));
    for _ in 0..4 {
        settle(main);
    }
    assert_eq!(crate::presets::PresetStore::load(&store).creative_profiles[0].id(), id);
    assert!(main.debug_bounds(name(format!("lut-space-all-{id}"))).is_some());
    let at = main.debug_bounds(name(format!("profile-image-all-{id}"))).expect("a rendered photo thumbnail").center();
    main.simulate_mouse_move(at, None, Modifiers::default());
    settle(main);
    app.read_with(main, |app, _| {
        assert_eq!(app.look.hover, Some(id));
        assert_eq!(app.photo().settings.profile, DEFAULT);
        assert_ne!(shown(app), before);
    });
    main.simulate_click(at, Modifiers::default());
    settle(main);
    app.update(main, |app, cx| {
        assert_eq!(app.photo().settings.profile, id);
        assert_eq!(app.photo().settings.get(Param::ProfileAmount), 100.0);
        let slider = app.sliders.iter().find(|(p, _)| *p == Param::ProfileAmount).unwrap().1.clone();
        slider.update(cx, |_, cx| cx.emit(mkit::precision_slider::ChangeRequested(0.0)));
    });
    settle(main);
    app.read_with(main, |app, _| {
        assert_eq!(app.photo().settings.get(Param::ProfileAmount), 0.0);
        assert_eq!(shown(app), before);
    });
}

#[gpui::test]
fn film_negative_picker_and_sync_convert_the_test_roll(cx: &mut TestAppContext) {
    use crate::catalog::{Catalog, Origin};
    use crate::imaging::negative::tests::{BASE, HEIGHT, WIDTH, scan};
    use crate::negative_panel::FilmSample;

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let sample = Catalog::sample();
    let photos: Vec<_> = sample.photos().iter().take(3).cloned().enumerate().map(|(index, mut photo)| {
        let path = dir.path().join(format!("strip-{index}.png"));
        let image = image::ImageBuffer::<image::Rgb<u16>, _>::from_fn(WIDTH, HEIGHT, |x, y| {
            image::Rgb(scan(x, y, index as u32).map(|c| (crate::imaging::develop::encode_srgb(c) * 65535.0).round() as u16))
        });
        image.save(&path).unwrap();
        photo.origin = Origin::File { path };
        photo.settings = Default::default();
        if index == 0 {
            // The border is outside the crop. The film base picker must reveal it.
            photo.settings.crop.left = 0.2;
        } else {
            photo.settings.set(Param::Exposure, 0.2 + index as f32 * 0.1);
        }
        photo
    }).collect();
    let ids: Vec<_> = photos.iter().map(|photo| photo.id).collect();
    let catalog = Catalog::new("Test roll", photos, Vec::new(), 3);
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("roll.sqlite"), window, cx);
        app.set_module(Module::Develop, cx);
        app.select(ids[0], cx);
        app.basic_open = true;
        app
    });
    settle(main);
    let click = |id, main: &mut VisualTestContext| {
        let at = main.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}")).center();
        main.simulate_click(at, Modifiers::default());
        settle(main);
    };
    let screen = |x: f32, y: f32, main: &mut VisualTestContext| app.read_with(main, |app, cx| {
        let bounds = app.loupe.bounds.get().unwrap();
        let transform = app.loupe.live_transform(bounds.size).unwrap_or_else(|| app.viewport.read(cx).transform());
        let at = transform.world_to_screen(point(x + 0.5, y + 0.5));
        point(bounds.origin.x + px(at.x), bounds.origin.y + px(at.y))
    });

    click("film-stock", main);
    click("mkit-select-option-1", main);
    app.read_with(main, |app, _| {
        assert_eq!(app.target, Some(TargetTool::Film(FilmSample::Base)));
        assert!(app.preview.shown_settings.unwrap().crop.is_full());
        assert_eq!(app.photo().settings.crop.left, 0.2);
    });
    let at = screen(29.0, 88.0, main);
    main.simulate_click(at, Modifiers::default());
    settle(main);
    app.read_with(main, |app, _| {
        assert!(app.target.is_none());
        let base = app.photo().settings.negative.unwrap().base().unwrap();
        assert!(base.iter().zip(BASE).all(|(a, b)| (a - b).abs() < 0.01), "{base:?}");
        assert_eq!(app.preview.shown_settings.unwrap().crop.left, 0.2);
    });

    click("film-neutral-picker", main);
    let at = screen(97.0, 88.0, main); // x=161 in the uncropped scan.
    main.simulate_click(at, Modifiers::default());
    settle(main);
    app.update(main, |app, cx| {
        assert!(app.target.is_none());
        let film = app.photo().settings.negative.unwrap();
        assert!(film.balance()[0] > 1.1 && film.balance()[2] < 0.9);
        app.selection = crate::selection::Selection::from_photos(ids.iter().copied());
        cx.notify();
    });
    settle(main);
    click("film-sync", main);
    app.read_with(main, |app, _| {
        let source = app.catalog.photo(ids[0]);
        for (index, &id) in ids.iter().enumerate().skip(1) {
            let target = app.catalog.photo(id);
            assert_eq!(target.settings.negative, source.settings.negative);
            assert_eq!(target.settings.get(Param::Exposure), 0.2 + index as f32 * 0.1);
            assert!(target.settings.crop.is_full());
            let prepared = crate::imaging::Prepared::new(std::sync::Arc::new(crate::catalog::load_source(&target.origin, None).unwrap()));
            let developed = crate::imaging::develop(&prepared, &target.settings, target.white());
            let grey = |x: u32| {
                let at = ((HEIGHT / 2 * WIDTH + x) * 4) as usize;
                &developed.bgra[at..at + 3]
            };
            for stripe in 1..5 {
                let rgb = grey(stripe * (WIDTH / 5) + 30);
                assert!(rgb.iter().max().unwrap() - rgb.iter().min().unwrap() <= 2, "frame {index} strip {stripe}: {rgb:?}");
            }
        }
    });
}

#[gpui::test]
fn develop_hdr_preview_extends_the_histogram_and_switches_to_the_sdr_rendition(cx: &mut TestAppContext) {
    use crate::hdr_preview::Mode;
    use crate::imaging::develop::HISTOGRAM_BINS;

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut photo = crate::catalog::Catalog::sample().photos()[0].clone();
    let path = dir.path().join("bright.dng");
    let linear: Vec<f32> = (0..96 * 64).flat_map(|i| {
        let light = [0.18, 0.5, 2.0, 4.0][i % 96 / 24];
        [light; 3]
    }).collect();
    crate::imaging::tiff_xmp::write_merged_dng(std::fs::File::create(&path).unwrap(), 96, 64, &linear).unwrap();
    photo.origin = crate::catalog::Origin::File { path };
    photo.settings = Default::default();
    let catalog = crate::catalog::Catalog::new("HDR preview", vec![photo], Vec::new(), 1);
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("hdr.sqlite"), window, cx);
        app.set_module(Module::Develop, cx);
        app
    });
    let click = |selector, main: &mut VisualTestContext| {
        let at = main.debug_bounds(selector).unwrap().center();
        main.simulate_click(at, Modifiers::default());
        settle(main);
    };
    settle(main);
    let normal = app.read_with(main, |app, _| {
        assert_eq!(app.loupe.range.get(), Mode::Standard);
        assert!(app.preview.histogram.clipped_highlights);
        app.photo().settings
    });
    click("hdr-preview-toggle", main);
    let (last_bin, base) = app.read_with(main, |app, _| {
        assert_eq!(app.loupe.range.get(), Mode::Hdr);
        assert_eq!(app.preview.histogram.r.len(), 128);
        assert!(!app.preview.histogram.clipped_highlights);
        let last_bin = app.preview.histogram.r.iter().rposition(|&count| count > 0).unwrap();
        assert!(last_bin > HISTOGRAM_BINS);
        assert_eq!(app.photo().settings, normal);
        let image = app.loupe.image.borrow().clone().unwrap();
        (last_bin, image.as_bytes(0).unwrap().to_vec())
    });
    click("hdr-sdr-rendition", main);
    app.read_with(main, |app, _| {
        assert_eq!(app.loupe.range.get(), Mode::SdrRendition);
        assert_eq!(app.preview.histogram.r.len(), HISTOGRAM_BINS);
        let image = app.loupe.image.borrow().clone().unwrap();
        assert_eq!(image.as_bytes(0).unwrap(), base.as_slice());
    });
    click("hdr-sdr-rendition", main);
    app.update(main, |app, cx| app.edit(cx, |photo| photo.set_param(Param::Highlights, 30.0)));
    settle(main);
    app.read_with(main, |app, _| {
        let next = app.preview.histogram.r.iter().rposition(|&count| count > 0).unwrap();
        assert!(next > last_bin);
    });
    click("hdr-preview-toggle", main);
    app.read_with(main, |app, _| assert_eq!(app.loupe.range.get(), Mode::Standard));
}

#[gpui::test]
fn viewing_aids_identify_the_sharper_frame_at_fit_and_follow_into_develop(cx: &mut TestAppContext) {
    use crate::app::LibraryView;
    use crate::catalog::{Catalog, Origin};
    use crate::view_aids::Scope;

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let sharp = image::RgbImage::from_fn(480, 320, |x, y| {
        let light = if (x / 16 + y / 16) % 2 == 0 { 32 } else { 226 };
        image::Rgb([light; 3])
    });
    let soft = image::imageops::blur(&sharp, 5.0);
    let mut photos: Vec<_> = Catalog::sample().photos().iter().take(2).cloned().collect();
    for (i, (photo, image)) in photos.iter_mut().zip([sharp, soft]).enumerate() {
        let path = dir.path().join(format!("focus-{i}.png"));
        image.save(&path).unwrap();
        photo.origin = Origin::File { path };
        photo.settings = Default::default();
    }
    let ids = (photos[0].id, photos[1].id);
    let catalog = Catalog::new("Focus check", photos, Vec::new(), 2);
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("focus.sqlite"), window, cx);
        app.prefs.set(&crate::settings::AID_SCOPE, Scope::Waveform);
        app.set_library_view(LibraryView::Compare, cx);
        app.review.compare = Some(ids);
        app
    });
    let click = |selector, main: &mut VisualTestContext| {
        let bounds = main.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
        main.simulate_click(bounds.center(), Modifiers::default());
        settle(main);
    };
    settle(main);
    click("viewing-aids", main);
    click("aid-peaking", main);
    for _ in 0..3 { settle(main); }
    let marks = |drawing: crate::view_aids::Drawing| {
        let overlay = drawing.overlay.expect("peaking raster");
        overlay.as_bytes(0).unwrap().chunks_exact(4).filter(|pixel| pixel[3] > 0).count()
    };
    app.read_with(main, |app, _| {
        assert!(app.review.view.is_none(), "comparison stays at Fit");
        let select = marks(app.review.pane_aids(0));
        let candidate = marks(app.review.pane_aids(1));
        assert!(select > 5_000 && select > 4 * candidate, "sharp={select}, soft={candidate}");
    });
    click("aid-thirds", main);
    app.update(main, |app, cx| app.set_module(Module::Develop, cx));
    for _ in 0..3 { settle(main); }
    app.read_with(main, |app, _| {
        assert_eq!(app.scope_view(), Scope::Waveform);
        assert!(app.loupe.aid_drawing.borrow().has_marks());
        assert_eq!(app.photo().settings, crate::imaging::Settings::default());
    });
    click("scope-choice", main);
    choose(0, 2, main);
    app.read_with(main, |app, _| assert_eq!(app.scope_view(), Scope::Parade));
    click("scope-choice", main);
    choose(0, 0, main);
    app.read_with(main, |app, _| assert_eq!(app.scope_view(), Scope::Histogram));
}

#[cfg(not(target_family = "wasm"))]
#[gpui::test]
fn photo_clipboard_shortcuts_render_and_import_into_an_empty_catalog(cx: &mut TestAppContext) {
    use crate::app::LibraryView;
    use crate::catalog::{Catalog, Origin};
    use crate::settings::CLIPBOARD_PRESET;
    use gpui_pre::{ClipboardEntry, ImageFormat};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("original.png");
    image::RgbImage::from_pixel(1200, 30, image::Rgb([47, 120, 203])).save(&source).unwrap();
    let mut photo = Catalog::sample().photos()[0].clone();
    photo.origin = Origin::File { path: source };
    photo.settings = Default::default();
    let catalog = Catalog::new("Source", vec![photo], Vec::new(), 1);
    let empty = dir.path().join("recipient.sqlite");
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("source.sqlite"), window, cx);
        app.prefs.set(&CLIPBOARD_PRESET, Some("Email".to_owned()));
        app.set_library_view(LibraryView::Loupe, cx);
        window.focus(&app.focus, cx);
        app
    });
    settle(main);

    for view in [Module::Library, Module::Develop] {
        app.update(main, |app, cx| app.set_module(view, cx));
        settle(main);
        main.update(|_, cx| cx.write_to_clipboard(gpui_pre::ClipboardItem::new_string("clear".into())));
        main.simulate_keystrokes("secondary-c");
        settle(main);
        let clipboard = main.update(|_, cx| cx.read_from_clipboard().unwrap());
        let [ClipboardEntry::Image(copied)] = clipboard.entries() else { panic!("expected a copied image") };
        assert_eq!(copied.format, ImageFormat::Jpeg);
        assert_eq!(image::load_from_memory(&copied.bytes).unwrap().width(), 1000);
    }

    app.update(main, |app, cx| app.open_catalog_at(empty.clone(), true, cx));
    settle(main);
    assert!(app.read_with(main, |app, _| app.catalog.photos().is_empty()));
    main.update(|window, cx| app.update(cx, |app, cx| window.focus(&app.focus, cx)));
    main.simulate_keystrokes("secondary-v");
    settle(main);
    let pasted = app.read_with(main, |app, _| {
        let [photo] = app.catalog.photos() else { panic!("expected one pasted photo") };
        let Origin::File { path } = &photo.origin else { panic!("expected a local photo") };
        path.clone()
    });
    assert_eq!(pasted.parent().unwrap(), dir.path().join("Clipboard"));
    assert_eq!(image::image_dimensions(&pasted).unwrap(), (1000, 25));
    app.read_with(main, |app, _| {
        let stored = crate::save::lock(app.db.as_ref().unwrap()).load().unwrap().unwrap();
        assert_eq!(stored.photos().len(), 1);
    });
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn save_a_copy_shortcut_renders_the_active_photo_at_the_chosen_path(cx: &mut TestAppContext) {
    use crate::catalog::{Catalog, Origin};
    use crate::settings::{SAVE_COPY_FOLDER, SAVE_COPY_FORMAT, SAVE_COPY_QUALITY};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let originals = dir.path().join("Originals");
    let copies = dir.path().join("Copies");
    std::fs::create_dir_all(&originals).unwrap();
    std::fs::create_dir_all(&copies).unwrap();
    let source = originals.join("scene.png");
    image::RgbImage::from_pixel(160, 90, image::Rgb([32, 64, 100])).save(&source).unwrap();
    let original_bytes = std::fs::read(&source).unwrap();
    let mut photo = Catalog::sample().photos()[0].clone();
    photo.name = "scene.png".into();
    photo.origin = Origin::File { path: source.clone() };
    photo.settings = Default::default();
    photo.set_param(Param::Exposure, 1.2);
    let catalog = Catalog::new("Source", vec![photo], Vec::new(), 1);
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("source.sqlite"), window, cx);
        app.set_module(Module::Develop, cx);
        window.focus(&app.focus, cx);
        app
    });
    settle(main);

    main.simulate_keystrokes("secondary-shift-s");
    assert!(main.did_prompt_for_new_path());
    let jpeg = originals.join("developed.jpg");
    main.simulate_new_path_selection(|folder| {
        assert_eq!(folder, originals);
        Some(jpeg.clone())
    });
    settle(main);
    let content = std::fs::read(&jpeg).unwrap();
    assert_eq!(image::guess_format(&content).unwrap(), image::ImageFormat::Jpeg);
    let photo = image::load_from_memory(&content).unwrap().to_rgb8();
    assert!(photo.get_pixel(20, 20)[1] > 64);
    assert_eq!(photo.dimensions(), (160, 90));

    app.update(main, |app, _| {
        app.prefs.set(&SAVE_COPY_FOLDER, Some(copies.clone()));
        app.prefs.set(&SAVE_COPY_FORMAT, Some("png".into()));
        app.prefs.set(&SAVE_COPY_QUALITY, Some(48));
    });
    main.simulate_keystrokes("secondary-shift-s");
    let png = copies.join("developed");
    main.simulate_new_path_selection(|folder| {
        assert_eq!(folder, copies);
        Some(png.clone())
    });
    settle(main);
    assert_eq!(image::image_dimensions(png.with_extension("png")).unwrap(), (160, 90));
    assert_eq!(std::fs::read(&source).unwrap(), original_bytes);
    assert_eq!(app.read_with(main, |app, _| app.catalog.photos().len()), 1);
}

#[cfg(not(target_family = "wasm"))]
#[gpui::test]
fn print_shortcut_opens_the_layout_and_saves_pdf(cx: &mut TestAppContext) {
    use crate::catalog::{Catalog, Origin};
    use crate::settings::{PRINT_MARGIN, PRINT_PAPER};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("scene.png");
    image::RgbImage::from_pixel(120, 90, image::Rgb([80, 134, 183])).save(&source).unwrap();
    let mut photo = Catalog::sample().photos()[0].clone();
    photo.origin = Origin::File { path: source };
    photo.settings = Default::default();
    let catalog = Catalog::new("Print test", vec![photo], Vec::new(), 1);
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("source.sqlite"), window, cx);
        app.prefs.set(&PRINT_PAPER, "legal".into());
        app.prefs.set(&PRINT_MARGIN, 15);
        window.focus(&app.focus, cx);
        app
    });
    settle(main);
    main.simulate_keystrokes("secondary-p");
    settle(main);
    assert!(app.read_with(main, |app, _| app.print_dialog.is_some()));
    let save = main.debug_bounds("print-save-pdf").expect("Save PDF button");
    main.simulate_click(save.center(), Modifiers::default());
    settle(main);
    assert!(main.did_prompt_for_new_path());
    let destination = dir.path().join("Print.pdf");
    main.simulate_new_path_selection(|_| Some(destination.clone()));
    settle(main);
    let bytes = std::fs::read(destination).unwrap();
    assert!(bytes.starts_with(b"%PDF-1.7"));
    assert!(bytes.windows(b"/MediaBox [0 0 612 1008]".len()).any(|b| b == b"/MediaBox [0 0 612 1008]"));
}

#[cfg(not(target_family = "wasm"))]
#[gpui::test]
fn annotate_tool_adds_text_and_an_embedded_image_in_develop(cx: &mut TestAppContext) {
    use crate::imaging::annotation::Kind;

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("logo.png");
    image::RgbaImage::from_pixel(16, 12, image::Rgba([34, 124, 190, 170])).save(&image).unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(crate::catalog::Catalog::sample(), dir.path().join("art.sqlite"), window, cx);
        app.set_module(Module::Develop, cx);
        app
    });
    settle(main);
    main.dispatch_action(crate::app::ToggleAnnotate);
    settle(main);
    let text = main.debug_bounds("annotate-add-text").expect("Annotate tool buttons");
    main.simulate_click(text.center(), Modifiers::default());
    settle(main);
    let field = main.debug_bounds("annotate-text").expect("Annotation text control");
    main.simulate_click(field.center(), Modifiers::default());
    main.simulate_keystrokes("secondary-a");
    main.simulate_input("Field Notes");
    settle(main);
    assert_eq!(app.read_with(main, |app, _| app.photo().settings.annotations.get()[0].text.clone()), "Field Notes");

    let add = main.debug_bounds("annotate-add-image").expect("Place Image");
    main.simulate_click(add.center(), Modifiers::default());
    settle(main);
    main.simulate_path_prompt_response(|_| Some(vec![image.clone()]));
    settle(main);
    let layers = app.read_with(main, |app, _| app.photo().settings.annotations.get());
    assert_eq!(layers.len(), 2);
    assert_eq!(layers[1].kind, Kind::Image);
    assert!(layers[1].image.is_some());
    std::fs::remove_file(image).unwrap();
    assert_eq!(layers[1].label(), "logo.png");
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn remove_background_command_opens_masks_and_shows_the_subject_cutout(cx: &mut TestAppContext) {
    use crate::imaging::detect::{Detect, Map};
    if !crate::imaging::detect::supported(&Detect::CutoutSubject) {
        return;
    }
    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let photo_path = dir.path().join("subject.png");
    image::RgbImage::from_pixel(112, 64, image::Rgb([60, 98, 147])).save(&photo_path).unwrap();
    let mut photo = crate::catalog::Catalog::sample().photos()[0].clone();
    photo.origin = crate::catalog::Origin::File { path: photo_path };
    photo.settings = Default::default();
    let catalog = crate::catalog::Catalog::new("Cutout", vec![photo], Vec::new(), 1);
    cx.update(crate::init);
    let (app, visual) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("cutout.laika"), window, cx);
        app.finder.detector = |what, _| {
            assert_eq!(*what, Detect::CutoutSubject);
            Ok(Map { width: 3, height: 1, data: vec![0, 128, 255] })
        };
        app
    });
    settle(visual);
    visual.dispatch_action(crate::app::RemoveBackground);
    settle(visual);
    assert!(visual.debug_bounds("cutout-controls").is_some());
    app.read_with(visual, |app, _| {
        assert_eq!(app.module, Module::Develop);
        assert!(app.masking.on);
        assert!(!app.masking.overlay);
        assert!(crate::imaging::cutout::active(&app.photo().settings));
        let set = app.photo().settings.masks.get();
        assert!(matches!(set.masks[0].components[0].shape,
            crate::imaging::masks::Shape::Detected { what: Detect::CutoutSubject, map: Some(_), .. }));
    });
    let blur = visual.debug_bounds("cutout-blur").unwrap().center();
    visual.simulate_click(blur, Modifiers::default());
    settle(visual);
    assert_eq!(app.read_with(visual, |app, _| app.photo().settings.cutout_background),
        crate::imaging::cutout::Background::Blur);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn second_window_follows_the_grid_and_can_hold_a_photo(cx: &mut TestAppContext) {
    use crate::{app::LibraryView, catalog::{Catalog, Flag, Origin}};
    let _guard = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut photos = Catalog::sample().photos()[..4].to_vec();
    for (i, photo) in photos.iter_mut().enumerate() {
        let path = dir.path().join(format!("capture-{i}.png"));
        image::RgbImage::from_pixel(96, 64, image::Rgb([30 * i as u8, 100, 120])).save(&path).unwrap();
        photo.origin = Origin::File { path };
    }
    let ids: Vec<_> = photos.iter().map(|photo| photo.id).collect();
    let catalog = Catalog::new("Two windows", photos, Vec::new(), 1);
    let path = dir.path().join("Two windows.laika");
    let mut db = crate::db::Db::open(&path).unwrap();
    db.save_all(&catalog).unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, path, window, cx);
        app.db = Some(std::sync::Arc::new(std::sync::Mutex::new(db)));
        app
    });
    app.update(main, |app, cx| {
        app.set_library_view(LibraryView::Grid, cx);
        app.select(ids[0], cx);
    });
    settle(main);
    main.update(|window, cx| window.focus(&app.read(cx).focus.clone(), cx));
    main.dispatch_action(crate::shortcuts::SecondWindow);
    settle(main);
    let handle = app.read_with(main, |app, _| app.second_handle().expect("second window"));
    let mut second = VisualTestContext::from_window(*handle, main);
    let shown = |id, cx: &mut VisualTestContext| cx.debug_bounds(name(format!("second-photo-{id}"))).is_some();
    let click = |selector, cx: &mut VisualTestContext| {
        settle(cx);
        let center = cx.debug_bounds(selector).expect(selector).center();
        cx.simulate_click(center, Modifiers::default());
        settle(cx);
    };
    settle(&mut second);
    assert!(shown(ids[0], &mut second));
    app.update(main, |app, cx| {
        for &id in &ids[1..] {
            app.select(id, cx);
            app.set_flag(Flag::Picked, cx);
        }
    });
    settle(&mut second);
    assert!(shown(ids[3], &mut second));
    assert!(!shown(ids[0], &mut second));
    for _ in 0..6 {
        settle(&mut second);
        if second.debug_bounds(name(format!("second-preview-{}", ids[3]))).is_some() { break; }
    }
    assert!(second.debug_bounds(name(format!("second-preview-{}", ids[3]))).is_some());
    click("second-lock", &mut second);
    app.update(main, |app, cx| app.select(ids[0], cx));
    settle(&mut second);
    assert!(shown(ids[3], &mut second));
    click("second-lock", &mut second);
    assert!(shown(ids[0], &mut second));

    click("second-mode-grid", &mut second);
    assert!(ids.iter().all(|&id| shown(id, &mut second)));
    click(name(format!("second-photo-{}", ids[1])), &mut second);
    assert_eq!(app.read_with(main, |app, _| app.selected), ids[1]);
    click("second-mode-compare", &mut second);
    assert!(shown(ids[0], &mut second) || shown(ids[2], &mut second));
    assert!(shown(ids[1], &mut second));
    app.update(main, |app, cx| app.select_all(cx));
    click("second-mode-survey", &mut second);
    assert!(ids.iter().all(|&id| shown(id, &mut second)));
    app.update(main, |app, _| {
        assert_eq!(app.library_view, LibraryView::Grid);
        assert_eq!(app.ui_state()["second_window"]["mode"], "survey");
        assert!(app.ui_state()["second_window"]["display"].is_string());
        app.flush_blocking().unwrap();
    });
    app.update(main, |app, cx| { app.close_second_window(cx); });
    settle(main);
    assert!(app.read_with(main, |app, _| app.second_handle().is_none()));
    main.dispatch_action(crate::shortcuts::SecondWindow);
    settle(main);
    let handle = app.read_with(main, |app, _| app.second_handle().expect("reopened window"));
    let mut second = VisualTestContext::from_window(*handle, main);
    settle(&mut second);
    assert!(ids.iter().all(|&id| shown(id, &mut second)));
    let remembered = app.read_with(main, |app, _| app.ui_state()["second_window"]["display"].clone());
    handle.update(&mut second, |view, _, _| view.simulate_disconnected_display()).unwrap();
    second.executor().advance_clock(std::time::Duration::from_secs(2));
    settle(main);
    app.read_with(main, |app, _| {
        assert!(app.second_handle().is_none());
        assert_eq!(app.ui_state()["second_window"]["display"], remembered);
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn plugin_permission_prompt_run_panel_field_and_revoke(cx: &mut TestAppContext) {
    use crate::{
        catalog::Catalog,
        db::Db,
        settings::{PLUGIN_NETWORK, PLUGINS, Prefs},
    };

    let _guard = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("preferences.json");
    let path = dir.path().join("Studio.laika");
    let sample = Catalog::sample();
    let catalog = Catalog::new("Studio", sample.photos()[..1].to_vec(), Vec::new(), 1);
    let package = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/plugins/review-status");
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_preference_file(catalog, path.clone(), store.clone(), window, cx)
    });
    app.update(main, |app, cx| {
        app.set_module(Module::Library, cx);
        app.open_settings_at(PLUGIN_NETWORK.definition.id, cx);
    });
    settle(main);
    let handle = app.read_with(main, |app, _| app.preferences.unwrap());
    let mut settings = VisualTestContext::from_window(*handle, main);
    settle(&mut settings);
    let choose = |settings: &mut VisualTestContext| {
        let install = settings.debug_bounds("plugin-install").unwrap().center();
        settings.simulate_click(install, Modifiers::default());
        settle(settings);
        settings.simulate_path_prompt_response(|options| {
            assert!(options.directories);
            Some(vec![package.clone()])
        });
        settle(settings);
    };
    choose(&mut settings);
    settings.simulate_prompt_answer("Cancel");
    settle(&mut settings);
    assert!(Prefs::load(&store).get(&PLUGINS).entries().is_empty());
    choose(&mut settings);
    settings.simulate_prompt_answer("Approve and Install");
    settle(&mut settings);
    let id = "example.review-status";
    assert!(Prefs::load(&store).get(&PLUGINS).get(id).unwrap().enabled);
    assert!(!Prefs::load(&store).value(&PLUGIN_NETWORK));

    let run = settings.debug_bounds("plugin-run-example.review-status").unwrap().center();
    settings.simulate_click(run, Modifiers::default());
    settle(main);
    app.read_with(main, |app, _| {
        assert_eq!(
            app.photo().plugin_fields.get(id),
            Some(&("Review status".into(), "Ready for review".into()))
        );
        let (mut db, _) = Db::create(&path, "Studio").unwrap();
        db.save_all(&app.catalog).unwrap();
        let read_back = db.load().unwrap().unwrap();
        assert_eq!(read_back.photo(app.photo().id).plugin_fields, app.photo().plugin_fields);
    });
    assert!(main.debug_bounds("metadata-plugin-example.review-status").is_some());

    settle(&mut settings);
    let revoke = settings.debug_bounds("plugin-revoke-example.review-status").unwrap().center();
    settings.simulate_click(revoke, Modifiers::default());
    settle(&mut settings);
    assert!(!Prefs::load(&store).get(&PLUGINS).get(id).unwrap().enabled);
    settings.simulate_keystrokes("secondary-w");
    settle(main);
    main.update(|window, cx| window.focus(&app.read(cx).focus.clone(), cx));
    main.simulate_keystrokes("secondary-z");
    settle(main);
    assert!(app.read_with(main, |app, _| app.photo().plugin_fields.is_empty()));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn clip_adjustments_are_previewed_persisted_and_undoable(cx: &mut TestAppContext) {
    use crate::{catalog::{Catalog, Origin}, db::Db};

    let _guard = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Clip.mov");
    if !crate::video::test_clip(&path) { return }
    let (info, _) = crate::video::probe(&path).unwrap();
    let mut clip = Catalog::sample().photos()[0].clone();
    clip.name = "Clip.mov".into();
    clip.exif.video = Some(info);
    clip.origin = Origin::File { path };
    let catalog = Catalog::new("Clips", vec![clip], Vec::new(), 1);
    let database = dir.path().join("Clips.laika");
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(catalog, database.clone(), window, cx)
    });
    app.update(main, |app, cx| app.set_module(Module::Develop, cx));
    settle(main);
    assert!(main.debug_bounds("video-adjustments").is_some());
    app.update(main, |app, cx| app.trim_video(500..1800, cx));
    settle(main);

    let playhead = main.debug_bounds("video-playhead").unwrap();
    main.simulate_click(point(playhead.origin.x + playhead.size.width * 0.83, playhead.center().y), Modifiers::default());
    settle(main);
    let position = app.read_with(main, |app, _| app.video_loupe.as_ref().unwrap().test_state().1);
    assert!(position > 1800);

    let slider = main.debug_bounds("video-grade-exposure").unwrap();
    main.simulate_click(point(slider.origin.x + slider.size.width * 0.61, slider.center().y), Modifiers::default());
    settle(main);
    app.read_with(main, |app, _| {
        assert!(app.photo().clip_edit.grade.get(2) > 0.25);
        let (_, actual, range) = app.video_loupe.as_ref().unwrap().test_state();
        assert_eq!((actual, range), (position, 500..1800));
        let (mut db, _) = Db::create(&database, "Clips").unwrap();
        db.save_all(&app.catalog).unwrap();
        let restored = db.load().unwrap().unwrap();
        assert_eq!(restored.photo(app.selected).clip_edit, app.photo().clip_edit);
    });
    main.update(|window, cx| window.focus(&app.read(cx).focus.clone(), cx));
    main.simulate_keystrokes("secondary-z");
    settle(main);
    app.read_with(main, |app, _| {
        assert_eq!(app.photo().clip_edit.grade, crate::video::Grade::default());
        assert_eq!(app.photo().clip_edit.range(info), 500..1800);
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn grid_scrubs_a_motion_stack_and_slideshow_plays_the_trimmed_clip(cx: &mut TestAppContext) {
    use std::time::Duration;
    use crate::{app::{LibraryView, Sort}, catalog::{Catalog, Origin}, db::Db};

    let _guard = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let movie = dir.path().join("01-live.mov");
    if !crate::video::test_clip(&movie) {
        return;
    }
    let (mut info, _) = crate::video::probe(&movie).unwrap();
    info.audio = false;
    let sample = Catalog::sample();
    let mut clip = sample.photos()[0].clone();
    clip.id = 1;
    clip.name = "01-live.mov".into();
    clip.exif.video = Some(info);
    clip.origin = Origin::File { path: movie };
    clip.clip_edit.trim = Some([500, 1550]);
    let still = |id: usize, name: &str| {
        let path = dir.path().join(name);
        image::RgbImage::from_pixel(48, 32, image::Rgb([80, 134, 183])).save(&path).unwrap();
        let mut photo = sample.photos()[id].clone();
        photo.id = id;
        photo.name = name.into();
        photo.origin = Origin::File { path };
        photo
    };
    let still_photo = still(0, "01-live.jpg");
    let next = still(2, "02-still.jpg");
    let mut catalog = Catalog::new("Motion", vec![clip, still_photo, next], Vec::new(), 1);
    assert!(catalog.stacks.pair_motion(0, 1, true));
    let path = dir.path().join("Motion.laika");
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, path.clone(), window, cx);
        app.sort = Sort::FileName;
        app.set_library_view(LibraryView::Grid, cx);
        window.focus(&app.focus, cx);
        app
    });
    settle(main);
    let tile = main.debug_bounds("grid-image-compact-0").or_else(|| main.debug_bounds("grid-image-expanded-0")).unwrap();
    let hover = |main: &mut VisualTestContext, fraction: f32| {
        main.simulate_mouse_move(point(tile.left() + tile.size.width * fraction, tile.center().y), None, Modifiers::default());
        settle(main);
        main.executor().advance_clock(Duration::from_millis(90));
        settle(main);
    };
    hover(main, 0.25);
    let first = app.read_with(main, |app, _| app.grid_scrub_image(0).unwrap().0);
    assert!((700..850).contains(&first), "{first}");
    hover(main, 0.75);
    let second = app.read_with(main, |app, _| app.grid_scrub_image(0).unwrap().0);
    assert!(second > first + 400, "{first} -> {second}");
    main.simulate_mouse_move(point(px(4.), px(4.)), None, Modifiers::default());
    settle(main);
    assert!(app.read_with(main, |app, _| app.grid_scrub_image(0).is_none()));

    app.update(main, |app, cx| {
        app.toggle_stack(0, cx);
        app.select(1, cx);
        app.set_library_view(LibraryView::Loupe, cx);
    });
    settle(main);
    app.update(main, |app, cx| app.set_video_poster(Some(1100), cx));
    app.read_with(main, |app, _| {
        let (mut db, _) = Db::create(&path, "Motion").unwrap();
        db.save_all(&app.catalog).unwrap();
        let from_disk = db.load().unwrap().unwrap();
        assert_eq!(from_disk.photo(1).clip_edit.poster_time(info), 1100);
    });

    app.update(main, |app, cx| {
        app.set_library_view(LibraryView::Grid, cx);
        app.open_slideshow(cx);
    });
    settle(main);
    let play = main.debug_bounds("slideshow-play").expect("Play Slideshow button");
    main.simulate_click(play.center(), Modifiers::default());
    settle(main);
    let handle = app.read_with(main, |app, _| app.slideshow_window.unwrap());
    let player = &mut VisualTestContext::from_window(*handle, main);
    let displayed = |player: &mut VisualTestContext| {
        handle.update(player, |player, _, _| player.displayed_slide().map(|(name, _)| name.to_owned())).unwrap()
    };
    settle(player);
    assert_eq!(displayed(player).as_deref(), Some("01-live.jpg"));
    player.simulate_keystrokes("right");
    settle(player);
    let advance = |player: &mut VisualTestContext| {
        std::thread::sleep(Duration::from_millis(30));
        player.executor().advance_clock(Duration::from_millis(40));
        settle(player);
    };
    let position = |player: &mut VisualTestContext| handle.update(player, |player, _, _| player.clip_position()).unwrap();
    for _ in 0..25 {
        advance(player);
        if position(player).is_some_and(|ms| ms >= 575) { break }
    }
    let before = position(player).unwrap_or_else(|| panic!("expected a trimmed frame, displayed {:?}", displayed(player)));
    assert!((575..1550).contains(&before));
    player.simulate_keystrokes("space");
    settle(player);
    let paused = position(player).unwrap();
    for _ in 0..4 { advance(player); }
    assert_eq!(position(player), Some(paused));
    player.simulate_keystrokes("space");
    settle(player);
    for _ in 0..55 {
        advance(player);
        if displayed(player).as_deref() == Some("02-still.jpg") { break }
    }
    assert_eq!(displayed(player).as_deref(), Some("02-still.jpg"));
    player.simulate_keystrokes("escape");
    main.run_until_parked();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn ffmpeg_setup_is_available_in_loupe_and_respects_work_offline(cx: &mut TestAppContext) {
    use crate::{app::LibraryView, catalog::{Catalog, Origin}, video::{Info, availability::INSTALL_URL}};

    let _guard = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut clip = Catalog::sample().photos()[0].clone();
    clip.name = "Clip.mov".into();
    clip.exif.video = Some(Info { width: 160, height: 90, duration_ms: 1200, audio: true });
    clip.origin = Origin::File { path: dir.path().join("Clip.mov") };
    let catalog = Catalog::new("Video setup", vec![clip], Vec::new(), 1);
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(catalog, dir.path().join("Catalog.laika"), window, cx)
    });
    settle(main);
    app.update(main, |app, cx| {
        app.video_availability.simulate_missing();
        app.set_library_view(LibraryView::Loupe, cx);
        app.set_work_offline(true, cx);
    });
    settle(main);
    assert!(main.debug_bounds("ffmpeg-status").is_some());
    assert!(main.debug_bounds("ffmpeg-check-again").is_some());
    let get = main.debug_bounds("ffmpeg-get").unwrap().center();
    main.simulate_click(get, Modifiers::default());
    settle(main);
    assert!(main.opened_url().is_none());
    app.update(main, |app, cx| app.set_work_offline(false, cx));
    settle(main);
    let get = main.debug_bounds("ffmpeg-get").unwrap().center();
    main.simulate_click(get, Modifiers::default());
    settle(main);
    assert_eq!(main.opened_url().as_deref(), Some(INSTALL_URL));
    let retry = main.debug_bounds("ffmpeg-check-again").unwrap().center();
    main.simulate_click(retry, Modifiers::default());
    settle(main);
    if std::process::Command::new("ffmpeg").arg("-version").output().is_ok_and(|output| output.status.success()) {
        assert!(!app.read_with(main, |app, _| app.video_availability.missing(crate::video::Tool::Ffmpeg)));
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn photo_backlog_relative_adjustment_undoes_the_entire_selection(cx: &mut TestAppContext) {
    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let catalog = crate::catalog::Catalog::sample();
    let ids: Vec<_> = catalog.photos().iter().take(3).map(|photo| photo.id).collect();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(catalog, dir.path().join("catalog.sqlite"), window, cx)
    });
    let amounts = [-0.70, 0.40, 4.90];
    app.update(main, |app, cx| {
        app.set_module(Module::Develop, cx);
        app.select(ids[0], cx);
        app.selection.select_all(&ids);
        for (&id, exposure) in ids.iter().zip(amounts) {
            app.catalog.photo_mut(id).settings.set(Param::Exposure, exposure);
        }
        app.toggle_auto_sync(cx);
        app.run_auto_sync(cx);
        app.adjust_by(&ids, &[(Param::Exposure, 0.30)], cx);
        app.run_auto_sync(cx);
        for (&id, expected) in ids.iter().zip([-0.40, 0.70, 5.0]) {
            assert!((app.catalog.photo(id).settings.get(Param::Exposure) - expected).abs() < 0.001);
        }
        app.undo(cx);
        for (&id, expected) in ids.iter().zip(amounts) {
            assert_eq!(app.catalog.photo(id).settings.get(Param::Exposure), expected);
        }
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn photo_backlog_bulk_masks_retry_offline_photos_without_selecting_them(cx: &mut TestAppContext) {
    use crate::catalog::{Catalog, Origin};
    use crate::imaging::detect::Detect;
    use crate::imaging::masks::{Blend, Component, MaskSet, Masks, Shape, tests::mask};
    use crate::mask_finder::{flat_map, has_unresolved_masks};

    let _catalog_window = CATALOG_WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let sample = Catalog::sample();
    let photos = (0..30).map(|id| {
        let path = dir.path().join(format!("{id}.png"));
        if id != 28 {
            image::RgbImage::from_pixel(32, 24, image::Rgb([50, 100, 150])).save(&path).unwrap();
        }
        let mut photo = sample.photos()[0].clone();
        photo.id = id;
        photo.name = format!("{id}.png");
        photo.origin = Origin::File { path };
        photo.settings = Default::default();
        let what = if id == 29 { Detect::Subject } else { Detect::Sky };
        photo.settings.masks = MaskSet::of(Masks { masks: vec![mask("Detect", vec![Component {
            shape: Shape::Detected { what, map: None, of: String::new() },
            blend: Blend::Add, invert: false,
        }], &[])] });
        photo
    }).collect();
    let catalog = Catalog::new("Batch masks", photos, Vec::new(), 30);
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        let mut app = Laika::with_test_catalog(catalog, dir.path().join("catalog.sqlite"), window, cx);
        app.finder.detector = |kind, _| match kind {
            Detect::Sky => Ok(flat_map(8, 6, 200)),
            _ => Err("Detector unavailable".into()),
        };
        app
    });
    let active = app.read_with(main, |app, _| app.selected);
    app.update(main, |app, cx| app.update_masks((0..30).collect(), cx));
    let wait = |main: &mut VisualTestContext| {
        for _ in 0..100 {
            settle(main);
            if !app.read_with(main, |app, _| app.mask_search_running()) { break; }
            main.executor().advance_clock(std::time::Duration::from_millis(100));
        }
    };
    let pending = |main: &mut VisualTestContext| app.read_with(main, |app, _| {
        app.catalog.photos().iter().filter(|photo| has_unresolved_masks(photo)).map(|p| p.id).collect::<Vec<_>>()
    });
    wait(main);
    assert_eq!(pending(main), vec![28, 29]);
    image::RgbImage::from_pixel(32, 24, image::Rgb([50, 100, 150])).save(dir.path().join("28.png")).unwrap();
    app.update(main, |app, cx| app.retry_failed_masks(cx));
    wait(main);
    assert_eq!(pending(main), vec![29]);
    assert_eq!(app.read_with(main, |app, _| app.selected), active);
}
