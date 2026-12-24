### Photo albums on macOS and Linux

Turn a Library selection into a responsive photo album with layout and theme presets, captions, alt text, and a full-size viewer. Export a self-contained folder for offline browsing or static hosting. Activity names photos exported from smart previews and reports their size limits.

In the Album toolbar, select **?** to open the guide to building, exporting, and publishing an album.

<!-- BEGIN GENERATED DOWNLOADS -->
### Which download?

| Platform | Download | System requirements | Camera RAW | Other capabilities |
| --- | --- | --- | --- | --- |
| Mac with Apple Silicon or Intel | `*-macos-universal.dmg` | macOS 15 build baseline | Core Image. Check your camera in Apple’s lists for [macOS 15](https://support.apple.com/en-us/120534), [26](https://support.apple.com/en-us/122870) or [27](https://support.apple.com/en-us/127493). | JPEG, PNG, TIFF, HEIC, Apple Photos import, XMP read/write, Trash, Subject and People masks where Vision is available, display profiles, text watermarks, camera cards |
| Linux x86-64 | `*-linux-x64.AppImage`<br>`*-linux-x64.tar.gz` | Ubuntu 24.04-class desktop with Vulkan. FUSE for AppImage | FlashRaw for formats such as NEF, CR2, CR3, ARW, RAF, ORF, RW2 and DNG. Check the [format and capture-mode list](https://github.com/ybouane/flashraw/blob/b589404090c992b051dc314d5cbe638a2c177187/docs/formats.md). | JPEG, PNG, TIFF, XMP read/write, Trash, text watermarks, camera cards |
| Windows x86-64 | `*-windows-x64.zip` | Direct3D 11. Built on Windows Server 2025 | FlashRaw for formats such as NEF, CR2, CR3, ARW, RAF, ORF, RW2 and DNG. Check the [format and capture-mode list](https://github.com/ybouane/flashraw/blob/b589404090c992b051dc314d5cbe638a2c177187/docs/formats.md). | JPEG, PNG, TIFF, text watermarks |

Minimum macOS and Windows versions are unverified.

Sky and Object masks are available on all three platforms.
<!-- END GENERATED DOWNLOADS -->

### macOS

Open the DMG, drag **Laika** into **Applications**, then open Laika from Applications.
For the unnotarized preview, approve only the copy from this release page.

1. On macOS 15 or later, try to open Laika and dismiss the alert with **Done**. Open **System Settings → Privacy & Security**, scroll to **Security**, then click **Open Anyway** beside Laika. Confirm **Open Anyway** and authenticate if prompted.
2. On macOS 14 and earlier, Control-click **Laika** in Finder, choose **Open**, then click **Open** in the confirmation.

[![Apple’s screenshot of the Open Anyway button in Privacy & Security](https://cdsassets.apple.com/live/7WUAS350/images/macos/sequoia/macos-sequoia-system-settings-privacy-and-security-open-app-anyway.png)](https://support.apple.com/en-us/102445#openanyway)

### Linux

Put the AppImage where you want to keep it. In GNOME Files, right-click it, open **Properties → Permissions**, and turn on **Executable as Program**. Then double-click the file. The first run adds **Laika** to the apps menu for your account. If you move the file later, open it once at the new location to update the shortcut.

The tarball contains `Laika/laika` and its companion `lensfun` directory.

### Windows

Extract the ZIP and run `Laika.exe` from the extracted folder with the `lensfun` data alongside it. The Windows binary is unsigned.

On Linux and Windows, a RAW may open with a darker, flatter look. Develop offers camera-matching profiles.

`SHA256SUMS.txt` covers all downloadable packages.

<!-- Regenerate the tables after changing src/host.rs
rustc --edition=2024 scripts/release-downloads.rs -o target/release-downloads
target/release-downloads --write
-->
