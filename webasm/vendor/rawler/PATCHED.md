This is rawler 0.8.0 (https://github.com/dnglab/dnglab, LGPL-2.1: see LICENSE) as copied from
cargo's registry by Silverprint's `webasm/scripts/vendor-rawler.sh`, without its test photos,
and with one change: `src/notime.rs` is added, and four files import its `Instant` in place of
`std::time::Instant` (`imgop/sensor/bayer/ppg.rs`, `imgop/sensor/xtrans/markesteijn.rs`,
`imgop/sensor/xtrans/bilinear.rs`, `decompressors/crx/decoder.rs`). std's clock is not there in
a browser. Run the script again to remake this folder.
