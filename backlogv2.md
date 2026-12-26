# Laika backlog v2 — useful from the download

Updated: 2026-12-19. This is the third backlog. [backlog.md](backlog.md) tracks Lightroom Classic
parity item by item (L-numbers). [backlog-ship.md](backlog-ship.md) tracks a signed, sold macOS 1.0
(S-numbers). This one is about the person who finds Laika on GitHub, downloads the archive for
their system, and launches it. It asks what that person can do in the first five minutes and in
the first month, on macOS, Linux and Windows, and it is weighted towards interface and experience
work over new imaging maths.

Items here are V-numbers. Where one overlaps an L or S item, it names it and that item's
"Deliver" still applies; this file only adds what changes for a cross-platform download.

Checkmarks record completed macOS and Linux work. Deferred Windows work and any remaining
verification are called out under their items.

Grounded in the source at v0.2.0 on `laika-v2`, not in a usability study. Claims marked
"confirm" were not checked against a running build.

## Product goal

1. **Download and launch.** One obvious file per platform on the release page. It opens without
   a terminal, and the first screen leads to the user's own photos.
2. **The basics of Lightroom.** Import, cull, organise, develop, retouch, export: everything a
   hobbyist does in Lightroom in a normal week works, on every platform, including RAW.
3. **The reach of Pixelmator.** Open one picture without a catalog, fix it, remove a blemish, add
   text, cut out a subject, save it.
4. **Two new ways in.** A Timeline that makes a ten-year archive browsable by time, and a Places
   view that makes it browsable and taggable by location.

## What a downloader gets today

| Area | macOS | Linux | Windows |
| --- | --- | --- | --- |
| Package | `.zip` of `Laika.app`, not notarized: Gatekeeper blocks the first open | `.tar.gz` with a bare `laika` binary and a `lensfun` folder; no launcher entry or icon | Unsigned `.zip`; SmartScreen warns |
| RAW files | Core Image (`imaging/raw.rs`) | **Not opened.** `decode_file` falls back to the `image` crate: JPEG, PNG, TIFF (`imaging/decode.rs:55`) | Same as Linux |
| HEIC | ImageIO | Not opened | Not opened |
| XMP read and write | Yes | **Returns "needs macOS"** (`metadata.rs:721`) | Same as Linux |
| Move to Trash | Yes | Stubbed (`culling.rs:92`) | Stubbed |
| Subject and People masks | Vision | Unavailable (`imaging/detect.rs:2062`); Sky and Object work | Same as Linux |
| Display colour management | Follows the display | Off (`display.rs:91`) | Off |
| Text watermark | Yes | Error asking for an image instead (`imaging/encode.rs:168`) | Same as Linux |
| Camera card detection | `/Volumes/*/DCIM` | None (`ingest.rs:76` reads `/Volumes` only) | None |
| Menu bar | Two items: Quit, Save Diagnostics (`main.rs:176`) | None | None |
| Shortcuts | ⌘ bindings | 26 bindings are written `cmd-…` (`app.rs`); confirm what they need pressed off macOS | Same as Linux |

The same on every platform:

- **Shell:** no Preferences window (`prefs.rs` holds the catalog, recents and editor only). Side
  panels are fixed widths (`ui.rs` `LEFT_PANEL` 236, `RIGHT_PANEL` 276). Dark theme only. Undo
  steps the active photo's develop history and nothing else (`app.rs:2347`).
- **Develop:** spot removal and red eye are buttons that say "not available yet"
  (`develop.rs:516`). Before/after is a toggle, not a split.
- **Library:** six views (Grid, Gallery, Timeline, Loupe, Compare, Survey). Timeline groups by
  capture day with a month scrubber (`timeline.rs`). Location is read from EXIF and shown as
  coordinates in the Metadata panel and as a filter column; there is no map.
- **Output:** JPEG, PNG, TIFF. Nothing copies to the clipboard.
- **Strings:** written for a Mac ("isn't on this Mac. It may only be in iCloud", `decode.rs:28`).

## Decisions to record first

### DV1 — RAW decoder off macOS

