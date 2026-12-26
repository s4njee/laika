#!/bin/sh
# Makes webasm/vendor/rawler: the `rawler` crate (camera RAW decoding, LGPL-2.1) as the page's
# build needs it. The crate times its own work with std's clock, which stops a browser page
# ("time not implemented on this platform"), so the copy has those clocks swapped for one
# that does nothing. Nothing else is changed, and the Mac build uses the crate as published.
#
# build-app.sh and check-app.sh point cargo at the copy (`--config patch.crates-io...`) and
# run this first when the copy isn't there.
set -eu
cd "$(dirname "$0")/.."

VERSION=0.8.0
FROM=$(ls -d "$HOME"/.cargo/registry/src/*/rawler-$VERSION 2>/dev/null | head -1)
if [ -z "$FROM" ]; then
    echo "rawler $VERSION isn't in cargo's registry: build the Mac app's tests once (cargo test --no-run) to fetch it" >&2
    exit 1
fi

rm -rf vendor/rawler
mkdir -p vendor/rawler
# Everything but the crate's own test photos (32 MB that a build never reads).
(cd "$FROM" && tar cf - --exclude ./data/testdata --exclude ./Cargo.lock --exclude ./Cargo.toml.orig .) | (cd vendor/rawler && tar xf -)

cd vendor/rawler
cat > src/notime.rs <<'RUST'
//! Added for Silverprint's browser build (webasm/scripts/vendor-rawler.sh): a clock that
//! does nothing, in place of `std::time::Instant` where the crate times its own work.

pub struct Instant;

impl Instant {
    pub fn now() -> Self {
        Instant
    }

    pub fn elapsed(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }
}
RUST
printf '\npub mod notime;\n' >> src/lib.rs
sed -i '' 's/^use std::time::Instant;$/use crate::notime::Instant;/' src/imgop/sensor/xtrans/markesteijn.rs src/imgop/sensor/xtrans/bilinear.rs
sed -i '' 's/^use std::{ops::Add, time::Instant};$/use crate::notime::Instant;\
use std::ops::Add;/' src/imgop/sensor/bayer/ppg.rs
sed -i '' 's/^use std::{convert::TryInto, io::Cursor, time::Instant};$/use crate::notime::Instant;\
use std::{convert::TryInto, io::Cursor};/' src/decompressors/crx/decoder.rs

# Each of the four must have taken, or a later version of the crate has moved things.
for file in src/imgop/sensor/xtrans/markesteijn.rs src/imgop/sensor/xtrans/bilinear.rs src/imgop/sensor/bayer/ppg.rs src/decompressors/crx/decoder.rs; do
    grep -q "use crate::notime::Instant;" "$file" || { echo "couldn't patch $file" >&2; exit 1; }
done
cat > PATCHED.md <<'NOTE'
This is rawler 0.8.0 (https://github.com/dnglab/dnglab, LGPL-2.1: see LICENSE) as copied from
cargo's registry by Silverprint's `webasm/scripts/vendor-rawler.sh`, without its test photos,
and with one change: `src/notime.rs` is added, and four files import its `Instant` in place of
`std::time::Instant` (`imgop/sensor/bayer/ppg.rs`, `imgop/sensor/xtrans/markesteijn.rs`,
`imgop/sensor/xtrans/bilinear.rs`, `decompressors/crx/decoder.rs`). std's clock is not there in
a browser. Run the script again to remake this folder.
NOTE
echo "made webasm/vendor/rawler ($(du -sh . | cut -f1))"
