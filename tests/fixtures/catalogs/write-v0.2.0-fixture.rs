//! Run inside a throwaway checkout of the published v0.2.0 source. See README.md here.

use crate::catalog::{Catalog, Collection};
use crate::imaging::Param;
use crate::imaging::masks::{Adjust, Blend, Component, Local, Mask, MaskSet, Masks, Shape};
use crate::smart::Smart;

pub(crate) fn write(path: &std::path::Path) {
    assert!(!path.exists(), "fixture output already exists");
    let mut catalog = Catalog::sample();
    catalog.name = "Laika v0.2.0 compatibility shoot".into();
    let photo = catalog.photo_mut(2);
    photo.rating = 5;
    photo.set_param(Param::Exposure, 0.75);
    let mut adjust = Adjust::default();
    adjust.set(Local::Exposure, -0.5);
    photo.settings.masks = MaskSet::of(Masks {
        masks: vec![Mask {
            name: "Darken the sky".into(),
            on: true,
            invert: false,
            adjust,
            components: vec![Component {
                shape: Shape::Linear {
                    from: [0.5, 0.1],
                    to: [0.5, 0.5],
                },
                blend: Blend::Add,
                invert: false,
            }],
        }],
    });
    photo.record("fixture-mask", "Darken the sky", "Linear gradient");
    photo.add_snapshot("Delivered", photo.settings);
    let copy = catalog.virtual_copy(2);
    catalog.photo_mut(copy).copy_name = "Alternate".into();
    catalog
        .collections
        .push(Collection::manual("fixture-keepers", "Keepers", [2, copy]));
    let mut smart = Collection::manual("fixture-five-stars", "Five-star picks", []);
    smart.smart = Some(Smart::five_stars());
    catalog.collections.push(smart);
    let mut db = crate::db::Db::open(path).unwrap();
    db.save_all(&catalog).unwrap();
}
