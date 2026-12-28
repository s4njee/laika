use crate::imaging::{decode::decode_file, raw, tiles};
use std::path::PathBuf;

fn fixtures() -> PathBuf {
    PathBuf::from(std::env::var_os("LAIKA_RAW_FIXTURES").expect("run scripts/fetch-raw-fixtures.py and set LAIKA_RAW_FIXTURES"))
}

#[test]
#[ignore = "fetch the originals with scripts/fetch-raw-fixtures.py"]
fn supported_cameras_open_in_the_desktop_pipeline() {
    let folder = fixtures();
    for line in include_str!("../../tests/fixtures/raw/samples.tsv")
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
    {
        let (name, _) = line.split_once('\t').unwrap();
        let file = folder.join(name);
        assert!(crate::ingest::is_photo(&file), "{name}");
        let info = crate::ingest::probe(&file).unwrap_or_else(|| panic!("couldn't read EXIF for {name}"));
        assert!(!info.exif.camera.is_empty() && !info.exif.dimensions.is_empty(), "{name}");
        let thumbnail = decode_file(&file, Some(256)).unwrap();
        assert!(thumbnail.width.max(thumbnail.height) <= 256, "{name}");
        let (width, height) = tiles::level_size(&file, 0).unwrap();
        assert!(width > 1000 && height > 1000, "{name}");
        let started = std::time::Instant::now();
        let full = raw::decode(&file, None).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(full.width.abs_diff(width) <= 1 && full.height.abs_diff(height) <= 1, "{name}");
        assert_eq!(full.linear.len(), full.width as usize * full.height as usize * 3, "{name}");
        assert!(full.linear.iter().all(|v| v.is_finite()), "{name}");
        assert!(full.linear.iter().any(|&v| v > 0.05), "{name}");
        assert!((1800.0..=40000.0).contains(&full.as_shot.0) && full.as_shot.1.is_finite(), "{name}");
        println!(
            "{name}, {} × {}, {:.0} K, {:.2?}",
            full.width,
            full.height,
            full.as_shot.0,
            started.elapsed()
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "fetch the originals with scripts/fetch-raw-fixtures.py"]
fn native_raw_regions_match_the_whole_frame() {
    // The uncompressed X-T3 fixture supports random access to individual sensor rows.
    let file = fixtures().join("fujifilm-x-t3.raf");
    let full = raw::decode(&file, None).unwrap();
    let decoder = raw::tile::Decoder::open(&file).unwrap();
    assert_eq!(decoder.size(), Some((full.width, full.height)));
    for (x, y) in [(500, 2600), (2500, 2600), (4000, 2900), (2000, 1400), (250, 500)] {
        let started = std::time::Instant::now();
        let tile = decoder.render(x, y, 160, 120)
            .unwrap_or_else(|| panic!("X-T3 sensor window at {x},{y} required a full-frame decode"));
        println!("Fujifilm X-T3 sensor window at {x},{y}: {:.2?}", started.elapsed());
        let light = tile.linear.unwrap();
        let mut worst = 0.0f32;
        for (row, tile) in light.chunks_exact(160 * 3).enumerate() {
            let begin = ((y as usize + row) * full.width as usize + x as usize) * 3;
            for (sample, reference) in tile.iter().zip(&full.linear[begin..]) {
                worst = worst.max((sample - reference).abs());
            }
        }
        assert!(worst < 0.004, "tile at {x},{y} differs by {worst}");
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "fetch the originals with scripts/fetch-raw-fixtures.py"]
fn raw_bytes_keep_white_balance_and_camera_reference() {
    let file = fixtures().join("nikon-z6.nef");
    // The lossless-compressed Z 6 fixture is decoded sequentially.
    assert_eq!(raw::tile::Decoder::open(&file).unwrap().size(), None);
    let bytes = std::fs::read(&file).unwrap();
    let (preview, size) = super::decode::decode_named("nikon-z6.nef", &bytes, Some(800)).unwrap();
    assert_eq!(size, raw::dimensions(&file).unwrap());
    assert_eq!(preview.as_shot, raw::as_shot(&file));
    assert!(preview.reference.is_some());
    assert!(preview.shot.is_some());
    assert!(preview.linear.is_some());
}
