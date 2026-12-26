use std::{path::Path, sync::atomic::Ordering::Relaxed};

use gpui_pre::{Keystroke, TestAppContext, VisualTestContext};

use crate::{
    app::{Laika, LibraryView},
    catalog::{Catalog, Origin, Source},
    export,
    imaging::{Param, Settings},
    presets::{DevelopPreset, PresetStore},
    settings::{self, ACTION_HOOKS, ACTIONS},
    shortcuts::Platform,
    sync_settings::Group,
};

use super::*;

fn action(name: &str, steps: Vec<Step>) -> Workflow {
    Workflow {
        id: uuid::Uuid::new_v4().to_string(),
        name: name.into(),
        steps,
        shortcut: None,
    }
}

fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
}

#[gpui::test]
fn action_shortcut_delivers_200_photos_in_one_job_and_one_undo(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let source_file = temp.path().join("source.png");
    image::RgbImage::from_pixel(64, 48, image::Rgb([88, 119, 54]))
        .save(&source_file)
        .unwrap();
    let output = temp.path().join("Delivery");
    let template = Catalog::sample().photos()[0].clone();
    let photos = (1usize..=200)
        .map(|id| {
            let mut photo = template.clone();
            photo.id = id;
            photo.name = format!("Frame-{id:03}.png");
            photo.settings = Settings::default();
            photo.keywords.clear();
            photo.origin = Origin::File {
                path: source_file.clone(),
            };
            photo
        })
        .collect();
    let mut catalog = Catalog::new("Studio", photos, Vec::new(), 1);
    let from = catalog.create_collection("Inbox", None, false, None);
    let to = catalog.create_collection("Delivered", None, false, None);
    catalog.add_to_collection(&from, &(1..=200).collect::<Vec<_>>());
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(catalog, temp.path().join("Studio.laika"), window, cx)
    });
    let chord = "secondary-alt-shift-9";
    app.update(main, |app, cx| {
        let preset = app.presets.add(DevelopPreset::capture(
            "Delivery tone",
            "Studio",
            &Settings::default().with(&[(Param::Exposure, 0.75)]),
            None,
            &[Group::Tone],
        ));
        let mut flow = action(
            "Deliver photos",
            vec![
                Step::Develop { preset },
                Step::Keyword {
                    keyword: "Delivered".into(),
                },
                Step::Export {
                    preset: "Web 2048".into(),
                    folder: Some(output.clone()),
                },
                Step::Move {
                    collection: "Delivered".into(),
                },
            ],
        );
        flow.shortcut = Binding::record(&Keystroke::parse(chord).unwrap(), Platform::CURRENT);
        assert!(flow.shortcut.is_some());
        assert!(app.change_preferences(cx, |prefs| prefs.set(
            &ACTIONS,
            Library {
                entries: vec![flow]
            }
        )));
        app.set_library_view(LibraryView::Grid, cx);
        app.set_source(Source::Collection(from.clone()), cx);
        app.select_all(cx);
    });
    main.update(|window, cx| window.focus(&app.read(cx).focus.clone(), cx));
    settle(main);
    main.simulate_keystrokes(chord);
    settle(main);
    app.read_with(main, |app, _| {
        assert_eq!(
            app.activity.completed_summaries("Action: Deliver photos"),
            ["Action: Deliver photos completed on 200 photos · 200 files written."]
        );
        assert_eq!(app.catalog.collection(&from).unwrap().members.len(), 0);
        assert_eq!(app.catalog.collection(&to).unwrap().members.len(), 200);
        assert!(app.catalog.photos().iter().all(|photo| {
            photo.keywords == ["Delivered"] && photo.settings.get(Param::Exposure) == 0.75
        }));
    });
    assert_eq!(output.read_dir().unwrap().count(), 200);
    let packet = crate::ingest::probe(&output.join("Frame-001.jpg"))
        .unwrap()
        .xmp
        .unwrap();
    assert_eq!(packet.keywords, ["Delivered"]);

    main.simulate_keystrokes("secondary-z");
    settle(main);
    app.read_with(main, |app, _| {
        assert_eq!(app.catalog.collection(&from).unwrap().members.len(), 200);
        assert!(app.catalog.collection(&to).unwrap().members.is_empty());
        assert!(
            app.catalog
                .photos()
                .iter()
                .all(|photo| photo.keywords.is_empty() && photo.settings.is_default())
        );
    });
    assert_eq!(output.read_dir().unwrap().count(), 200);
}

