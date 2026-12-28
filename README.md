# Laika

**A local-first photo library and non-destructive editor.**

[![Version 0.3.0](https://img.shields.io/badge/version-0.3.0-7357b5?style=flat-square)](Cargo.toml)
[![macOS, Linux, and Windows downloads](https://img.shields.io/badge/desktop-macOS%20%7C%20Linux%20%7C%20Windows-333b46?style=flat-square)](#download)
[![Rust 1.92 or newer](https://img.shields.io/badge/Rust-1.92%2B-a83f24?style=flat-square&logo=rust)](Cargo.toml)
[![Project status: in development](https://img.shields.io/badge/status-in_development-976b16?style=flat-square)](backlog-ship.md)

Laika brings culling, non-destructive editing, and export into one desktop workspace. It keeps edits in a local SQLite catalog and references your originals where they are. No account is required.

## Download

<!-- BEGIN GENERATED DOWNLOADS -->
**[Download Laika 0.3.0](https://github.com/s4njee/laika/releases/tag/v0.3.0)**

### Which download?

| Platform | Download | System requirements | Camera RAW | Other capabilities |
| --- | --- | --- | --- | --- |
| Mac with Apple Silicon or Intel | [`Laika-0.3.0-macos-universal.dmg`](https://github.com/s4njee/laika/releases/download/v0.3.0/Laika-0.3.0-macos-universal.dmg) | macOS 15 build baseline | Core Image. Check your camera in Apple’s lists for [macOS 15](https://support.apple.com/en-us/120534), [26](https://support.apple.com/en-us/122870) or [27](https://support.apple.com/en-us/127493). | JPEG, PNG, TIFF, HEIC, Apple Photos import, XMP read/write, Trash, Subject and People masks where Vision is available, display profiles, text watermarks, camera cards |
| Linux x86-64 | [`Laika-0.3.0-linux-x64.AppImage`](https://github.com/s4njee/laika/releases/download/v0.3.0/Laika-0.3.0-linux-x64.AppImage)<br>[`Laika-0.3.0-linux-x64.tar.gz`](https://github.com/s4njee/laika/releases/download/v0.3.0/Laika-0.3.0-linux-x64.tar.gz) | Ubuntu 24.04-class desktop with Vulkan. FUSE for AppImage | FlashRaw for formats such as NEF, CR2, CR3, ARW, RAF, ORF, RW2 and DNG. Check the [format and capture-mode list](https://github.com/ybouane/flashraw/blob/b589404090c992b051dc314d5cbe638a2c177187/docs/formats.md). | JPEG, PNG, TIFF, XMP read/write, Trash, text watermarks, camera cards |
| Windows x86-64 | [`Laika-0.3.0-windows-x64.zip`](https://github.com/s4njee/laika/releases/download/v0.3.0/Laika-0.3.0-windows-x64.zip) | Direct3D 11. Built on Windows Server 2025 | FlashRaw for formats such as NEF, CR2, CR3, ARW, RAF, ORF, RW2 and DNG. Check the [format and capture-mode list](https://github.com/ybouane/flashraw/blob/b589404090c992b051dc314d5cbe638a2c177187/docs/formats.md). | JPEG, PNG, TIFF, text watermarks |

Minimum macOS and Windows versions are unverified.

Sky and Object masks are available on all three platforms.
<!-- END GENERATED DOWNLOADS -->

- **macOS.** Open the DMG and drag `Laika.app` into Applications. If macOS blocks the
  unnotarized app, choose **Done**, open
  **System Settings → Privacy & Security**, scroll to **Security**, then click **Open Anyway**.
  Confirm **Open Anyway** and authenticate if prompted. On macOS 14 and earlier, Control-click
  Laika in Finder, choose **Open**, then click **Open** in the confirmation. Approve only the app
  you downloaded from the Laika release page. [Apple’s first-launch instructions and screenshot](https://support.apple.com/en-us/102445#openanyway)
- **Linux.** Mark the AppImage executable and open it. If you use the tarball, run `./laika`
  from the extracted `Laika` directory with `lensfun` alongside it.
- **Windows.** Extract the ZIP, then run `Laika.exe` from the extracted folder with `lensfun`
  alongside it. The executable is unsigned.

![Apple’s screenshot of the Open Anyway button in Privacy & Security](https://cdsassets.apple.com/live/7WUAS350/images/macos/sequoia/macos-sequoia-system-settings-privacy-and-security-open-app-anyway.png)

See the [release notes](docs/release-notes.md) and [camera RAW support](docs/raw-support.md).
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

### Windows x64

Install Rust for `x86_64-pc-windows-msvc` and Visual Studio Build Tools with the x64 C++
tools, C++ CMake tools, Clang for Windows, and a Windows SDK with DirectX Shader Compiler
1.8.2502 or newer. From the repository root in PowerShell, run:

```powershell
.\scripts\run-windows.ps1
```

The script builds Laika, copies `dxcompiler.dll` and `dxil.dll` from the SDK next to
the executable under `target/windows`, and opens the app.

## Where to go next

- [User guide](docs/user-guide.md) — workflows, keyboard shortcuts, and Apple Photos access.
- [Product site source](site/README.md) — run the local site preview and see how its captures were made.
- [Photo editing backlog](backlogv4.md) — priorities and acceptance checks for the next editing features.
- [Shipping roadmap](backlog-ship.md) and [original feature backlog](backlog.md) — release priorities and Lightroom Classic parity.
- [Browser prototype](webasm/plan.md) — an experimental WebAssembly build, separate from the macOS app.
