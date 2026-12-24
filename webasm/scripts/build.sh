#!/bin/sh
# Builds the page into webasm/dist: the wasm module, its JS bindings and index.html.
set -eu
cd "$(dirname "$0")/.."

cargo build --release "$@"

# The CLI must be the same version as the `wasm-bindgen` crate in Cargo.toml.
VERSION=0.2.126
BINDGEN=.tools/bin/wasm-bindgen
if [ ! -x "$BINDGEN" ]; then
    # wasm-pack keeps the CLIs it has built here.
    BINDGEN="$HOME/Library/Caches/.wasm-pack/wasm-bindgen-cargo-install-$VERSION/wasm-bindgen"
fi
if [ ! -x "$BINDGEN" ]; then
    echo "wasm-bindgen $VERSION not found: cargo install --root .tools wasm-bindgen-cli --version $VERSION" >&2
    exit 1
fi

mkdir -p dist
"$BINDGEN" --target web --no-typescript --out-dir dist/pkg \
    target/wasm32-unknown-unknown/release/silverprint_web.wasm
cp index.html dist/
ls -lh dist/pkg/silverprint_web_bg.wasm | awk '{print "built dist (" $5 " of wasm)"}'
