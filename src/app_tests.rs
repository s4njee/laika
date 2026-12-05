//! Headless tests that drive the whole app in a GPUI test window: the flows that hang off
//! right-click menus, which need a real pointer to try by hand.
//!
//! One test owns `LAIKA_CATALOG` (the environment is shared by every test thread), so
//! everything runs from a single `#[gpui::test]`.

use gpui_pre::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};

use crate::app::{Module, Laika};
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

#[gpui::test]
fn panels_and_their_right_click_menus(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("laika-app-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: this is the only test that reads or writes this variable.
    unsafe { std::env::set_var("LAIKA_CATALOG", dir.join("catalog.sqlite")) };
    cx.update(crate::init);
    let (app, cx) = cx.add_window_view(|window, cx| Laika::new(window, cx));
    app.update(cx, |app, cx| {
        app.add_sample_shoot(cx);
        app.set_module(Module::Develop, cx);
    });
    settle(cx);
    assert!(app.read_with(cx, |app, _| app.has_photos()));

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
    cx.simulate_keystrokes("cmd-'");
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
        app.click_photo(master, Modifiers { platform: true, ..Default::default() }, cx);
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
    assert_eq!(items, ["copy", "edit-in", "reference"]);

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
    let check = cx.debug_bounds("transform-constrain").expect("Constrain crop");
    assert!(settings_of(&app, cx).crop.is_full());
    cx.simulate_click(point(check.origin.x + px(8.0), check.center().y), Modifiers::default());
    settle(cx);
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
    cx.simulate_keystrokes("cmd-shift-u");
    settle(cx);
    assert_eq!(last_step(&app, cx), ("White balance".to_string(), "Auto".to_string()));
    let auto = settings_of(&app, cx);
    assert!(steps(&app, cx) == before + 1 && auto.get(Param::Temp) < 34.0, "Auto took warmth off: {}", auto.get(Param::Temp));
    assert_eq!(auto.with(&[(Param::Temp, 34.0), (Param::Tint, -16.0)]), with_cast, "only Temp and Tint moved");
    cx.simulate_keystrokes("cmd-u");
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
        assert!(app.preview_error.as_ref().is_some_and(|e| e.contains("frame.jpg isn't on this Mac")), "{:?}", app.preview_error);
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
    cx.simulate_keystrokes("cmd-l");
    settle(cx);
    assert_eq!(shown_ids(&app, cx), everything);
    cx.simulate_keystrokes("cmd-l");
    settle(cx);
    assert_eq!(app.read_with(cx, |app, _| app.filter.clone()), example);
    // ⌘F is the Text mode, and what is typed narrows by it.
    click("filter-none", cx);
    cx.simulate_keystrokes("cmd-f");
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
    cx.simulate_keystrokes("cmd-n");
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
    choose(0, 5, cx);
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
            cx.simulate_keystrokes("cmd-a");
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
        // A shoot on disk: two photos in a folder and one in a folder under it.
        let root = dir.join("folders-test");
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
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
            assert!(app.photo_menu(fol_ids[2]).iter().any(|item| item.id == "finder"));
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

        // A thumbnail's menu pins that photo; the menu's last item, so the others keep their places.
        right_click(format!("filmstrip-{}", ref_ids[1]), cx);
        let last = app.read_with(cx, |app, _| {
            let items = app.photo_menu(ref_ids[1]);
            assert_eq!(items.last().map(|item| item.id.to_string()), Some("reference".to_string()));
            items.len() - 1
        });
        choose(0, last, cx);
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
            let db = crate::db::Db::open(&app.catalog_path).unwrap();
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
        cx.simulate_keystrokes("cmd-e");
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
        assert_eq!(crate::imaging::macos::dimensions(&tiff), Some((120, 80)));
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
            cx.simulate_keystrokes("cmd-z");
        }
        mask_settle(cx);
        assert_eq!(masks_of(cx).masks.len(), 2, "three steps back there are two masks");
        assert_eq!(app.read_with(cx, |app, _| app.selected_mask()), Some(1), "the selection lets go of a mask that is gone");
        assert_eq!(pixel_at(ground, cx), plain[2]);
        for _ in 0..3 {
            cx.simulate_keystrokes("cmd-shift-z");
        }
        mask_settle(cx);
        assert_eq!(masks_of(cx), masks_now);
        // …and a restart: the catalog file holds them, for the photo and for its history.
        app.update(cx, |app, cx| app.save_now(cx));
        mask_settle(cx);
        app.read_with(cx, |app, _| {
            let stored = crate::db::Db::open(&app.catalog_path).unwrap().load().unwrap().unwrap();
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
                        Detect::Subject => subject(x, y),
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
        cx.simulate_keystrokes("cmd-z");
        cx.simulate_keystrokes("cmd-shift-z");
        find_settle(cx);
        assert_eq!(app.read_with(cx, |app, _| (*app.masks()).clone()), masks_now);
        app.update(cx, |app, cx| app.save_now(cx));
        find_settle(cx);
        app.read_with(cx, |app, _| {
            let stored = crate::db::Db::open(&app.catalog_path).unwrap().load().unwrap().unwrap();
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
        let file = root.canonicalize().unwrap().join("patches.png");
        let chart = Rgb16::from_fn(120, 80, |x, _| if x < 60 { image::Rgb([65535, 0, 0]) } else { image::Rgb([234 * 257, 51 * 257, 35 * 257]) });
        let encoding = Encoding {
            format: Format::Png,
            quality: 1.0,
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
            app.use_proof_profile(std::path::Path::new("/System/Library/ColorSync/Profiles/Display P3.icc"), cx);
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
            app.use_proof_profile(std::path::Path::new("/System/Library/ColorSync/Profiles/sRGB Profile.icc"), cx);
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

    // Let the app finish saving before its catalog folder goes.
    app.update(cx, |app, cx| app.save_now(cx));
    settle(cx);
    drop(app);
    std::fs::remove_dir_all(dir).ok();
}