**Decided 2026-12-19: [FlashRaw](https://github.com/ybouane/flashraw)**, a Rust RAW decoder by
@ybouane. What decided it:

- **Licence:** MIT OR Apache-2.0, the same terms as Laika. `rawler` is LGPL-2.1, which S24 would
  have had to review for a shipped binary.
- **Formats:** about 40, covering every format in S05's set: NEF, CR2, CR3 (including C-RAW),
  ARW, RAF (X-Trans, including compressed), ORF, RW2 and DNG (including lossy and JPEG XL).
- **Output Laika can use as it is:** linear RGB in f32 or 16-bit, as-shot white balance and the
  camera's colour matrices, a zero-copy embedded preview (the `RAW_PREVIEW_EDGE` fast path),
  cropping to the camera's picture area, and region and tile decoding (`imaging/tiles.rs`).
- **Demosaic:** AHD, RCD, PPG, edge-aware and bilinear, with a separate X-Trans path.
- **A WebAssembly build** of about 890 KiB compressed, so it can replace `rawler` in the browser
  edition too and the app keeps one RAW path off macOS.

Open points, to settle in V09's first step before anything else is built on it:

- **The project is young.** It has around 140 stars, no GitHub releases, and its docs name both
  0.6 and 0.7. Pin an exact version and read its full dependency list (`docs/building.md`) for C
  or C++ code.
- **Its numbers are its own.** It claims 2,008 of 2,016 raw.pixls.us files decode and 12–22×
  LibRaw's speed. Check both on S05's fixtures, and compare its linear output with Core Image's on
  the Mac.
- **Orientation** is applied only to its display output, so Laika rotates the linear output
  itself. **Lens correction** uses only what the file stores, so Laika keeps its Lensfun
  matching (`imaging/lensfun.rs`).

If FlashRaw fails those checks, fall back to `rawler` (already vendored for the web build and the
Mac tests, through `imaging/camera_raw.rs`) and take its LGPL-2.1 terms to S24. LibRaw, a C++
library, is the last resort.

### DV2 — Does the app ever touch the network?

**Decided for V06.** Automatic update checks start off. **Check Now** grants permission for one
public GitHub release request. **Check automatically** in Update Settings grants permission for
daily checks. Online map tiles in V55 have their own consent.

### DV3 — Map source

**Recommendation: a bundled offline base map (Natural Earth, public domain) that works with no
network, plus opt-in online tiles for street-level detail.** OpenStreetMap's public tile servers
have a usage policy (attribution, an identifying user agent, no bulk download) that a desktop
app with many users can break; allow a tile URL in Preferences and consider a Protomaps file as
the detailed offline option. Record the terms of whatever ships.

### DV4 — How far towards Pixelmator

**Recommendation: retouching, text and shapes, cut-outs and single-file editing; no pixel layers
and no painting.** Laika's edits are a list of settings on an untouched original. A layered pixel
document is a different file format and a different product. Epic E is scoped to what fits the
settings model.

## Milestones

| Milestone | Exit condition | Items |
| --- | --- | --- |
| 1. It opens your photos | On a clean macOS, Windows and Ubuntu machine: download, launch, and develop a RAW file within a minute, without a terminal or a warning the README didn't predict | V01–V05, V09–V12, V17 |
| 2. It feels finished | Every command is in a menu with the platform's own shortcut; panels resize; Preferences exist; everything undoes | V06–V08, V13–V16, V18–V28 |
| 3. Lightroom's basics | Heal, red eye, stacks, keyword list, full metadata panel, split before/after | V29–V36 |
| 4. Timeline | A 50 000-photo archive browses by year, month, day and event | V44–V52 |
| 5. Places | Photos show on a map, untagged photos can be placed by drag or GPX, and places feed search and the Timeline | V53–V63 |
| 6. Pixelmator's reach | Open one file, retouch, add text, cut out, save | V37–V43 |

Milestone 1 comes first because nothing else matters to a Linux or Windows user whose RAW files
don't open. Timeline is ahead of Places because Places needs its capture-time fixes (V50) for GPX
matching and its events (V46) for trip grouping.

---

## Epic A — Download, launch, first five minutes

### [x] V01 — One native package per platform (P0)

**Progress 2026-12-19:** macOS and Linux packaging are implemented. The universal preview DMG
mounted on the Wi-Fi MacBook Pro with macOS 26.6.2, and Laika launched natively and through Rosetta.
The AppImage launched under Ubuntu 24.04, registered its per-user desktop entry, and opened a
selected photo through that entry. The Flatpak built and launched with Freedesktop 25.08. The
release workflow can sign and notarize the Mac app and DMG once the Developer ID and notary
credentials are configured. Windows installer and winget work are deferred.

- **Problem:** The release has archives. macOS users meet Gatekeeper, Linux users get a binary
  with no launcher entry, Windows users get a folder and a SmartScreen warning.
- **Deliver:**
  - macOS: signed, notarized DMG (S07, S08, S10). Until the Developer ID exists, the release
    notes and the README show the first-launch steps with a screenshot. On macOS 15 and later,
    approval is in Privacy & Security. Earlier versions offer Control-click → Open.
  - Linux: an AppImage with the icon, a `.desktop` file and the Lensfun data inside, plus a
    Flatpak manifest. Keep the `.tar.gz` for packagers.
  - Windows: an installer (MSI or NSIS) that adds a Start menu entry and an uninstaller, and a
    `winget` manifest. Sign it when a certificate exists.
- **Done when:** On each platform the download is one file, double-clicking it ends with Laika in
  the system's launcher, and no step needs a terminal.
- **Touchpoints:** `.github/workflows/release.yml`, `scripts/bundle.sh`, new `packaging/`.

### [x] V02 — Launch never ends in silence (P0)

**Verified 2026-12-19 on macOS and Linux.** The Ubuntu 24.04 smoke test used Mesa software
rendering for the window and Laika's CPU pipeline for Develop. With Lensfun removed, startup
showed a notice and the Lens panel kept the manual corrections available. A read-only data
directory was named in the notice. With both graphics backends unavailable, the native dialog
showed the diagnostic log path, including when the log had to move to a temporary directory.
The MacBook Pro launched with its Metal adapter and with Develop forced onto the CPU. Windows
testing is deferred.

- **Problem:** The Linux build needs a Vulkan-capable stack, and the Lensfun folder must sit
  beside the binary. A machine missing either has no defined behaviour. Confirm what happens
  today with no GPU adapter and with the folder moved.
- **Deliver:** A preflight before the window opens: no usable GPU adapter falls back to the CPU
  pipeline (`LAIKA_GPU=off` already exists) and says so once; missing Lensfun data disables lens
  profiles with a notice in the Lens panel; an unwritable data directory names the path. Any
  failure to open a window shows a native message box with the log path (`diagnostics.rs`).
- **Done when:** A VM with software rendering only, and a build with `lensfun/` deleted, both
  reach the Library with a readable notice.
- **Touchpoints:** `src/main.rs`, `src/imaging/gpu.rs`, `src/imaging/lensfun.rs`.

### [x] V03 — Welcome screen (P0; S27)

**Verified 2026-12-19 on macOS and Linux.** The welcome screen shows the active catalog path and
offers a different location. On Ubuntu, the native chooser and a desktop drop both opened a
photo directly in Develop, and folder import added the original paths after review. Three CC0
photos, including a Nikon RAW, open in a temporary catalog. Returning to the original catalog
removes the sample files. The sample RAW test passed on the MacBook Pro and Linux. macOS also
offers the Apple Photos import pane. Update consent belongs with the update feature in S11.

- **Problem:** First launch shows an empty catalog with "Import photos…" and "Try with sample
  photos" (`catalogs.rs:730`). The sample shoot is procedural gradients with placeholder camera
  details. Nothing says where the catalog lives or that originals are never changed.
- **Deliver:** A first-run screen with three large choices: **Add a folder** (in place, nothing
  copied), **Open one photo** (V04), **Look around** with a small set of real, redistributable
  photographs including at least one RAW. Under them, one line each on where the catalog is
  stored and that originals are not modified. On macOS, a fourth choice for Apple Photos.
  Dropping files or folders on this screen starts the same import.
- **Done when:** A new user reaches their own photo in Develop in under a minute without reading
  documentation, and a user who never picks the samples never sees them again.
- **Touchpoints:** `src/catalogs.rs` (`render_empty_catalog`), `src/catalog.rs`
  (`Catalog::sample`), `src/imaging/scene.rs`.

### [x] V04 — Open one photo without an import (P0)

**Verified 2026-12-19 on macOS and Linux.** macOS document opens and Ubuntu's File → Open,
desktop launcher, and window drop added single photos by reference. Reopening a photo
selected its existing catalog entry. A Nikon RAW appeared in Develop 0.824 seconds after
drop on Ubuntu with software rendering. Multiple files and a folder opened the Import
sheet, and the original files matched their starting checksums. Windows is deferred.

- **Problem:** A file opened with Laika starts the Import sheet (`main.rs` `open_import_with`).
  Someone who wants to fix one JPEG has to learn catalogs, sources and import options first.
  Pixelmator opens the file and shows the tools.
- **Deliver:** Opening a single file (double-click in the file manager, drag onto the window,
  File → Open) adds it by reference with default options and goes straight to Develop, with one
  toast: "Added to the catalog. Original untouched." Several files or a folder still open the
  Import sheet. Register file associations in each package (V01) as an alternate handler, never
  the default. **Save a Copy…** (V42) is the matching way out.
- **Done when:** Dropping a RAW on the app shows it in Develop in under two seconds with no
  dialog in between.
- **Touchpoints:** `src/main.rs`, `src/importer.rs`, `src/app.rs` (the window's `on_drop`).

### [x] V05 — The release page and README tell the truth per platform (P0)

**Verified 2026-12-19.** The README identifies the packages already published, including
the lack of RAW decoding in the Linux and Windows 0.2.0 archives. All five existing GitHub
release descriptions now list their own files, system requirements, and RAW capabilities.
The publishing workflow generates the next release table from `src/host.rs` and checks the
tracked tables for drift. The dry run confirmed asset names, download links, and checksum
generation. Minimum macOS and Windows versions are still unverified.

- **Problem:** The README says "macOS (Apple Silicon or Intel), Linux, or Windows" and lists what
  the other builds lack in one sentence of the release notes. The table at the top of this file
  is longer than that sentence.
- **Deliver:** A "Which download?" table in the README and in every release body: file, system
  requirements, and a capability row per platform generated from `host.rs` so it cannot drift.
  Update it as Epic B closes gaps.
- **Done when:** A reader knows before downloading whether their RAW files will open.
- **Touchpoints:** `README.md`, `docs/release-notes.md`, `src/host.rs`.

### [x] V06 — "A new version is available" (P1; S11)

**Verified 2026-12-19 on macOS and Linux.** Builds reporting 0.1.1 found 0.2.0 from the
live GitHub feed. On Ubuntu, the badge opened the exact release page. Packet captures showed
zero outbound application packets before consent, during a same-day relaunch, and after
switching automatic checks off. The one-time and due automatic checks each opened one HTTPS
connection. Version selection, consent, and the persisted daily limit passed the unit tests.
Windows is deferred.

- **Problem:** A GitHub download has no updater. S11 covers Sparkle on macOS only.
- **Deliver:** After DV2: an opt-in check of the GitHub releases feed at most once a day that
  sends nothing but the request, and a quiet badge in the header that opens the release page.
  Help → Check for Updates does it on demand. No download or install in the app for now.
- **Done when:** A user on the previous tag sees the badge within a day of a release, and a user
  who never opted in produces no network traffic (checked with a packet capture).
- **Touchpoints:** `src/prefs.rs`, `src/app.rs`, new `src/updates.rs`.

### [x] V07 — Camera cards and drives on every platform (P1)

**Verified 2026-12-19 on macOS and Linux within the current desktop scope.** On Ubuntu,
mounted test drives appeared under **From**. Mounting a card offered **Import from card**
while Laika was open. Removing it disabled import, and remounting it offered a fresh review.
The catalog referenced only the two photos under `DCIM`, and their checksums matched.
The MacBook Pro detected a mounted camera-card image and a separate drive image through the
native volume API, and both disappeared after detaching. Windows is deferred.

- **Problem:** `ingest.rs:76` looks for cards under `/Volumes` only.
- **Deliver:** Card and removable-drive detection for Linux (`/run/media/$USER`, `/media`) and
  Windows (removable drive letters), listed in the Import sheet's source list. When a card
  appears while Laika is open, a toast offers "Import from card".
- **Done when:** Inserting an SD card on each platform offers the import without a file dialog.
- **Touchpoints:** `src/ingest.rs`, `src/importer.rs`.

### [x] V08 — Bring a Lightroom library across (P2; S30)

**Verified 2026-12-19 on macOS and Linux.** A Lightroom-format test catalog preserved its
folder references, collection set, collections, virtual copy and its distinct membership,
flags, labels, and supported Develop settings. On Ubuntu, the File menu flow showed a
review before the destination changed. The Lightroom catalog and original checksums
matched after import. Windows is deferred.

- **Problem:** The likeliest new user already has a Lightroom catalog. Sidecar XMP carries
  ratings, keywords and develop settings but not collections, flags, labels or virtual copies.
- **Deliver:** File → Import from Lightroom Catalog…: read the `.lrcat` (SQLite) read-only for
  folders, collections, flags, labels, virtual copies and develop settings, with a summary of
  what will and won't carry over before anything is written.
- **Done when:** A test catalog with collections and virtual copies arrives with all of them.
- Current Develop settings come directly from the Lightroom catalog. Cross-platform
  sidecar sync remains part of V10.
- **Touchpoints:** new `src/lightroom.rs`, `src/importer.rs`.

---

## Epic B — The same app on every platform

### [x] V09 — RAW decoding on Linux and Windows (P0)

**Verified 2026-12-19 on Ubuntu and the MacBook Pro.** Eight checksum-pinned public RAW
fixtures cover NEF, CR2, CR3, ARW, RAF, ORF, RW2 and DNG. All decoded through the desktop
pipeline on both systems. A CI matrix now runs those fixtures on Linux and macOS.
Ubuntu also opened the Nikon Z 6 file from disk and rendered native-resolution loupe tiles.
Five independent 160 × 120 sensor windows matched the whole image within 0.004 in linear
RGB and took about 4–8 ms each. Sequential codecs and regions that need whole-image
highlight reconstruction use the shared whole-image decode.

The [camera and format list](docs/raw-support.md) is generated from the pinned FlashRaw
format table and Laika’s fixture manifest. The WebAssembly build uses FlashRaw 0.7.0 with
single-threaded decoding. Chromium imported the Nikon Z 6 RAW from the packaged build and
saved its smart preview and As-shot white balance. Windows validation remains deferred.

What the evaluation found, on 13 CC0 files from raw.pixls.us (Nikon Z 6 and D850, Canon 5D IV
CR2, Canon R10 and R6 III CR3, Sony A7 III, Fujifilm X-T3, Olympus E-M1 III, Panasonic S5,
Pentax K-1 II PEF and DNG, Leica Q2 DNG, iPhone 12 Pro ProRAW):

- **Every file decodes**, with FlashRaw and with `rawler`. FlashRaw's dependency tree is pure Rust
  (no C or C++), MIT OR Apache-2.0 throughout.
- **Speed:** a full-size decode takes 0.24–1.6 s on a Ryzen 9 7950X (`rawler`: 0.69–3.8 s) and
  0.14–0.65 s on an M1 Max (Core Image: 0.8–9 s for the same full render). Peak memory is about
  0.45–1.8 GB at full size, at or below `rawler`'s.
- **Colour:** compared with Core Image with its tone boost off, the median CIEDE2000 is 0.6–3.5
  on twelve files, the same as `rawler`'s or better. With FlashRaw's per-camera exposure offset
  and a phone DNG's gain map applied, as Laika now does, brightness matches within 0.3 EV on
  eleven files, and the iPhone file's median ΔE drops from 6.6 to 0.7. The exceptions are the
  Pentax PEF (−1.1 EV: FlashRaw's database offset for it disagrees with the same camera's DNG)
  and the Canon R6 III (−0.4 EV).
- **Parity threshold:** with As Shot on both systems, exposure-matched middle 80% crops and
  clipped pixels excluded, all thirteen files meet median CIEDE2000 ≤3.5 with Core Image’s
  tone boost off. At the shipping default tone, the observed threshold is ≤7.
- **Look:** against Core Image's default rendering, which Laika uses on a Mac, a RAW here starts
  0.6–1.2 EV darker and flatter. That is Apple's tone curve, not a decoding difference. Laika's
  camera-matching profile, fitted to the embedded JPEG, is how a user gets a camera-like start
  here.
- **Half-size demosaic** shifts colour on X-Trans (Fujifilm), so it is used for previews on Bayer
  sensors only.

What was built (step 2): linear light with the camera's exposure offset, its gain map,
highlights rebuilt above white, and the image turned upright. Previews are shrunk by an
unclamped box average, because the `image` crate's resize clips float pixels to 0..1. The old
`rawler` path in `camera_raw.rs` still has that clip. Also built:

- As-shot Kelvin and Tint from the white balance multipliers and the colour matrices, by the DNG
  method.
- Thumbnails from the embedded preview, with a half-size RAW decode when a file has none.
- Size and camera details for import: before this, import refused RAW files off macOS.
- Shot info for the lens matcher.
- The embedded JPEG as the camera-matching reference (step 4).

Debug builds compile FlashRaw optimised, so a preview takes under 1.6 s rather than 4 s or more.

Open points:

- **As-shot temperature** agrees with Core Image within 7% on eleven files. It differs on the
  Leica Q2 DNG (7238 K against Core Image's 5220 K) and the Fujifilm X-T3 (5012 K against
  6195 K). A numpy check gives the same values from the files' own matrices, so Core Image is
  using its own calibration. Tint differs by up to 13 units. Laika's Tint follows Lightroom's
  scale, where daylight reads about +10. Check both against Lightroom before relying on As-shot
  numbers across platforms. The rendering at As Shot is unaffected.
- **Lens corrections stored in the file** (Olympus, Panasonic, Fujifilm) are not applied here.
  Core Image applies them on a Mac.

- **Problem:** Off macOS a RAW file fails to decode. The import list accepts the extensions
  (`ingest.rs:22`), so a card imports and then shows errors. This is the largest single gap.
- **Deliver:**
  1. **Evaluate FlashRaw (DV1).** On S05's fixtures, on Linux and Windows, record: whether each
     file decodes, decode time, peak memory, and how far its linear output is from Core Image's
     on the Mac after white balance. Pin the version and review its dependencies. If it fails,
     switch to the `rawler` fallback DV1 names.
  2. Put FlashRaw behind `imaging::camera_raw`, which the web build already reads RAW through,
     and route `imaging::raw` to it when not on macOS. It supplies: linear
     light with the camera's colour matrix applied, As-shot white balance converted to Kelvin
     and Tint, its embedded preview for thumbnails (the `RAW_PREVIEW_EDGE` fast path), the
     cropped picture area, and shot info for the lens matcher. Laika applies EXIF orientation
     to the linear output itself.
  3. Full-resolution zoom off macOS uses FlashRaw's region decode in `imaging/tiles.rs`, not a
     full decode per tile.
  4. Camera-matching profiles need a reference rendering. Use the embedded JPEG where Core
     Image's isn't available.
  5. List the cameras covered (S29), generated from FlashRaw's format table.
  6. Move the web build from `rawler` to FlashRaw if its WebAssembly build holds up there, so
     there is one RAW path off macOS.
- **Done when:** S05's fixture set (NEF, CR2, CR3, ARW, RAF, ORF, RW2, DNG) decodes on all three
  platforms in CI, and the same file developed on macOS and Linux differs by less than a stated
  tolerance after white balance.
- **Touchpoints:** `src/imaging/decode.rs`, `src/imaging/raw.rs`, `src/imaging/camera_raw.rs`,
  `src/imaging/tiles.rs`, `Cargo.toml` (add `flashraw` for non-macOS targets; drop `rawler` once
  the tests and the web build no longer use it), `THIRD-PARTY-NOTICES.md`.

### [x] V10 — Metadata off macOS: XMP, IPTC, Trash (P0)

**Verified 2026-12-19 on Ubuntu and the MacBook Pro.** In Ubuntu's desktop app, a folder
imported its Lightroom-format sidecar with the rating, keywords and exposure intact.
Manual save, read-back and automatic XMP writes worked. Move to Trash preserved the RAW
checksum and wrote restore records for both the RAW and its sidecar.

Tests round-tripped XMP in JPEG, PNG, classic TIFF and a camera DNG, and checked ICC,
EXIF, IPTC and the export strip options. JPEG and TIFF exports also carry legacy IPTC-IIM.
Linux reads the primary packet of Adobe Extended XMP JPEGs and leaves their embedded
metadata intact. Windows is deferred.

- **Problem:** `metadata::read` and `write` return "needs macOS" elsewhere, so ⌘S, Read Metadata,
  automatic sidecars and Lightroom round-trips do nothing. Move to Trash is a stub.
- **Deliver:** The XMP packet code (`imaging/xmp.rs`, `tiff_xmp.rs`) is plain Rust; lift
  `metadata::io` off its macOS gate for sidecars first, then embedded XMP in JPEG, TIFF and DNG.
  Trash through the platform's own (the freedesktop Trash spec; the Windows Recycle Bin).
  Export writes EXIF, IPTC and the colour profile through the plain encoder
  (`imaging/encode/plain.rs`) with the same strip options as ImageIO's.
- **Done when:** The `metadata.rs` tests run on Linux and Windows, and a folder with
  Lightroom-written sidecars imports with ratings, keywords and develop settings on each.
- **Touchpoints:** `src/metadata.rs`, `src/xmp_sync.rs`, `src/culling.rs`, `src/imaging/encode/`.

### [x] V11 — Shortcuts in the platform's own language (P0)

**Verified 2026-12-19 on macOS and Linux.** The command table passed the completeness
and focus-context collision tests on the MacBook Pro and Linux. On Ubuntu, F11 entered
and exited native fullscreen, Ctrl+F focused Find, Ctrl+Q quit, Ctrl-click extended the
selection, and Ctrl-drag straightened a photo. The File menu and Crop screenshots used Ctrl
labels with no Command glyph. The app integration test passed on both platforms. Ctrl+Q is
reserved for Quit, and Laika assigns no command to Ctrl+H. Windows is deferred.

- **Problem:** Bindings are written `cmd-…`. Off macOS that is not Ctrl (confirm against the
  pinned `gpui-pre`), and tooltips, the user guide and the crop hint print ⌘ and ⌥ everywhere.
- **Deliver:** One table of commands with a binding per platform (Ctrl for ⌘ on Linux and
  Windows; resolve clashes such as Ctrl+Q and Ctrl+H deliberately). A single function renders a
  binding as text, used by every tooltip, menu and hint. F11 for full screen off macOS.
- **Done when:** A test asserts every command has a binding on each platform and no two commands
  share one in the same context; no ⌘ glyph appears in a Linux or Windows screenshot.
- **Touchpoints:** `src/shortcuts.rs`, `src/app.rs`, `src/ui.rs`, `docs/user-guide.md`.

### [x] V12 — Words that fit the machine (P0)

**Verified 2026-12-19 on macOS and Linux.** Ubuntu labels the root volume File System and
uses Show in Files in the folder and photo menus and after export. The photo and export
actions opened their containing folders in Thunar. A missing photo named the original and
pointed to Locate missing photo. A damaged import named the file and suggested another copy
or conversion. The Linux executable contained none of the Mac-specific display strings.
The MacBook Pro tests confirmed the Finder label and reveal command. The app integration
test passed on both platforms. Windows is deferred.

- **Problem:** Messages name the Mac, iCloud, Finder and System Settings on systems that have
  none of them.
- **Deliver:** A sweep of user-facing strings for platform nouns, behind small helpers
  ("Show in Finder" / "Show in Files" / "Show in Explorer"). Error messages follow one shape:
  what happened, to which photo, what to do next.
- **Done when:** A grep for "Mac", "Finder" and "iCloud" in non-macOS string paths is empty.
- **Touchpoints:** `src/file_manager.rs`, `src/imaging/decode.rs`, `src/folders_panel.rs`,
  `src/edit_in.rs`, `src/importer.rs`, `src/export_dialog.rs`.

### [x] V13 — HEIC, WebP and AVIF (P1)

**Verified 2026-12-19 on macOS and Linux.** Ubuntu imported a folder with Apple-encoded HEIC,
AVIF and WebP and kept the originals byte-for-byte. With the HEVC plugin hidden, it imported
AVIF and WebP and named the missing decoder for HEIC. Linux uses the installed libheif and
HEVC decoder. Laika packages omit both. The Linux AppImage includes dav1d for AVIF decoding.

WebP and AVIF exports at two quality levels round-tripped on Ubuntu and the MacBook Pro.
In the Ubuntu export dialog, the WebP estimate moved from 444.0 KB at quality 85 to 163.2 KB
at quality 35. The resulting WebP was 163,228 bytes and the AVIF matched its 2.44 MB estimate.
WebP embeds ICC, filtered EXIF and XMP. AVIF is sRGB with filtered EXIF. Windows is deferred.

- **Problem:** Phone photos are HEIC; they open only on macOS. Export has no web format.
- **Deliver:** Read HEIC/HEIF and AVIF on every platform and WebP everywhere; export WebP and
  AVIF with quality and a live size estimate (V42). HEVC decoding carries licence and patent
  questions off macOS: record the choice (system codec where one exists, otherwise a clear
  "HEIC needs …" message) before shipping a decoder.
- **Done when:** An iPhone folder imports on Linux and Windows, or says in one sentence why not.
- **Touchpoints:** `src/imaging/heif.rs`, `src/imaging/decode.rs`, `src/imaging/encode.rs`,
  `src/ingest.rs`, `src/export_dialog.rs`, `packaging/README.md`.

### [ ] V14 — Display colour on Windows and Linux (P1)

macOS and Linux X11 have **System**, **sRGB** and a chosen RGB matrix ICC profile in
Preferences. The active profile appears in the status line. macOS tags its preview surface
with the active profile. X11 follows the RandR output through colord, with X server ICC
properties as a fallback. Wayland and XWayland use an sRGB surface for compositor-managed
colour.

The two Display P3 preview patches matched on the MacBook Pro and Linux with zero difference
per 8-bit channel, against a tolerance of one level. Physical monitor measurements are still
pending. Windows is deferred.

- **Problem:** `display.rs` follows the display's colour space only on macOS. Elsewhere pixels
  go out as sRGB whatever the monitor is, so a wide-gamut screen oversaturates.
- **Deliver:** Read the monitor's ICC profile (Windows colour system; `colord` or the Wayland
  colour-management protocol on Linux) and convert the preview to it. A Preferences choice of
  "System", "sRGB" or a chosen profile, with the active one shown in the status line.
- **Done when:** A wide-gamut monitor shows the same patch colours as the macOS build within a
  measured tolerance.
- **Touchpoints:** `src/display.rs`, `src/imaging/space.rs`.

### [ ] V15 — Text watermarks everywhere (P1)

- **Problem:** A text watermark errors off macOS (`imaging/encode.rs:168`).
- **Deliver:** Draw text with the bundled IBM Plex faces through a Rust rasteriser, with a
  system font picker later. The same code serves text overlays (V39).
- **Done when:** The watermark tests pass on all three platforms with matching output.
- **Touchpoints:** `src/imaging/encode.rs`, `src/export_dialog.rs`.

### [ ] V16 — Subject and People masks off macOS (P2; L27)

- **Problem:** Select Subject, Background and People depend on Vision.
- **Deliver:** A bundled or first-use-downloaded segmentation model run locally, behind the
  existing `vision` interface. Licence and size review first; a download is a network call
  (DV2) and must ask.
- **Done when:** Select Subject produces a usable mask on the test portraits on Linux.
- **Touchpoints:** `src/imaging/detect.rs`.

### [ ] V17 — Tests run where the builds ship (P0)

- **Problem:** The release workflow builds four targets and tests none. Much of the suite is
  gated to macOS.
- **Deliver:** A push workflow running `cargo test` on macOS, Ubuntu and Windows, with a headless
  smoke test per platform that opens the window, imports a JPEG and a RAW fixture, moves a
  slider and exports. Un-gate tests as V09 and V10 land.
- **Done when:** A change that breaks decode or XMP on Linux fails CI.
- **Touchpoints:** `.github/workflows/`, `src/app_tests.rs`.

---

## Epic C — App shell and everyday experience

### [x] V18 — A menu bar on every platform (P0; S21, L49)

macOS has a native menu bar and Linux has an mkit menu bar with mouse and F10 navigation.
File, Edit, Photo, Develop, Library, View, Window and Help use the same registry as the
shortcuts. Menu availability follows the selection, module and active dialog. The user guide
table is generated with `cargo run --bin laika -- --write-shortcuts` and checked by a test.
The Linux menus were exercised on X11 and Wayland. The MacBook Pro regression suite passed,
and its native menu headings and Command-O binding were inspected. Windows is deferred.

- **Problem:** macOS has two menu items; Linux and Windows have no menus. Around 80 actions
  exist only as shortcuts and scattered buttons, so most of the app is undiscoverable.
- **Deliver:** One command registry (id, title, per-platform binding, enabled-when) feeding the
  native menu bar on macOS and an in-window menu bar (mkit `menu-bar`) on Linux and Windows:
  File, Edit, Photo, Develop, Library, View, Window, Help. Enabled state follows the selection
  and module.
- **Done when:** Every command reachable by a button or key is in a menu showing its binding,
  and the shortcut table in the user guide is generated from the registry.
- **Touchpoints:** `src/app.rs` (`actions!`, `key_bindings`), `src/main.rs`.

### [x] V19 — Command palette and shortcut sheet (P1)

Implemented for macOS and Linux. The palette uses the V18 registry to search available
commands, display platform shortcuts and put recently run commands first within the session.
The shortcut sheet groups bindings into General, Library and Develop. Keyboard activation
and command dispatch were verified on macOS and Linux (X11 and Wayland). Windows is deferred.

- **Problem:** With menus, a user can browse commands; they still can't search them.
- **Deliver:** ⌘K / Ctrl+K opens a palette over V18's registry (fuzzy search, recent first,
  binding shown). `?` opens a one-page shortcut sheet grouped by module.
