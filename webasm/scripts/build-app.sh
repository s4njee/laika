#!/bin/sh
# Builds the app itself (the repository root's crate, the same one the Mac app is) for the
# page, into webasm/dist/app: the module with its names taken out (in parts), its JS
# bindings, and artifact.html wrapped as a page to serve locally. What is published as the
# artifact is artifact.html and everything in dist/app/pkg.
#
# The app's own Cargo.lock has a newer wasm-bindgen than the CLI at hand, so this build
# resolves from webasm/app/Cargo.lock, the same lockfile with wasm-bindgen at the CLI's version.
set -eu
cd "$(dirname "$0")/../.."

# The RAW decoder needs a change to run in a page: see vendor-rawler.sh.
[ -d webasm/vendor/rawler ] || webasm/scripts/vendor-rawler.sh

# Built small, which takes several minutes (the `web` profile in Cargo.toml). For a quick
# look at a change, PROFILE=release builds in a minute or two and is a sixth larger.
PROFILE=${PROFILE:-web}
. webasm/scripts/wasm-cc.sh
cargo +nightly build --profile "$PROFILE" --target wasm32-unknown-unknown --target-dir webasm/target \
    --config 'resolver.lockfile-path="webasm/app/Cargo.lock"' \
    --config 'patch.crates-io.rawler.path="webasm/vendor/rawler"' "$@"

cd webasm
VERSION=0.2.126
BINDGEN=.tools/bin/wasm-bindgen
if [ ! -x "$BINDGEN" ]; then
    BINDGEN="$HOME/Library/Caches/.wasm-pack/wasm-bindgen-cargo-install-$VERSION/wasm-bindgen"
fi
if [ ! -x "$BINDGEN" ]; then
    echo "wasm-bindgen $VERSION not found: cargo install --root .tools wasm-bindgen-cli --version $VERSION" >&2
    exit 1
fi

rm -rf dist/app
# (Named as the proof of concept's module is, so artifact.html loads either.)
"$BINDGEN" --target web --no-typescript --remove-name-section --remove-producers-section \
    --out-name silverprint_web --out-dir dist/app/pkg target/wasm32-unknown-unknown/"$PROFILE"/silverprint.wasm
# The module is published packed with brotli, which a small module of ours unpacks in the
# page (webasm/unpack): whoever serves the page packs files on the way too, but with gzip,
# and brotli leaves two thirds of that. Without the `brotli` command it goes as it is.
# A published file may be 15 MB at most: what is more than 12 MB goes up in parts, which the
# page puts back together (parts.json says how it was packed and names the parts in order).
(cd unpack && cargo build --release "$@" >/dev/null) && cp unpack/target/wasm32-unknown-unknown/release/silverprint_unpack.wasm dist/app/pkg/unpack.wasm
(
    cd dist/app/pkg
    UNPACKED=$(wc -c < silverprint_web_bg.wasm | tr -d ' ')
    if command -v brotli >/dev/null; then
        PACKING=brotli
        brotli -q 11 -c silverprint_web_bg.wasm > packed
    else
        PACKING=none
        cp silverprint_web_bg.wasm packed
    fi
    rm silverprint_web_bg.wasm
    BYTES=$(wc -c < packed | tr -d ' ')
    split -b 12m -d -a 1 packed part
    rm packed
    # (Named as modules are, the kind of file a published page may have beside it.)
    for part in part?; do
        mv "$part" "silverprint_web_bg.${part#part}.wasm"
    done
    PARTS=$(ls silverprint_web_bg.?.wasm | sed 's/.*/"&"/' | paste -sd, -)
    printf '{"bytes": %s, "unpacked": %s, "packing": "%s", "parts": [%s]}\n' "$BYTES" "$UNPACKED" "$PACKING" "$PARTS" > parts.json
)
{
    printf '<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover"><style>:root{color-scheme:light}body{margin:0;font:14px system-ui}[hidden]{display:none!important}</style></head><body>\n'
    cat artifact.html
    printf '</body></html>\n'
} > dist/app/index.html
cat dist/app/pkg/parts.json
ls -l dist/app/pkg | awk 'NR > 1 {printf "  %6.1f MB  %s\n", $5 / 1e6, $9}'