#[test]
fn failed_delivery_keeps_catalog_changes_proposed() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("Not a folder");
    std::fs::write(&output, b"file").unwrap();
    let catalog = Catalog::sample();
    let action = action(
        "Deliver",
        vec![
            Step::Keyword {
                keyword: "Delivery".into(),
            },
            Step::Export {
                preset: "Web 2048".into(),
                folder: Some(output),
            },
        ],
    );
    let plan = Plan::prepare(
        &action,
        Inputs {
            catalog: &catalog,
            source: &Source::All,
            ids: &[catalog.photos()[0].id],
            prefs: &settings::Prefs::default(),
            develop: &PresetStore::default(),
            export: &export::Presets::default(),
            output: None,
        },
    )
    .unwrap();
    let progress = export::Progress::default();
    let delivered = plan.deliver(None, &progress);
    assert_eq!(delivered.failures.len(), 1);
    assert!(delivered.written.is_empty());
    assert_eq!(progress.done.load(Relaxed), 0);
    assert!(
        !catalog.photos()[0]
            .keywords
            .iter()
            .any(|word| word == "Delivery")
    );
}

#[gpui::test]
fn settings_archive_transfers_actions_without_enabling_hooks(cx: &mut TestAppContext) {
    use crate::settings::transfer::{Archive, Group};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("settings.laikasettings");
    let workflow = action(
        "Tag delivery",
        vec![Step::Keyword {
            keyword: "Delivery".into(),
        }],
    );
    let mut prefs = settings::Prefs::default();
    prefs.set(
        &ACTIONS,
        Library {
            entries: vec![workflow.clone()],
        },
    );
    prefs.set(
        &ACTION_HOOKS,
        Hooks {
            after_import: Some(workflow.id.clone()),
            after_export: None,
        },
    );
    Archive::capture_from(&prefs, &PresetStore::default(), None, &[Group::App])
        .unwrap()
        .write(&path)
        .unwrap();
    let archive = Archive::read(&path).unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(
            Catalog::sample(),
            Path::new("Studio.laika").to_path_buf(),
            window,
            cx,
        )
    });
    app.update(main, |app, cx| {
        archive.plan(app).unwrap().apply(app, cx).unwrap();
        assert_eq!(app.prefs.get(&ACTIONS).get(&workflow.id), Some(&workflow));
        assert_eq!(app.prefs.get(&ACTION_HOOKS), &Hooks::default());
    });
}

#[gpui::test]
fn actions_editor_builds_and_runs_a_named_command(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let (app, main) = cx.add_window_view(|window, cx| {
        Laika::with_test_catalog(
            Catalog::sample(),
            temp.path().join("Studio.laika"),
            window,
            cx,
        )
    });
    main.update(|window, cx| window.focus(&app.read(cx).focus.clone(), cx));
    settle(main);
    main.dispatch_action(crate::shortcuts::ManageActions);
    settle(main);
    let click = |main: &mut VisualTestContext, id| {
        let bounds = main
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        main.simulate_click(bounds.center(), gpui_pre::Modifiers::default());
        settle(main);
    };
    click(main, "action-name");
    main.simulate_input("Review tag");
    click(main, "action-add-Add keyword");
    click(main, "action-parameter-0");
    main.simulate_input("Needs review");
    click(main, "action-commit");
    let id = app.read_with(main, |app, _| {
        let action = app
            .prefs
            .get(&ACTIONS)
            .find("Review tag")
            .expect("saved by the editor");
        assert_eq!(
            action.steps,
            [Step::Keyword {
                keyword: "Needs review".into()
            }]
        );
        action.id.clone()
    });
    main.simulate_keystrokes("escape");
    settle(main);
    main.dispatch_action(RunMenuAction { id });
    settle(main);
    app.read_with(main, |app, _| {
        assert!(
            app.photo()
                .keywords
                .iter()
                .any(|word| word == "Needs review")
        );
        assert_eq!(
            app.activity.completed_summaries("Action: Review tag").len(),
            1
        );
    });
}