- **Done when:** Any command can be run from the palette by typing three letters of its name.
- **Depends:** V18.

### [x] V20 — Preferences (P0; S22, L50)

Implemented on macOS and Linux. Preferences has seven tabs and saves changes to
`preferences.json`. Existing catalog backup and XMP choices and previous update consent
are used when opening preferences saved by older versions. GPU, thumbnail limits,
appearance and display changes take effect in the running app. The X11 workflow verified
relaunch, backup, XMP writes and thumbnail purge. The Wayland shortcuts and macOS native
shortcut and focus regression were verified. Windows is deferred.

- **Problem:** No Preferences window.
- **Deliver:** ⌘, / Ctrl+,: **General** (catalog at launch, backups, update check per DV2),
  **Files** (write XMP automatically or on save, external editors), **Appearance** (theme, UI
  scale, V23), **Performance** (cache sizes and purge, GPU on or off, with the adapter named),
  **Import** (default destination, naming, skip duplicates), **Display** (V14), **Privacy**
  (every network switch in one place, each off by default).
- **Done when:** Each setting persists in `preferences.json` and applies without a restart.
- **Touchpoints:** `src/prefs.rs`, `src/save.rs`, `src/xmp_sync.rs`, `src/thumbs.rs`.

### [x] V21 — Panels that resize, hide and remember (P0; L51)

