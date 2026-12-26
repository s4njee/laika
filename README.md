# Laika

**A local-first photo library and non-destructive editor.**

[![Version 0.2.0](https://img.shields.io/badge/version-0.2.0-7357b5?style=flat-square)](Cargo.toml)
[![macOS, Linux, and Windows downloads](https://img.shields.io/badge/desktop-macOS%20%7C%20Linux%20%7C%20Windows-333b46?style=flat-square)](#download)
[![Rust 1.92 or newer](https://img.shields.io/badge/Rust-1.92%2B-a83f24?style=flat-square&logo=rust)](Cargo.toml)
[![Project status: in development](https://img.shields.io/badge/status-in_development-976b16?style=flat-square)](backlog-ship.md)

Laika brings culling, non-destructive editing, and export into one desktop workspace. It keeps edits in a local SQLite catalog and references your originals where they are. No account is required.

## Download

<!-- BEGIN GENERATED DOWNLOADS -->
**[Download Laika 0.2.0](https://github.com/s4njee/laika/releases/tag/v0.2.0)**

### Which download?

| Platform | Download | System requirements | Camera RAW | Other capabilities |
| --- | --- | --- | --- | --- |
| Mac with Apple Silicon | [`Laika-0.2.0-macos-arm64.zip`](https://github.com/s4njee/laika/releases/download/v0.2.0/Laika-0.2.0-macos-arm64.zip) | macOS 15 build baseline | Core Image. Check your camera in Apple’s lists for [macOS 15](https://support.apple.com/en-us/120534), [26](https://support.apple.com/en-us/122870) or [27](https://support.apple.com/en-us/127493). | JPEG, PNG, TIFF, HEIC, Apple Photos import, XMP read/write, Trash, Subject and People masks where Vision is available, display profiles, text watermarks, camera cards |
| Mac with Intel | [`Laika-0.2.0-macos-x64.zip`](https://github.com/s4njee/laika/releases/download/v0.2.0/Laika-0.2.0-macos-x64.zip) | macOS 15 build baseline | Core Image. Check your camera in Apple’s lists for [macOS 15](https://support.apple.com/en-us/120534), [26](https://support.apple.com/en-us/122870) or [27](https://support.apple.com/en-us/127493). | JPEG, PNG, TIFF, HEIC, Apple Photos import, XMP read/write, Trash, Subject and People masks where Vision is available, display profiles, text watermarks, camera cards |
| Linux x86-64 | [`Laika-0.2.0-linux-x64.tar.gz`](https://github.com/s4njee/laika/releases/download/v0.2.0/Laika-0.2.0-linux-x64.tar.gz) | Ubuntu 24.04-class desktop with Vulkan | Unavailable in this release | JPEG, PNG, TIFF |
| Windows x86-64 | [`Laika-0.2.0-windows-x64.zip`](https://github.com/s4njee/laika/releases/download/v0.2.0/Laika-0.2.0-windows-x64.zip) | Direct3D 11. Built on Windows Server 2025 | Unavailable in this release | JPEG, PNG, TIFF |

Minimum macOS and Windows versions are unverified.

Sky and Object masks are available on all three platforms.
<!-- END GENERATED DOWNLOADS -->

- **macOS.** Extract the ZIP and move `Laika.app` into Applications. If macOS blocks the
  unnotarized app, choose **Done**, open
  **System Settings → Privacy & Security**, scroll to **Security**, then click **Open Anyway**.
  Confirm **Open Anyway** and authenticate if prompted. On macOS 14 and earlier, Control-click
  Laika in Finder, choose **Open**, then click **Open** in the confirmation. Approve only the app
  you downloaded from the Laika release page. [Apple’s first-launch instructions and screenshot](https://support.apple.com/en-us/102445#openanyway)
- **Linux.** Extract the tarball, then run `./laika` from the extracted `Laika` directory.
  Keep the included `lensfun` directory beside the executable.
- **Windows.** Extract the ZIP, then run `Laika.exe` from the extracted folder with `lensfun`
  alongside it. The executable is unsigned.

![Apple’s screenshot of the Open Anyway button in Privacy & Security](https://cdsassets.apple.com/live/7WUAS350/images/macos/sequoia/macos-sequoia-system-settings-privacy-and-security-open-app-anyway.png)

The [release notes for builds from this branch](docs/release-notes.md) describe the universal
macOS DMG and Linux AppImage. See [camera RAW support](docs/raw-support.md) for Linux and browser builds.
Browse [all releases](https://github.com/s4njee/laika/releases).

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

On the welcome screen, choose **Look around** to explore a temporary catalog of real sample photos. To build a local app bundle:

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
