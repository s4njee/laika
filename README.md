# Laika

**A local-first photo library and RAW editor for macOS.**

[![Development version 0.2.0](https://img.shields.io/badge/version-0.2.0-7357b5?style=flat-square)](Cargo.toml)
[![macOS, Linux, and Windows preview builds](https://img.shields.io/badge/desktop-macOS%20%7C%20Linux%20%7C%20Windows-333b46?style=flat-square)](#download)
[![Rust 1.92 or newer](https://img.shields.io/badge/Rust-1.92%2B-a83f24?style=flat-square&logo=rust)](Cargo.toml)
[![Project status: in development](https://img.shields.io/badge/status-in_development-976b16?style=flat-square)](backlog-ship.md)

Laika brings culling, non-destructive editing, and export into one desktop workspace. It keeps edits in a local SQLite catalog and references your originals where they are. No account is required.

## Download

**[Download Laika 0.2.0 Preview 1](https://github.com/s4njee/laika/releases/tag/v0.2.0-preview.1)**

Choose a macOS (Apple Silicon or Intel), Linux, or Windows archive and extract it before running the app. Laika is developed first on macOS. Apple Photos integration and the Core Image RAW decoder are macOS-only. See the [release notes](docs/release-notes.md) for the download formats and signing status, or browse [all releases](https://github.com/s4njee/laika/releases).

## Screenshots

Captured from a running Laika desktop development build on Linux, using a scratch catalog of
Brussels architecture photos from the [product site](site/README.md).

### Library

![Laika Library showing an architecture photo grid, collections sidebar, and photo metadata tools](docs/screenshots/library.jpg)

Pick and rate photos in the grid, compare candidates, and keep related shots together in collections.

### Develop

![Laika Develop showing a large photo preview, filmstrip, histogram, and tone controls](docs/screenshots/develop.jpg)

Review your changes in a large preview beside the histogram and edit controls, with the filmstrip one click away.

## What you can do

- **Import and organize.** Work from folders or import from an Apple Photos library on macOS. Cull with flags, ratings, and labels, then find selections with filters and collections.
- **Develop without overwriting originals.** Adjust white balance, tone, color, and detail. Use curves, crops, lens corrections, and masks, with history and snapshots to revisit earlier edits.
- **Take your work elsewhere.** Read and write supported Lightroom-compatible XMP fields, hand off photos to an external editor, and export JPEG, PNG, or TIFF.

## Run from source

On macOS, install the Xcode command-line tools and Rust 1.92 or newer. The mkit runtime needed for the desktop build is included in this repository.

```sh
cargo run --locked
```

Choose **Try with sample photos** to explore the workspace without importing a library. To build a local app bundle:

```sh
cargo build
./scripts/bundle.sh
open target/debug/Laika.app
```

Run `cargo test` on macOS. Parts of the suite use Apple frameworks.

The bundle icon is generated from `logo.jpg`. If you change it, rerun `./scripts/make-icon.py`
with Pillow and NumPy installed before bundling.

## Where to go next

- [User guide](docs/user-guide.md) — workflows, keyboard shortcuts, and Apple Photos access.
- [Product site source](site/README.md) — run the local site preview and see how its captures were made.
- [Shipping roadmap](backlog-ship.md) and [feature backlog](backlog.md) — release priorities and planned editing features.
- [Browser prototype](webasm/plan.md) — an experimental WebAssembly build, separate from the macOS app.