Implemented on macOS and Linux. Develop and Library save their own layout in the catalog.
Develop adjustment sections support Solo Mode, and a section's header menu controls its
order and visibility. Linux X11 verified all three dividers, the visibility shortcuts,
and restart at 1100 × 700. Wayland verified photo actions in the hidden workspace.
The macOS native View menu and workspace regression passed. Windows is deferred.

- **Problem:** Both side panels are fixed-width constants and cannot be hidden. On the minimum
  1100 px window the photo gets what is left.
- **Deliver:** Draggable dividers with sensible limits; Tab hides side panels, Shift+Tab hides
  everything; F5–F8 for individual edges; filmstrip height by drag; solo mode for Develop
  panels (one open at a time); the layout persisted per module. Panel sections can be reordered
  and hidden from a right-click on their headers.
- **Done when:** The layout survives a restart, and Develop is usable in a 1100 × 700 window
  with both panels hidden.
- **Touchpoints:** `src/ui.rs` (`layout`), `src/develop.rs`, `src/library.rs`.

### [x] V22 — Undo everything (P0)

Implemented on macOS and Linux. The catalog's session history groups edits across the
selection and reports the action and photo count. Ordinary Develop edits still use the
active photo's history. Catalog-only removal is reversible, even from an empty catalog.
Move to Trash warns that Laika can't undo it. Linux X11 verified one Undo and Redo across
300 ratings, manual settings sync and Auto Sync. It also confirmed that catalog removal
leaves the original in place. Linux Wayland and the MacBook Pro verified keyboard Undo
and Redo. Windows is deferred.

- **Problem:** ⌘Z walks the active photo's develop history. Ratings, flags, labels, keywords,
  collection changes, metadata edits, removals and sync-to-selection cannot be undone.
- **Deliver:** A catalog-level undo stack for Library actions, with batch operations as one
  step, and a toast naming what was undone ("Undid: rating on 34 photos"). Develop keeps its
  per-photo history; ⌘Z picks the stack of whatever the user last touched. Destructive file
  operations (Trash) are not undoable and say so in their confirmation.
- **Done when:** Rating 300 photos by mistake is one ⌘Z, with a test per action kind.
- **Touchpoints:** `src/app.rs`, `src/catalog.rs`, `src/selection.rs`, `src/save.rs`.

### [x] V23 — Appearance: light theme, UI scale, type (P1; L50)

