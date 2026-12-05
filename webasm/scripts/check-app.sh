#!/bin/sh
# Phase 1's measure: does the Mac app's own crate compile for the browser yet, and if not,
# how far off is it? Prints the errors by kind and by file. (Nightly, as webasm/ builds with.)
set -u
cd "$(dirname "$0")/../.."
# (The same lockfile and patched RAW decoder as build-app.sh builds with.)
[ -d webasm/vendor/rawler ] || webasm/scripts/vendor-rawler.sh
. webasm/scripts/wasm-cc.sh
OUT=$(cargo +nightly check --offline --target wasm32-unknown-unknown --target-dir webasm/target --message-format short \
    --config 'resolver.lockfile-path="webasm/app/Cargo.lock"' \
    --config 'patch.crates-io.rawler.path="webasm/vendor/rawler"' "$@" 2>&1)
echo "$OUT" | grep -E "^error" | sed -E 's/^(error(\[E[0-9]+\])?).*/\1/' | sort | uniq -c | sort -rn
echo "--- by file"
echo "$OUT" | grep -E "^src/[^ ]+: error" | sed -E 's/^(src\/[^:]+):.*/\1/' | sort | uniq -c | sort -rn
echo "$OUT" | tail -3

# What compiles for a browser and then stops or fails there: std's clocks, threads, processes and
# waiting on a future. Outside tests, and outside the files only a Mac builds. Some of what
# is listed is behind a `cfg` this doesn't see; webasm/plan.md says which are expected.
echo "--- compiles, but would stop or fail in a browser"
find src -name '*.rs' \
    ! -name app_tests.rs ! -name grade_reference.rs ! -name macos.rs ! -name raw.rs ! -name xmp.rs \
    ! -name core_image.rs ! -name image_io.rs ! -name reader.rs ! -name sqlite.rs | sort | while read -r file; do
    awk -v file="$file" '
        /^#\[cfg\((all\()?test/ { pending = 1; next }
        pending && /^(pub(\(crate\))? )?mod / { exit }
        { pending = 0 }
        /use web_time::.*Instant/ { portable = 1 }
        /^[[:space:]]*\/\// { next }
        (/Instant::now\(/ && !/web_time::/ && !portable) || /SystemTime::now\(/ ||
        /thread::spawn|thread::Builder|std::thread::scope|thread::sleep/ ||
        /process::Command/ || /pollster::block_on/ {
            line = $0; sub(/^[[:space:]]+/, "", line)
            printf "%s:%d: %s\n", file, NR, substr(line, 1, 110)
        }
    ' "$file"
done
