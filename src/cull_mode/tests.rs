use gpui_pre::{Entity, TestAppContext, VisualTestContext};

use crate::{
    capture_time::CaptureTime,
    catalog::{Catalog, Origin},
    library_behavior::Advance,
    settings::AUTO_ADVANCE,
};

use super::*;

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
}

fn shoot(
    cx: &mut TestAppContext,
    directory: &std::path::Path,
    times: &[Option<i64>],
    stack: Option<Vec<PhotoId>>,
) -> (Entity<Laika>, VisualTestContext) {
    let file = directory.join("preview.jpg");
    image::RgbImage::from_fn(560, 420, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, 96])
    })
    .save(&file)
    .unwrap();
    let sample = Catalog::sample().photos()[0].clone();
    let photos = times
        .iter()
        .enumerate()
        .map(|(index, &time)| {
            let mut photo = sample.clone();
            photo.id = index + 1;
            photo.origin = Origin::File { path: file.clone() };
            photo.name = format!("{:04}.jpg", photo.id);
            photo.flag = Flag::Unflagged;
            photo.rating = 0;
            photo.label.clear();
            photo.history.truncate(1);
            photo.history_cursor = 0;
            photo.set_capture_time(
                time.and_then(|time| CaptureTime::from_local_seconds(time, None)),
            );
            photo
        })
        .collect();
    let mut catalog = Catalog::new("Cull test", photos, vec![], 1);
    if let Some(stack) = stack {
        catalog.stacks = crate::stacks::Stacks::from_json(
            &serde_json::json!([{ "photos": stack, "expanded": false }]),
            |id| catalog.contains(id),
        );
    }
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(catalog, directory.join("catalog.sqlite"), window, cx)
    });
    app.update(main, |app, cx| {
        app.set_library_view(LibraryView::Grid, cx);
        app.prefs.set(&AUTO_ADVANCE, Advance::Always);
    });
    main.update(|window, cx| window.focus(&app.read(cx).focus.clone(), cx));
    draw(main);
    (app, main.clone())
}

#[gpui::test]
fn cull_mode_reviews_500_frames_and_undoes_each_keyboard_decision(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let (app, mut main) = shoot(cx, directory.path(), &[None; 500], None);
    app.update(&mut main, |app, cx| {
        app.set_filter(
            LibraryFilter {
                attribute_on: true,
                flags: [false, true, false],
                ..LibraryFilter::default()
            },
            cx,
        );
    });
    main.simulate_keystrokes("shift-c");
    draw(&mut main);
    assert!(main.debug_bounds("cull-mode").is_some());

    // Decisions remove the active frames from the original filter. The queue stays stable.
    main.simulate_keystrokes("p x ".repeat(250).trim_end());
    app.read_with(&main, |app, _| {
        let session = app.cull_mode.session.as_ref().unwrap();
        assert_eq!(session.cursor, 499);
        let counts = app.cull_counts(session);
        assert_eq!(
            (counts.kept, counts.rejected, counts.undecided),
            (250, 250, 0)
        );
    });
    main.simulate_keystrokes("secondary-z ".repeat(500).trim_end());
    app.read_with(&main, |app, _| {
        let counts = app.cull_counts(app.cull_mode.session.as_ref().unwrap());
        assert_eq!(
            (counts.kept, counts.rejected, counts.undecided),
            (0, 0, 500)
        );
        assert!(!app.can_undo());
    });
    main.simulate_keystrokes("secondary-shift-z secondary-shift-z escape");
    draw(&mut main);
    assert!(main.debug_bounds("cull-summary").is_some());
    main.simulate_keystrokes("r");
    draw(&mut main);
    app.read_with(&main, |app, _| {
        assert!(app.cull_mode.session.is_none());
        assert_eq!(app.library_view, LibraryView::Grid);
        assert_eq!(app.filter.flags, [false, false, true]);
        assert_eq!(app.visible_photos(), [2]);
    });
}

#[gpui::test]
fn cull_mode_compares_bursts_and_stacks_then_stacks_remainders(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let (app, mut main) = shoot(
        cx,
        directory.path(),
        &[Some(0), Some(1), Some(3), Some(15), Some(21), None],
        Some(vec![4, 5]),
    );
    app.update(&mut main, |app, cx| {
        app.change_catalog_preferences(cx, |prefs| {
            prefs.set(&crate::settings::RATE_FLAG_STACK, true)
        });
        app.select(1, cx);
    });
    main.simulate_keystrokes("shift-c");
    draw(&mut main);
    for name in ["cull-frame-1", "cull-frame-2", "cull-frame-3"] {
        assert!(main.debug_bounds(name).is_some(), "expected {name}");
    }
    main.simulate_keystrokes("right f");
    draw(&mut main);
    app.read_with(&main, |app, _| {
        let session = app.cull_mode.session.as_ref().unwrap();
        assert_eq!(session.cursor, 1);
        assert!(session.show_focus);
        assert_eq!(app.cull_mode.focus.ready_size(), Some((224, 224)));
    });

    main.simulate_keystrokes("enter");
    draw(&mut main);
    assert!(main.debug_bounds("cull-frame-4").is_some());
    assert!(
        main.debug_bounds("cull-frame-5").is_some(),
        "a collapsed member is visible"
    );
    app.read_with(&main, |app, _| {
        let flag = |id| app.catalog.photo(id).flag;
        assert_eq!(
            (flag(1), flag(2), flag(3)),
            (Flag::Rejected, Flag::Picked, Flag::Rejected)
        );
        assert!(
            app.catalog.stacks.containing(2).is_none(),
            "review groups are temporary"
        );
    });
    main.simulate_keystrokes("secondary-z");
    app.read_with(&main, |app, _| {
        assert!(
            app.catalog
                .photos()
                .iter()
                .all(|p| p.flag == Flag::Unflagged)
        )
    });
    main.simulate_keystrokes("secondary-shift-z 4 6 p");
    app.read_with(&main, |app, _| {
        assert_eq!(app.catalog.photo(4).rating, 4);
        assert_eq!(app.catalog.photo(5).label, app.catalog.label_names[0]);
        assert!(app.catalog.photo(6).picked());
        assert!(!app.catalog.photo(4).picked());
        assert_eq!(
            app.catalog.photo(5).rating,
            0,
            "Cull Mode rates one frame even in a stack"
        );
    });
    main.simulate_keystrokes("escape");
    draw(&mut main);
    main.simulate_keystrokes("s");
    draw(&mut main);
    app.read_with(&main, |app, _| {
        assert!(app.cull_mode.session.is_none());
        assert_eq!(app.catalog.stacks.containing(1).unwrap().members, [1, 3]);
        assert_eq!(app.catalog.stacks.containing(4).unwrap().members, [4, 5]);
        assert!(app.catalog.stacks.containing(2).is_none());
    });
    main.simulate_keystrokes("secondary-z");
    app.read_with(&main, |app, _| {
        assert!(app.catalog.stacks.containing(1).is_none());
        assert_eq!(app.catalog.stacks.containing(4).unwrap().members, [4, 5]);
    });
}