Implemented on macOS and Linux. Preferences follows the system by default and applies
Light, Dark, Editing and 90–150% UI scale as soon as they are selected. Laika explicitly
loads IBM Plex Sans and Mono. MacBook Pro and Linux X11 captures show the fonts and
matching neutral photo surrounds across all three palettes. X11 verified 150% at the minimum
window size and persistence on restart. Wayland followed live system appearance notifications.
Windows is deferred.

- **Problem:** One compact dark theme at 13/11 px type. Nothing adapts to a 4K laptop panel at
  100% scaling or to a user who wants larger text. Confirm that the bundled IBM Plex faces are
  what Linux and Windows actually render.
- **Deliver:** A UI scale setting (90–150%) applied to `COMPACT_DARK`'s tokens; a neutral-grey
  light theme and a darker "editing" theme (photo surrounds stay neutral in all of them); follow
  the system theme by default. The bundled font loaded explicitly on every platform.
- **Done when:** Switching theme or scale restyles every view without a restart, and the
  screenshots of all three platforms show the same typeface.
- **Touchpoints:** `src/ui.rs`, `src/main.rs`, `src/assets.rs`.

### [x] V24 — One place for background work (P1)

Implemented on macOS and Linux. The header's Activity list shows progress and cancellation
for file import, export, thumbnails, smart previews, metadata writes and mask searches.
Failures include the file or photo and the reason, and stay available after restart until
dismissed. Completed exports can reveal their destination. Native MacBook Pro and Linux X11
runs cancelled concurrent imports and exports, rolled back imported copies and kept completed
exports. X11 verified failure recovery after restart, and Wayland verified the export row.
Windows is deferred.

- **Problem:** Import, export, thumbnail building, smart previews, XMP writes and mask searches
  each report in their own corner or not at all.
- **Deliver:** An activity indicator in the header that opens a list of running and recent jobs
  with progress, cancel, and for failures the photo and the reason with "Show photo". Finished
  exports offer "Show in folder". A failed job never disappears without being seen.
- **Done when:** With an import and an export running at once, both show progress in one list
  and each cancels cleanly.
- **Touchpoints:** `src/app.rs` (jobs), `src/importer.rs`, `src/export.rs`.

### [x] V25 — Before and after, properly (P1)

Develop has all four layouts on macOS and Linux. Both sides share zoom, pan and the
current framing. The divider reuses the developed images while dragging. The catalog
remembers the layout and divider position and stores a per-photo Before baseline.
Both copy commands support undo. The MacBook Pro verified all four layouts and tracked
the divider across a zoomed photo. Linux X11 and Wayland verified the revealed pixels and
round-tripped both copy commands through the catalog. Windows is deferred.

- **Problem:** Before/after is a whole-image toggle on `\`.
- **Deliver:** Lightroom's four modes (side by side and split, each left/right or top/bottom)
  with a draggable divider, zoom and pan linked, and "copy before to after" / "after to before".
- **Done when:** A divider dragged across a zoomed photo shows the original on one side with no
  lag behind the pointer.
- **Touchpoints:** `src/develop.rs`, `src/zoom.rs`, `src/reference.rs` (the split it already has).

### [x] V26 — Guidance where the user is looking (P1)

Develop has control-specific hover help and keyboard bindings on macOS and Linux.
Panel headers open their task pages in Laika Help. The guide is bundled with the app
and the site builds the same Markdown at its Help route. Three dismissible hints
cover Before and After, catalog storage, and slider reset. Preferences record each
hint when shown, so it stays dismissed after relaunch. Linux X11 and Wayland verified
panel help, slider hover, and hint persistence. The MacBook Pro app regression
verified panel help and slider hover. Windows is deferred.

- **Problem:** Develop is a long stack of panels with dense controls and no hints. The user
  guide is long and written for a developer.
- **Deliver:** Tooltips on every control with its name, what it does in one line and its
  binding. A `?` on each panel header opens that panel's help section. Three first-use hints at
  most (reset a slider by double-click, `\` for before/after, where edits are stored), each
  shown once and dismissable for good. Rewrite `docs/user-guide.md` as task pages (S25).
- **Done when:** Every control in Develop answers "what does this do" on hover.
- **Touchpoints:** `src/develop.rs`, `src/look_panels.rs`, `docs/`.

### [ ] V27 — Large catalogs stay quick (P1; L31, S19)

- [x] Virtualized the Library and Develop filmstrips. Wheel scrolling and the scrollbar reach
  every filtered photo. The strip builds the visible cells and one extra cell at each edge.
- [x] Added a generated 50,000-photo catalog and a macOS and Linux CI workflow for catalog
  open, grid scroll, filmstrip seek, filtering, first Develop preview, and resident memory.
- [x] Passed the local release budgets on the MacBook Pro and in Ubuntu 24.04. The release
  regression runs passed 499 macOS tests and 472 Linux tests. [Benchmark instructions](docs/catalog-performance.md).
- [ ] Verify the budgets on the slowest hosted CI runner. Windows remains deferred.

| Local check | MacBook Pro | Ubuntu 24.04 | Budget |
| --- | ---: | ---: | ---: |
| Catalog open | 0.46 s | 0.79 s | 3 s |
| Grid scroll, p95 | 4.14 ms | 15.37 ms | 16.67 ms |
| Filmstrip seek, p95 | 3.93 ms | 13.83 ms | 16.67 ms |
| Filter change | 17.75 ms | 52.21 ms | 100 ms |
| First Develop preview, p95 | 15.61 ms | 73.57 ms | 150 ms |
| Resident memory | 640 MB | 322 MB | 1,500 MB |

- **Problem:** The filmstrip shows 40 frames around the selection. Nothing has measured 50 000
  photos.
- **Deliver:** As S19: a virtual filmstrip, a generated 50 000-photo catalog, and budgets for
  open, scroll, filter and photo switch, run on all three platforms.
- **Done when:** The budgets in L52 pass on the slowest CI runner.

### [ ] V28 — Keyboard and screen-reader floor (P1; S32, L53)

- **Deliver:** As S32, checked with VoiceOver, NVDA and Orca: roles and labels on the grid,
  filmstrip, histogram and map; visible focus everywhere; reduced motion honoured.
- **Done when:** The cull path (grid, flag, rate, filter, export) completes with keyboard alone
  on each platform.

---

## Epic D — Lightroom's basics still missing

### [x] V29 — Heal, clone and red eye (P0; L30, S23)

macOS and Linux now have spot and brush Heal and Clone tools with size, feather, opacity,
automatic source selection and a draggable source. Visualize Spots reveals dust, and eye
correction supports people and pets. Retouch edits save with Develop history and apply to
previews, zoom tiles, and exports. Windows is deferred. V37 tracks larger object removal.

The 30-spot sky fixture healed in the preview and 16-bit export. At 1904 × 1448, CPU preview
development took 26 ms on the MacBook Pro and 57 ms on Ubuntu 24.04. Release tests also
verified dragging the source, Undo and Redo, and catalog persistence.

- **Problem:** Two toolbar buttons lead to "not available yet".
- **Deliver:** L30 in two steps. First: spot heal and clone with size, feather and opacity, an
  auto-picked source the user can drag, Visualize Spots, and red eye. Then: content-aware
  remove for larger objects (V37). Until the first step ships, hide both buttons.
- **Done when:** No control in a release build says "not available yet"; 30 dust spots on a sky
  heal with the preview staying interactive.
- **Touchpoints:** `src/develop.rs`, `src/imaging/` (new retouch stage), `src/imaging/gpu.rs`.

### [x] V30 — Stacks (P1; L35)

Grid and Timeline share stack covers, counts, and expansion. File import groups same-folder
RAW and JPEG pairs by default, with a switch in Preferences. External edit copies join the
original's stack. A generated 600-frame shoot grouped into 50 bursts at a two-second threshold,
and each burst expanded in place. The app tests also cover the import switch, undo, and reload.
[Stack guide](docs/help/stacks.md).

- **Deliver:** As L35, plus RAW+JPEG pairs stacked on import by default with a Preferences
  switch, and stacks honoured by the Timeline (V52).

### [x] V31 — Keyword list (P1; L36)

Keyword suggestions match names and synonyms and use recent and co-occurring tags. The
Keyword List shows hierarchy and counts and supports sets, Painter, and UTF-8 Lightroom keyword
lists. Renaming updates photos and sets. Hierarchical keywords round-trip through XMP, including
JPEG, PNG, TIFF, and WebP exports. AVIF export carries EXIF.
[Keyword guide](docs/help/keyword-list.md).

The V30 and V31 release suites passed 507 tests on the MacBook Pro and 480 on Ubuntu 24.04.
Windows is deferred.

- **Deliver:** As L36. Suggestions come first, since typing is how most users tag.

### [x] V32 — Metadata panel and batch editing (P1; L37)

The Metadata panel offers Default, EXIF, IPTC, Location, and Minimal views. Descriptive,
creator, rights, contact, and location fields support batch editing with a Mixed indicator.
Metadata presets can be applied in Library or on file import. A test applied a copyright
preset to 300 photos and verified every file's XMP. Release suites passed 509 tests on the
MacBook Pro and 482 on Ubuntu 24.04. Windows is deferred. [Metadata guide](docs/help/metadata.md).

- **Deliver:** As L37. Edit Capture Time moves to V50 because the Timeline and GPX matching
  depend on it.

### [x] V33 — Rotate, flip and one-key straighten (P1)

The primary-modifier bracket keys rotate the selection from Library or Develop. The Photo
menu has horizontal and vertical flips, and Crop Auto uses the Upright line detector.
Orientation travels with the catalog and XMP edits and is applied to rendered pixels.

On macOS and Ubuntu, the app test rotated a 20-photo selection back upright with one
keypress and reversed that edit with one Undo. It also leveled a rotated and mirrored horizon
with Crop Auto. Release suites passed 511 tests on the MacBook Pro and 484 on Ubuntu 24.04.
Windows is deferred. [Crop and orientation guide](docs/help/crop.md).

- **Problem:** Rotating a sideways photo is the commonest single edit. Confirm what exists
  beyond the crop tool's aspect swap and the Transform panel's rotate slider.
- **Deliver:** ⌘[ and ⌘] rotate 90° from Library and Develop, on a selection; flip horizontal
  and vertical in the Photo menu; an **Auto** straighten button in the crop tool using the
  edge finder behind Upright (`perspective.rs` `upright`).
- **Done when:** A selection of 20 sideways photos is fixed in one keypress and one undo.
- **Touchpoints:** `src/crop.rs`, `src/imaging/geometry.rs`, `src/imaging/perspective.rs`.

### [ ] V34 — Sky masks that pass their own check (P1; L27)

- **Deliver:** Close L27's open check (Select Sky without brushing on 75% of the landscape
  set), or label the tool "Sky (beta)" in the interface until it does.

### [x] V35 — Develop for people who don't know the sliders (P1)

Quick is open by default at the top of Develop on macOS and Linux. It combines tone and white
balance in one Auto edit, shows preset previews from the active photo with Amount, and offers
Light, Colour, Warmth, Detail, Crop and Export. Its collapsed state is saved per catalog.

The end-to-end test improved a photo and exported a JPEG with all detailed panels closed. The
release suites passed 512 tests on the MacBook Pro and 485 on Ubuntu 24.04. Windows is deferred.

- **Problem:** Develop opens on the full Lightroom panel stack. A newcomer wants a better
  picture in two clicks.
- **Deliver:** A **Quick** strip at the top of the right panel: Auto (tone and white balance
  together), a row of preset thumbnails rendered from the current photo with Amount, and five
  plain sliders (Light, Colour, Warmth, Detail, Crop button). Everything it does is ordinary
  settings, visible in the full panels below and in history. Collapsible, remembered.
- **Done when:** A first-time user improves a photo and exports it without opening a panel.
- **Touchpoints:** `src/develop.rs`, `src/preset_panel.rs`, `src/look_panels.rs`.

### [ ] V36 — Enhance, merge, people, video, print (P2; L39, L44, L46, L47, L41)

- [x] [L47 Video files in the catalog](backlog.md#x-l47--video-files-in-the-catalog) on macOS and
  Linux. Mixed cards import photos and videos together. Clips show duration in Grid, can be
  found by name or keyword, and play in Library Loupe. Loupe saves a trimmed MP4 or captures
  a PNG still. The workflow uses system FFmpeg. Windows is deferred.
- [x] [People (L39)](backlog.md#x-l39--people-face-detection-and-recognition) on macOS and Linux.
  The opt-in catalog index supports suggestions, Person filters and keyword export to XMP.
- [ ] Enhance (L46), Photo Merge (L44), and Print (L41) remain in the parity backlog.

The mixed-card regression verified playback, persisted catalog metadata, a trimmed MP4 with
its audio track, and still capture. The release suites passed 512 tests on the MacBook Pro and
485 on Ubuntu 24.04.

---

## Epic E — Pixelmator's reach

Scope is set by DV4: single-file editing, retouching, text, cut-outs. No pixel layers.

### [ ] V37 — Remove: paint over an object and it goes (P1)

- **Problem:** Pixelmator's Repair tool is its best-known feature. V29's spot heal handles dust,
  not a lamp post.
- **Deliver:** A Remove brush that fills the painted region from its surroundings (patch-based
  first; a local model later under the same rules as V16). Each stroke is a retouch item in the
  settings, listed, hideable and deletable.
- **Done when:** Removing a small object from grass or sky leaves no visible seam at Fit on the
  test set.
- **Depends:** V29.

### [ ] V38 — Cut out the subject (P1)

- **Problem:** Subject masks exist for local adjustments. Nothing exports the subject alone.
- **Deliver:** **Remove Background** in the Photo menu: makes a subject mask, shows it on a
  checkerboard, allows brush refinement with the Masks tools, and exports PNG or TIFF with
  alpha. Optionally fills the background with a colour or a blur of the original.
- **Done when:** A portrait exports as a PNG with clean edges on hair at 100%.
- **Depends:** V16 off macOS.
- **Touchpoints:** `src/masking.rs`, `src/imaging/masks.rs`, `src/imaging/encode.rs`.

### [ ] V39 — Text and shapes (P1)

- **Problem:** Adding a caption, an arrow or a logo to a picture needs another app.
- **Deliver:** An **Annotate** tool: text (bundled and system fonts, size, colour, alignment,
  shadow), rectangles, ellipses, lines and arrows, and a placed image (logo). Items are vector,
  stored in the photo's settings, listed in a panel using the Masks panel's layer list, and
  rendered at export resolution. Copy and paste across photos like any setting.
- **Done when:** A title over a photo exports sharp at full size and survives a crop change.
- **Depends:** V15.
- **Touchpoints:** new `src/annotate.rs`, `src/imaging/` (overlay stage after effects).

### [ ] V40 — Borders, canvas and sizes for sharing (P2)

- **Deliver:** Export options for a border (colour, width, inner mat), fit-to-canvas with
  padding for fixed aspect ratios (1:1, 4:5, 9:16) with a blurred or solid fill, and export
  presets named for where the picture is going.

### [ ] V41 — Clipboard and drag-out (P1)

- **Problem:** Nothing in the app touches the clipboard.
- **Deliver:** Copy the developed photo as an image (⌘C in Loupe and Develop); paste an image
  from the clipboard as a new photo saved beside the catalog; drag a thumbnail out of the grid
  into another app as a rendered JPEG, with a modifier for the original file.
- **Done when:** Copy in Laika, paste into a chat app, on each platform.
- **Touchpoints:** `src/app.rs`, `src/library.rs`, `src/export.rs`.

### [ ] V42 — Save a Copy and export with a live size (P1)

- **Problem:** Export is a full dialog built for batches. A single-photo user wants "save this
  as a JPEG here".
- **Deliver:** **Save a Copy…** (⌘⇧S): the system save dialog with format and quality, beside
  the original by default. In the export dialog, a preview pane showing the result at the chosen
  quality with its file size, updating as settings change.
- **Done when:** One photo goes from Develop to a JPEG on the desktop in three interactions.
- **Touchpoints:** `src/export_dialog.rs`, `src/export.rs`.

### [ ] V43 — Layers, painting, effects gallery (not planned)

Recorded so the scope is a decision. Blend-mode pixel layers, brushes that paint colour, and a
filter gallery are outside the settings model. Revisit only if V39's overlay stage proves that
placed images with blend modes cover the real demand.

---

## Epic F — Timeline

**Today:** `T` shows the current source grouped by capture day, newest first, in rows two
columns denser than the grid, with a scrubber on the right that marks years and months, follows
the scroll and jumps on click or drag (`timeline.rs`). Days are found by parsing the display
string (`"Sep 28, 2026 · 19:00"`, split on `·`, month matched against English abbreviations),
not from `captured_at`. Day is the only level.

**Goal:** time is the default way into a large archive, as it is in Apple Photos and Google
Photos, with Lightroom's selection, rating and filter behaviour intact inside it.

### [x] V44 — A time model the Timeline can trust (P0 for this epic)

Timeline groups photos by stored local capture time. New imports keep EXIF offsets or infer
an offset from GPS timestamps when possible. The catalog migration keeps older numeric dates
with unknown offsets. Undated appears last and offers an undoable Use File Dates action.
Each catalog remembers whether its Timeline day starts at midnight or 04:00.

Tests covered a midnight crossing, shots taken in different time zones, undated scans,
and the saved day boundary and file-date repair. Release suites passed 513 tests on macOS
and 486 on Ubuntu 24.04. Windows is deferred.

- **Problem:** Grouping reads a formatted string, so it breaks under any other date format or
  locale. `captured_at` is seconds since the epoch with no record of the camera's time zone, so
  a photo taken at 23:30 abroad can land on the wrong day. Photos with no capture date have no
  defined place.
- **Deliver:** Store local capture time and UTC offset (EXIF `OffsetTimeOriginal`, else the
  offset implied by GPS, else "unknown, treated as local") in the catalog with a migration.
  Group from those fields. An **Undated** section at the end, with the file date offered as a
  one-click fix. Day boundaries optionally at 04:00 so a night out stays one day.
- **Done when:** Tests cover a midnight-crossing shoot, two time zones in one trip, and undated
  scans; no code path parses the display string.
- **Touchpoints:** `src/catalog.rs`, `src/db/sqlite.rs` (migration), `src/ingest.rs`,
  `src/timeline.rs`.

### [x] V45 — Years, months, days (P0)

Years shows one representative tile per month with its photo count. Months shows one justified
preview strip per day and a date picker for the opened month. Days shows all photos for each
date. Sticky headings follow the active section, and pointer zoom keeps the date in view.
Verified the two-click path to every day in a 50,000-photo test catalog, plus sticky headings
and pointer anchoring in the app. Release suites passed on the MacBook Pro (515 tests) and
Ubuntu (488 tests). Windows remains deferred.

- **Problem:** One zoom level. Ten years of photos is a very long scroll of day headers.
- **Deliver:** Three levels switched by pinch, Ctrl/⌘-scroll, `=`/`-`, or a segmented control:
  **Years** (a tile per month with a representative photo and a count), **Months** (a justified
  strip per day), **Days** (the current view). Zooming keeps the date under the pointer fixed.
  Sticky headers at every level. Representative photos prefer picks and high ratings.
- **Done when:** From Years, two clicks reach any day in a 50 000-photo catalog, and zooming
  never loses the place.
- **Touchpoints:** `src/timeline.rs`, `src/gallery.rs` (justified layout), `src/thumbs.rs`.

### [x] V46 — Events (P1)

Timeline Events groups shoots by an adjustable capture-time gap, with a two-hour default.
Sparse days share date-range headings. Event names, cover photos, splits, and merges persist
in the catalog and support undo. A two-week test trip condensed to eight sections. Tests
verified edits after reopening SQLite and exercised the Timeline controls on the MacBook Pro
(518 passing release tests) and Ubuntu (491 passing release tests). Windows remains deferred.
Distance grouping and place-based names follow the location and place work in V53 and V62.

- **Problem:** A day is a calendar unit, not a shoot. A wedding spans midnight; a quiet week is
  seven near-empty headers.
- **Deliver:** Automatic events from gaps in capture time (default two hours, adjustable), and
  from distance once photos have locations (V53). An event has a title (editable; defaulting to
  date and place, V62), a key photo, and can be merged with a neighbour or split at a photo.
  Sparse days fold into one "12–18 March · 9 photos" row. Events are stored, so edits persist.
- **Done when:** A two-week trip reads as a handful of named events instead of fourteen
  headers, and a manual split survives a restart.
- **Depends:** V44.
- **Touchpoints:** `src/timeline.rs`, `src/catalog.rs`, `src/db/sqlite.rs`.

### [x] V47 — Headers that do things (P0)

Timeline headings select their photos and show counts for picks, rejects, and unrated photos.
Shift-click selects across headings. The hover and right-click menus provide Select,
Collapse or Expand, New Collection from…, Export…, and Develop first. Sections remember
their collapsed state in the catalog. A desktop test opened Saturday’s Export dialog in two
actions and verified that it included a matching photo inside a collapsed stack while honoring
the selected source. Release suites passed on the MacBook Pro (518 tests) and Ubuntu (491 tests).
Windows remains deferred.

- **Problem:** A day header is a label and a count.
- **Deliver:** Click a header to select its photos (Shift to extend across headers); a hover
  menu and right-click with Select, Collapse, New Collection from…, Export…, Develop first.
  Each header shows counts of picks, rejects and unrated, so an unculled shoot is visible at a
  glance. Collapsed state is remembered.
- **Done when:** "Export everything from that Saturday" is two interactions.
- **Touchpoints:** `src/timeline.rs`, `src/selection.rs`, `src/collections.rs`.

### [x] V48 — A scrubber that shows the archive's shape (P1)

The Timeline scrubber shows a density bar for each photographed month, accents the busiest
month, and spaces year labels according to the rail height. Hover and drag display the month
and photo count. Keyboard travel works by month, year, and archive endpoints, including
with the rail hidden. The calendar pop-over shows shooting-day density and jumps to Days.
Verified on the MacBook Pro (519 passing release tests) and Ubuntu (492 passing release tests).
Windows remains deferred.

- **Problem:** The scrubber marks where months begin, with equal weight for 3 photos and 3 000.
- **Deliver:** A density bar per month beside the marks; a tooltip while hovering or dragging
  with the date and photo count; year labels that thin out as the archive grows; keyboard
  travel (Page Up/Down by month, Home/End, ⌘↑/⌘↓ by year); an optional calendar pop-over with a
  heat map of shooting days for jumping to a date.
- **Done when:** The busiest month of the archive is recognisable without scrolling.
- **Touchpoints:** `src/timeline.rs` (`render_scrubber`).

### [x] V49 — Time as a filter, everywhere (P1)

Choose Range or Shift-drag on the Timeline scrubber to filter the current source by
camera-local capture dates. The date chip stays active in Grid, Loupe, and the Develop
filmstrip after pressing D. The Dates tree offers year, month, and day sources with counts.
The built-in On this day collection finds photos from the same calendar date in earlier years.
Verified across time zones and a 04:00 day boundary on the MacBook Pro (521 passing release
tests) and Ubuntu (494 passing release tests). Windows remains deferred.

- **Problem:** The Timeline is a view of one source. Its date range does not reach the Grid, the
  filmstrip or smart collections.
- **Deliver:** Drag a range on the scrubber to filter the current source to it; the range shows
  as a chip in the filter bar and applies in Grid, Loupe and the Develop filmstrip. A **Dates**
  section in the left panel (year → month → day with counts) as a source. "On this day" as a
  built-in smart collection.
- **Done when:** A date range set in the Timeline is still in force after pressing `D`.
- **Touchpoints:** `src/filter.rs`, `src/filter_bar.rs`, `src/smart.rs`, `src/folders_panel.rs`.

### [x] V50 — Fix capture times (P0)

**Edit Capture Time…** supports shifts, named time zones and UTC offsets, an exact first
capture time, and synchronization by matching two shots. The preview groups corrections by
Timeline day. Local file corrections and their undo update `exif:DateTimeOriginal` in XMP
sidecars. JPEG and RAW originals stayed byte-identical in the round-trip tests.

Verified that one +7 h shift moved 400 photos across the 04:00 Timeline day boundary and
one undo restored all 400. The release suites passed 526 tests on the MacBook Pro and 498 on
Ubuntu. Windows remains deferred.

- **Problem:** A camera left on home time, or two bodies a few minutes apart, puts photos in
  the wrong order and the wrong day. There is no way to correct it. GPX matching (V59) is
  useless without it.
- **Deliver:** **Edit Capture Time…** on a selection: shift by an amount, set a time zone, or
  set an exact time for the first photo with the rest following. A "sync two cameras" helper:
  pick one photo from each of the same moment. A preview of where the photos will land in the
  Timeline before applying. Written to XMP (`exif:DateTimeOriginal`), never to the original
  file unless asked; undoable (V22).
- **Done when:** A +7 h shift on 400 photos moves them to the right days in one step and one
  undo.
- **Depends:** V44, V10.
- **Touchpoints:** `src/metadata.rs`, `src/catalog.rs`, `src/xmp_sync.rs`.

### [x] V51 — Fast at 50 000 (P0)

The Timeline caches calendar sections and requests thumbnails only for painted rows. Single
rating and capture-date edits update affected sections and invalidate their cached month and
year layouts. The macOS and Ubuntu CI workflow runs a dedicated 50,000-photo Timeline benchmark.

| 50,000-photo benchmark | MacBook Pro | Ubuntu 24.04 | Budget |
| --- | ---: | ---: | ---: |
| Slowest model build across Days, Months and Years | 21.76 ms | 37.79 ms | 50 ms |
| Highest scroll p95 across the three scales | 2.86 ms | 12.89 ms | 16.67 ms |
| Single rating update | 0.67 ms | 1.37 ms | 16.67 ms |
| Single capture-date update | 0.85 ms | 2.12 ms | 16.67 ms |

Thumbnail demand matched the visible photos at all three scales on both hosts. The release suites
passed 526 tests on macOS and 498 on Ubuntu. Windows remains deferred.
See [the benchmark instructions](docs/catalog-performance.md).

- **Problem:** The model is rebuilt from every visible photo whenever the set or column count
  changes, hashing every id first (`timeline_model`).
- **Deliver:** Budgets: model build under 50 ms at 50 000 photos, scroll at display refresh,
  thumbnails requested for visible rows only. Incremental updates when one photo's rating or
  date changes. Month and year tiles cached like thumbnails.
- **Done when:** The budgets are benchmarks in CI (V27).
- **Touchpoints:** `src/timeline.rs`, `src/thumbs.rs`.

### [x] V52 — Bursts and duplicates fold up (P2)

Days shows a counted stack cover with in-place expansion. Months shows one counted preview
per stack, even when it is expanded in Days. The month tiles in Years show their stack totals
and the photo count for a stack used as the cover. Auto-Stack by Capture Time in a dated
heading applies to that section’s matching photos and creates one undo step.

Verified section scope, expansion, overview counts, undo, redo, and catalog reload. Release
suites passed 527 tests on the MacBook Pro and 499 on Ubuntu. Windows remains deferred.

- **Deliver:** With V30, stacks show as one tile with a count in every Timeline level, and
  auto-stack by capture time is offered from a header's menu.
- **Depends:** V30.

---

## Epic G — Places (the geotag view)

**Today:** GPS coordinates are read on import (ImageIO on macOS, `kamadak-exif` elsewhere) into
`Exif::location`, shown as numbers in the Metadata panel, and available as a Location column in
the filter bar. Export can strip location (`imaging/encode.rs:66`). There is no map, no way to
set or change a location, and no place names. This epic replaces L38.

**Goal:** see where photos were taken, place the ones that have no location, and use place as
freely as date for finding things. All of it works offline; detail tiles are optional (DV3).

The Map and geotagging ship on macOS and Linux. Windows remains deferred.
See [Map help](docs/help/places.md) for tagging, GPX matching, and private places.

### [x] V53 — Location as catalog data (P0 for this epic)

The migration indexes effective GPS and preserves the camera fix. Location edits carry provenance
in the catalog and XMP. Verified correction reload, bounding-box queries, and sidecar round trips.

- **Problem:** Location lives inside the read-only EXIF struct. It cannot be edited, indexed or
  told apart from a user's correction.
- **Deliver:** Catalog columns for latitude, longitude, altitude and direction, each with its
  origin (file, user, GPX, copied), indexed for bounding-box queries, with a migration that
  fills them from existing EXIF. Read and write XMP `exif:GPS…` (V10). Location joins the
  settings that copy, paste and sync, and the undo stack (V22).
- **Done when:** A corrected location survives restart, round-trips through a sidecar, and the
  original file's own GPS is still recoverable.
- **Touchpoints:** `src/catalog.rs`, `src/db/sqlite.rs`, `src/metadata.rs`, `src/ingest.rs`.

### [x] V54 — The map view (P0)

Map opens with **M** and uses the current Library source and filters. The bundled terrain,
borders, city labels, filmstrip and Metadata panel work with networking disabled.

- **Problem:** No map.
- **Deliver:** A seventh Library view, **Map** (`M`): pan, scroll-zoom, pinch, double-click
  zoom, a scale bar and attribution. The bundled offline base (DV3) shows coastlines, borders,
  major cities and terrain shading down to roughly region level. It shows the current source
  and filter, like every other view. The filmstrip stays below and the Metadata panel stays
  usable.
- **Done when:** With the network cable out, the map opens and shows a trip's photos in the
  right country and city.
- **Touchpoints:** `src/app.rs` (`LibraryView`), new `src/map.rs`, `assets/` (base map data and
  its licence).

### [x] V55 — Detail tiles, on the user's say-so (P1)

The Map starts offline. Verified raster MBTiles with zero network syscalls on Linux and ran
the Map with networking disabled. With consent, the same uncached public street tile fetched
and decoded in 89 ms on the MacBook Pro and 58 ms on Linux.

- **Problem:** A bundled world map can't show streets.
- **Deliver:** After DV2 and DV3: an "Online map detail" switch, off by default, offered once
  from the map with a plain explanation of what is requested and from whom. Tiles cached on
  disk under a cap (V20), fetched only for the viewport, with the provider's attribution shown.
  A tile URL field for users with their own source, and support for a local tile archive for
  detailed offline maps.
- **Done when:** With the switch off, a packet capture shows nothing while using the map; with
  it on, a zoom to street level sharpens within a second on a normal connection.
- **Touchpoints:** `src/map.rs`, `src/prefs.rs`, new `src/tiles_net.rs`.

### [x] V56 — Pins and clusters (P0)

| 50,000-photo benchmark | MacBook Pro | Ubuntu 24.04 | Budget |
| --- | ---: | ---: | ---: |
| Pan p95 | 3.60 ms | 14.67 ms | 16.67 ms |
| Zoom p95 | 3.56 ms | 15.29 ms | 16.67 ms |

See [the benchmark instructions](docs/catalog-performance.md).

- **Problem:** Tens of thousands of points cannot each be a marker.
- **Deliver:** Thumbnail pins that merge into count badges as the map zooms out and split as it
  zooms in. Hover shows a strip of the cluster's photos; click selects them and scrolls the
  filmstrip; double-click zooms to fit. Selecting photos in the filmstrip highlights their pin.
  "Show on map" from any photo's context menu in any view. Pins show direction where the file
  has it.
- **Done when:** 50 000 located photos pan and zoom at display refresh, and selection stays in
  step both ways.
- **Touchpoints:** `src/map.rs`, `src/selection.rs`, `src/thumbs.rs`.

### [x] V57 — Place photos by hand (P0)

Verified that dragging a 200-photo selection tags the batch, with one step each for undo and redo.

- **Problem:** Most camera photos have no GPS, and there is no way to give them one.
- **Deliver:** Drag photos from the filmstrip or grid onto the map to place them; drag a pin to
  move it (with a confirmation naming how many photos move); right-click the map for "Place
  selected photos here"; Copy Location and Paste Location; Remove Location. An **Untagged**
  toggle in the map's toolbar filters the filmstrip to photos without a location, using the
  filter bar's existing "No location" value. Every action is one undo step.
- **Done when:** A shoot of 200 untagged photos is placed in one drag and removed in one undo.
- **Depends:** V53, V22.
- **Touchpoints:** `src/map.rs`, `src/library.rs` (drag source), `src/filter.rs`.

### [x] V58 — Find a place by name, offline (P0)

The warm offline gazetteer returned Reykjavík for `reykj` in 6 ms on the MacBook Pro and
11 ms on Linux.

- **Problem:** Placing a photo means finding the spot first, and panning a world map is slow.
- **Deliver:** A search field on the map backed by a bundled gazetteer (GeoNames' city list is
  CC BY 4.0: credit it in the notices). Typing a city, region or country jumps there. Recent
  and saved places (V60) rank first. Coordinates pasted in any common format are understood.
  With V55 on, an online geocoder may extend it to addresses, under the same consent.
- **Done when:** "reykj" offers Reykjavík with no network, in under 50 ms.
- **Touchpoints:** `src/map.rs`, `assets/` (gazetteer), `THIRD-PARTY-NOTICES.md`.

### [x] V59 — GPX tracks (P1)

A 300-photo fixture checks clock correction and interpolation while leaving captures in the
tracking gap untagged.

- **Problem:** A phone or watch records the route; the camera records none of it.
- **Deliver:** Import one or more GPX files; draw the track on the map coloured by time; match
  the selected photos to it by capture time with a time-zone and clock-offset control, a live
  preview of where each photo lands, interpolation between points, and a maximum gap beyond
  which a photo stays untagged. The offset found can be applied to capture times too (V50).
- **Done when:** A day's 300 photos land on the walked route with one adjustment of the offset,
  and photos taken while the tracker was off are left alone.
- **Depends:** V50, V53.
- **Touchpoints:** new `src/gpx.rs`, `src/map.rs`.

### [x] V60 — Saved places and privacy (P1)

Verified that the Original export preset strips GPS and IPTC location fields for a photo in a
private place. The export report counts protected photos.

- **Problem:** Home is the commonest location in any archive and the one that shouldn't leak.
  Export has a strip-location switch, set per export and easy to forget.
- **Deliver:** Named places with a radius, listed in the left panel, drawn on the map, usable
  for one-click tagging ("at Studio"). A place can be marked **private**: photos inside it
  export without GPS and without place names whatever the export preset says, and the export
  summary states how many were stripped.
- **Done when:** A test exports a photo inside a private place with full-metadata settings and
  the file has no GPS tags.
- **Touchpoints:** `src/catalog.rs`, `src/export.rs`, `src/imaging/encode.rs`, `src/map.rs`.

### [x] V61 — Place names (P1)

Text search finds an Iceland photo whose camera GPS is its only location metadata.

- **Problem:** Coordinates mean nothing in a filter column or a search box.
- **Deliver:** Offline reverse lookup from the gazetteer and bundled country and region
  outlines into Country, State/Region, City and (where a saved place matches) Sublocation.
  Stored as suggested values distinct from user-entered ones, written to the IPTC location
  fields on save only if the user accepts them (a Preferences default). The filter bar's
  Location column shows names in a hierarchy; text search matches them.
- **Done when:** Searching "Iceland" finds photos tagged only by camera GPS, with no network.
- **Depends:** V53, V58, V32 (the fields in the Metadata panel).
- **Touchpoints:** `src/filter.rs`, `src/metadata.rs`, new `src/places.rs`.

### [x] V62 — Places in the rest of the app (P1)

Verified the three-stars-and-up smart rule against camera GPS within 20 km of Lisbon.
Places feed the Library sources, Metadata map, and Timeline events and routes.

- **Problem:** A map nobody can reach from where they work is a novelty.
- **Deliver:** A **Places** tree in the left panel (Country → Region → City, with counts) as a
  source for every view. Smart collection rules for place name and "within N km of". Timeline
  events (V46) titled with their place and split when the location jumps. A small map in the
  Metadata panel for the active photo, clickable to open the Map view there. A day's route
  drawn between consecutive photos on request.
- **Done when:** "Everything within 20 km of Lisbon, three stars and up" is a saved smart
  collection.
- **Depends:** V61, V46.
- **Touchpoints:** `src/folders_panel.rs`, `src/smart.rs`, `src/smart_editor.rs`,
  `src/timeline.rs`, `src/library.rs`.

### [x] V63 — Suggest locations for untagged photos (P2)

Map selection and Timeline event menus offer locations from nearby captures. Suggestions apply as
one undoable edit after confirmation.

- **Deliver:** For an untagged photo with located neighbours in the same event or within a set
  time window (a phone shot beside a camera shot), offer that location as a one-click
  suggestion, per photo or for the whole event. Never applied silently.
- **Depends:** V46, V57.

---

## Not in this backlog

- **Selling it.** Licensing, trial, payment, privacy policy, support loop and launch content
  stay in [backlog-ship.md](backlog-ship.md) (S28–S38).
- **Output modules and pro workflow.** Publish services, print, slideshow, book, tethering and
  plug-ins stay in [backlog.md](backlog.md) (L40–L43, L45, L48).
- **Pixel layers and painting** (V43, DV4).
- **The browser edition** (`webasm/plan.md`). New views should keep compiling there behind
  `host.rs` switches, but nothing here is measured on it.
- **Sync, accounts, mobile.** Laika stays one local catalog on one machine.

## Order of work

**Confirmed by the owner 2026-12-19:** platform parity (Epic B's V09–V12 and V17) comes before
the Timeline and Places epics.

V09, V10 and V17 together are the foundation: they turn the Linux and Windows downloads from a
JPEG editor into the same product as the Mac build, and they are mostly un-gating code that
already exists. V11, V12 and V18 share one command registry and should be built as one piece.
V01–V05 can proceed alongside by someone who doesn't touch `imaging/`.

Inside Timeline, V44 comes first: every later item reads its fields. Inside Places, V53 then
V54, V56 and V57 make a usable first release (see photos on an offline map, place the rest by
hand); V58–V62 make it good.

V22 (undo) is listed in the shell epic but is a dependency of the editing items in both new
epics. Do it before V50 and V57.
