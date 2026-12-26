# Laika backlog — shipping 1.0

Updated: 2026-12-05. This is the second backlog. [backlog.md](backlog.md) is about Lightroom
Classic parity: what the editor can do. This one is about what stands between the current
build and a product a stranger can download, trust with a real archive, and pay for. The two
overlap only where a parity item blocks a release; those are pulled in here by their L-number.

This backlog is grounded in the source as it is on 2026-11-01 (`Cargo.toml` 0.1.0, 470
`#[test]`s, `scripts/bundle.sh`, `site/`), not in a live beta. Each item says what is true
today and what "done" is, so it can be checked rather than argued.

## What "shippable" means here

A photographer who has never heard of mkit, GPUI or Rust can:

1. **Get it:** download a signed, notarized build from the product page, open it, and be told
   plainly what macOS and hardware it needs.
2. **Trust it:** import a 50 000-photo archive and a Photos library, work for a month, and never
   lose an edit or wonder whether a crash took something with it.
3. **Use it like a Mac app:** menus, preferences, Help, right-click, standard shortcuts, and a
   first run that leads somewhere.
4. **Get help and give money:** find the docs, report a bug with one click, read a privacy
   policy that is true, and buy a licence (or not, if the model is free).
5. **Stay current:** be told of a new version and move to it without losing the catalog.

Nothing on this list needs a new Develop feature. The parity backlog's P2 and most of its P1
leftovers (L35–L48) are explicitly **not** 1.0 work.

## Current baseline

| Area | Ship-grade today | Gap |
| --- | --- | --- |
| Build | One `cargo run` on a Mac that also has `../mk7s` and `../holocss` checked out | **Nobody else can build it.** mkit is a path dependency on a sibling checkout; the site's HoloCSS is a `file:` dependency on another; neither is in this tree. No git repository here, no CI, no reproducible release build |
| Bundle | `scripts/bundle.sh` makes `Laika.app` with icon, Lensfun data and an `Info.plist` | Ad-hoc signature (`codesign --sign -`), debug profile by default, no hardened runtime, no notarization, no minimum macOS version, no DMG, no universal binary, no updater |
| Data safety | SQLite catalog with ordered migrations, pre-migration `.schema-n.backup`, weekly backups with restore, write-then-rename prefs, saves within 400 ms | No panic hook: a panic takes the window with it and says nothing. No log file (the `log` calls go nowhere on the Mac). No integrity check on open. Nothing stops two instances opening one catalog beyond a 2 s busy timeout. Thumbnail cache has no size cap |
| Mac conventions | Right-click on thumbnails, folders, collections, presets and history; 60-odd shortcuts; toasts and inline alerts for failures | **No menu bar** (L49). No Preferences window (L50). No Help menu, no About box, no acknowledgements, no shortcut sheet. Spot removal and red eye are buttons that say "not available yet" |
| First run | A catalog is created at `~/Library/Application Support/Laika/catalog.sqlite`; Import → Apple Photos explains Full Disk Access with a button to System Settings | No welcome screen. The sample shoot is procedural gradients with placeholder camera details. A user who declines Full Disk Access gets no path forward beyond the button |
| Scale and hardware | Grid is a `uniform_list`, thumbnails on demand (4 workers, 400 in memory), tested at 8 812 photos; GPU develop matches CPU within 1/255 | Measured on one machine (M1 Max). No 50 000-photo run (L31/L52). Filmstrip is a 40-frame window. GPU export check fails (L28). No Intel Mac has run it |
| Legal | Lensfun data credited (CC BY-SA 3.0) with licence text in `assets/lensfun`; IBM Plex licences in `assets/fonts`; `Cargo.toml` says Apache-2.0 | No `LICENSE` file in the root. No third-party notices in the app. `rawler` (LGPL-2.1, confirm) is a dev-dependency on the Mac but a real dependency in the web build. No privacy policy, no terms, no trademark check on the name |
| Site | Vite page with real captures, seven views, FAQ, keyboard hints, reduced-motion support | The only call to action is "Run it from source". No download, no pricing, no system requirements, no support address, no privacy policy. Built against a sibling `../holocss` and deployed through the mk7s site |
| Docs | A project README and a [detailed user guide](docs/user-guide.md) | The guide is still developer-oriented. Nothing in-app points to it. No release notes |

## Milestone 0 — Decide what ships

**Status: in progress.** Laika is the chosen project name. Distribution, business model and web
scope are recommendations pending the owner's decision. Capture those decisions here before
starting the release work that depends on them.

The review confirmed that the editor, SQLite catalog, website and browser prototype are already in
the tree. The immediate engineering gap is repeatable builds. This checkout has no Git metadata,
and the paths in `Cargo.toml` and `site/package.json` do not resolve as written here. The copies
at `../mk7s/site/mkit` and `../mk7s/holocss` let a temporary checkout pass the Linux desktop
compile check and build the product site. S01 and S02 still need to make a clean checkout build
with pinned dependencies. The full test suite includes Apple frameworks. Test it, packaging and
the Photos workflow on macOS before release.

### D1 — Distribution channel: Developer ID direct, or the Mac App Store?

**Recommendation: direct distribution with a Developer ID, notarized, with Sparkle for updates.**
The native Photos importer needs access to the protected library to copy `Photos.sqlite` and its
WAL, then reads the copy in query-only mode (`src/apple_photos/reader.rs`). The desktop app also
manages folders and hands files off to external editors by path. Apple requires App Sandbox for
the Mac App Store. For direct notarized distribution, hardened runtime is required and the
sandbox is optional. An App Store release should validate a PhotoKit-based import, persistent
folder access and external editor handoff under sandboxing before committing to feature parity.
This can be a 1.x goal.
[Apple distribution requirements](https://developer.apple.com/documentation/xcode/preparing-your-app-for-distribution?changes=_4),
[sandbox file access](https://developer.apple.com/documentation/Security/accessing-files-from-the-macos-app-sandbox),
[Sparkle documentation](https://sparkle-project.org/documentation/).

### D2 — What do we charge, and how is the source licensed?

**Recommendation: one-time paid licence with a 14-day trial, no account, licence key checked
offline.** It fits the app's local-first design. Keep the catalog readable and exportable after
trial expiry (S33). Free and open-source are also options. Decide whether to charge for releases
and whether to publish source under Apache-2.0 or another licence as separate choices. A free
release removes the need for S33's purchase flow, but none of these choices removes S24's
third-party notices, S25's Help or S26's version identity. Record the choices before S24, S27
and S33, and check the licences of what actually ships.

### D3 — Is the web edition in 1.0?

**Recommendation: no.** `webasm/plan.md` documents a working prototype with WebGPU develop at
14 ms on the test setup, RAW decode and persistence. Shipping it adds a separate test surface,
needs nightly Rust and a pinned `wasm-bindgen` CLI, and brings `rawler` into a shipped binary.
Keep it buildable in CI (S04) and revisit it after 1.0 as a trial or demo. The vendored `rawler` manifest declares
LGPL-2.1. The chosen scope determines whether S24 needs to review that dependency for a binary
shipped to users.

### D4 — The name

**Project name chosen: Laika.** The working directory stays `laikav2`, the crate and executable
are `laika`, and the bundle is `Laika.app` with ID `dev.laika.app`. The site and web prototype
source use the new name, and the local product site was rebuilt. The existing browser build and
macOS screenshots predate the rename and still need a rebuild or recapture. No deployed service
has been renamed. Keep old storage identifiers where they are needed to read existing catalogs,
backups and XMP sidecars.

**Public naming check remains open.** A preliminary search found a project named Laika that
advertises photo and document organization on the Mac. Both `laika.com` and `laika.app` returned
registration records from their registries on 2026-12-05. This is not a clearance result and does
not establish App Store name availability. Identify the initial launch markets, search their
trademark registers for exact and similar names, and choose a domain and store name before public
launch. [Laika by Adaptive Insight](https://adaptive-insight.github.io/),
[.com registry record](https://rdap.verisign.com/com/v1/domain/laika.com),
[.app registry record](https://pubapi.registry.google/rdap/domain/laika.app),
[WIPO search guidance](https://www.wipo.int/en/web/madrid-system/how_to/search/index),
[App Store Connect naming](https://developer.apple.com/help/app-store-connect/create-an-app-record/add-a-new-app/).

## Milestones

| Milestone | Exit condition | Items |
| --- | --- | --- |
| 0. Decide what ships | Owner records distribution, business model, web scope and product name. Public naming checks tracked under D4 before launch | D1–D4 |
| 1. Anyone can build it | A clean machine with Xcode and `rustup` produces `Laika.app` from a single tagged commit; CI runs every test on every push | S01–S06 |
| 2. Anyone can install it | A notarized DMG opens on a fresh Mac without a warning; the app tells the user it can update | S07–S12 |
| 3. It never loses work silently | A panic shows a dialog and leaves the catalog whole; a bug report carries the log; a 50 000-photo catalog opens and scrolls | S13–S20 |
| 4. It behaves like a Mac app | Menu bar, Preferences, Help, About, a first run that leads to an import | S21–S27 |
| 5. It can be sold and supported | Site with download, requirements, pricing, privacy policy, support; licence flow; third-party notices; release notes | S28–S35 |
| 6. Beta to launch | 10+ outside testers on 3+ hardware classes for 4 weeks with no data-loss report; release checklist run twice | S36–S38 |

Milestones 1 and 2 are prerequisites for everything: no beta without a build a tester can
open. Milestone 3's performance items can run alongside 4 and 5.

## Milestone 1 — Anyone can build it

The current source is on [`laika-v2`](https://github.com/s4njee/laika), with the previous `main`
and its releases still available. The desktop build now includes its mkit snapshot, and the
tag-triggered [Desktop binaries workflow](.github/workflows/release.yml) packages macOS, Linux,
and Windows releases. [Laika 0.2.0](https://github.com/s4njee/laika/releases/tag/v0.2.0) does not
replace the notarized 1.0 release work. The site's
HoloCSS dependency still needs an independent checkout.

### [ ] S01 — Put the tree under version control, with a tagged baseline

- **Problem:** This checkout is not a git repository. `backlog.md` records dates for every item,
  but there is no history to go with them, no way to bisect a regression and nothing for CI to
  check out.
- **Deliver:** `git init`, a `.gitignore` that excludes `target/`, `site/dist/`, `site/node_modules/`,
  `webasm/dist/`, `webasm/.tools/`, `.wrangler/` and `.DS_Store`, a remote, and a `v0.1.0`
  tag on the current state. Commit the Lensfun data and fonts (they are part of the product).
  Decide whether `logo.jpg` (180 KB) and the site captures stay in the tree or move to LFS.
- **Done when:** `git clone` and S02 together build the app on a second Mac.
- **Touchpoints:** root, `site/`, `webasm/`.

### [ ] S02 — Make mkit and HoloCSS buildable from this tree

- **Problem:** `Cargo.toml` has `mkit = { path = "../mk7s/mkit/crates/mkit" }` and
  `site/package.json` has HoloCSS as a `file:` dependency on `../holocss`. Neither is in this
  tree and both are private. The README says `Cargo.lock` "comes from mkit's standalone
  `aria2-sample`", so even the lockfile is borrowed.
- **Deliver:** One of: publish mkit to crates.io at the version the app needs; a `git`
  dependency with a pinned `rev`; or a vendored copy under `vendor/` via `cargo vendor` with
  the sibling path as the source. Same for HoloCSS (an npm package, a git URL, or a vendored
  tarball). Generate this crate's own `Cargo.lock`. Record the mkit commit the release was
  built from in the About box (S26).
- **Done when:** `cargo build --release` and `pnpm --dir site build` succeed in a directory with
  no siblings.
- **Depends:** mkit's own release discipline (its `AGENTS.md`). If mkit keeps moving, pin
  harder, not looser.
- **Touchpoints:** `Cargo.toml`, `Cargo.lock`, `site/package.json`, `webasm/Cargo.toml`.

### [ ] S03 — A release build profile and a one-command release

- **Problem:** `scripts/bundle.sh` defaults to `target/debug`. There is no `[profile.release]`
  tuning, no `strip`, no `panic` strategy chosen, and no script that does build → bundle → sign
  → notarize → DMG in order. The web profile is the only one that is thought through.
- **Deliver:** `[profile.release]` with `lto = "fat"`, `codegen-units = 1`, `strip = "symbols"`
  (keep a dSYM for S14), `panic = "unwind"` (S13 needs to catch). `scripts/release.sh <version>`
  that bumps `Cargo.toml` and `Info.plist`, builds a universal binary (S09), bundles, signs
  (S07), notarizes (S08), staples, builds the DMG (S10), and writes `dist/Laika-<v>.dmg`
  with its SHA-256. Fails on a dirty tree.
- **Done when:** One command on a tagged commit produces the DMG that S36's testers receive.
- **Touchpoints:** `Cargo.toml`, `scripts/bundle.sh`, new `scripts/release.sh`.

### [ ] S04 — CI: build and test on every push, on a Mac

- **Problem:** Tests run only when someone types `cargo test` on the one development Mac.
  `grade_reference.rs` and the RAW tests are `cfg(target_os = "macos")`, so a Linux runner
  tests less than half of what matters. `webasm/scripts/check-app.sh` currently prints Cargo
  failures but returns success. Make it return the failing status when wiring up CI.
- **Deliver:** A GitHub Actions (or equivalent) workflow on a macOS runner: `cargo fmt --check`,
  `cargo clippy -D warnings` (with S13's lints), `cargo test`, `webasm/scripts/check-app.sh`
  (D3: keep the web build compiling), `pnpm --dir site build`. On a tag: S03's release script
  with the signing identity from secrets, and the DMG attached to the release. Cache
  `target/`; a clean build of this crate plus GPUI is long.
- **Done when:** A PR that breaks a test cannot merge; a tag produces a downloadable DMG
  without a human running anything.
- **Depends:** S01, S02, S03, S07, S08.
- **Touchpoints:** new `.github/workflows/`.

### [ ] S05 — A public RAW test corpus

- **Problem:** The RAW, lens and colour tests (`imaging/camera_raw.rs`, `lens.rs`, `white.rs`)
  were checked against the developer's own NEF files, which are not in the tree. CI has nothing
  real to decode, and no second camera make has been verified end to end.
- **Deliver:** A small fixture set under `tests/fixtures/raw/` from a redistributable source
  (raw.pixls.us is CC0 per file; record each file's licence beside it): one file each for
  Nikon NEF, Canon CR2 and CR3, Sony ARW, Fujifilm RAF (X-Trans, which Core Image handles
  differently), Olympus ORF, Panasonic RW2, DNG, and a HEIC. Tests assert: decodes, EXIF
  read, lens found or correctly not found, As-shot white balance in Kelvin, export round-trip,
  XMP sidecar written and read back. Keep the total under 200 MB or fetch on demand with a
  checksum.
- **Done when:** The fixture tests run in CI and fail if a decoder or the lens matcher
  regresses on any make.
- **Touchpoints:** `src/imaging/camera_raw.rs`, `src/imaging/lens.rs`, `src/xmp_sync.rs`,
  `tests/fixtures/`.

### [ ] S06 — Developer onboarding and the stale paths

- **Problem:** `.claude/launch.json` hard-codes `/Users/sanjee/projects/laikav2`. The README's
  first instruction assumes the sibling checkouts. There is no `CONTRIBUTING` or `AGENTS.md`
  for this crate, though mkit has one.
- **Deliver:** Relative paths in `launch.json`; a "Build from source" section in the README that
  works after S02; a short `AGENTS.md` naming the test command, the fixture policy (S05), the
  migration rule (never edit a released one) and where the parity and ship backlogs live.
- **Done when:** A new contributor builds and runs the tests from the README alone.
- **Touchpoints:** `README.md`, `.claude/launch.json`, new `AGENTS.md`.

## Milestone 2 — Anyone can install it

### [ ] S07 — Developer ID signing with the hardened runtime

- **Problem:** `bundle.sh` signs ad hoc (`codesign --force --sign -`). Gatekeeper refuses it on
  any other Mac. No entitlements, no hardened runtime, no timestamp.
- **Deliver:** An Apple Developer account (D1). `codesign --options runtime --timestamp` with a
  Developer ID Application identity, an entitlements file that is as small as the app allows
  (the GPU work and `CIRAWFilter` need nothing special; JIT is not used), and signing of every
  nested binary. `Info.plist` gains `LSMinimumSystemVersion` (S09 decides the number),
  `NSHumanReadableCopyright`, and `CFBundleVersion` separate from the short version.
- **Done when:** `spctl --assess --type execute` passes on the bundle on a Mac that never saw
  the developer's certificate.
- **Touchpoints:** `scripts/bundle.sh`, new `assets/entitlements.plist`.

### [ ] S08 — Notarization and stapling

- **Problem:** Even a Developer ID build shows a warning on macOS 10.15+ until notarized.
- **Deliver:** `notarytool submit --wait` in S03's script with the credentials from a keychain
  profile, `stapler staple` on the app and on the DMG, and a check that the stapled ticket is
  valid. Keep the notarization log of each release.
- **Done when:** Opening the DMG and the app on a fresh macOS install shows no Gatekeeper
  dialog.
- **Depends:** S07.

### [ ] S09 — Compatibility matrix: macOS version, Intel, Apple Silicon

- **Problem:** Everything was measured on one M1 Max. `CIRAWFilter` through `objc2-core-image`,
  wgpu 29 on Metal, `raw-window-handle` and GPUI's platform crate each have their own floor.
  No Intel Mac has run the app. `Info.plist` names no minimum version, so a user on macOS 12
  gets a crash instead of a message.
- **Deliver:** Decide the floor (likely macOS 13 or 14: check GPUI's and `objc2-core-image`'s
  availability attributes, and which `CIRAWFilter` version introduced the camera-profile keys
  `profile.rs` reads). Build `aarch64-apple-darwin` and `x86_64-apple-darwin` and `lipo` them
  in S03. Run the test suite and a 30-minute cull-edit-export session on: the oldest supported
  macOS on Intel, the oldest on Apple Silicon, and the current macOS. Record results in
  `docs/compatibility.md`, which S28 publishes.
- **Done when:** The site states the floor; the app refuses to launch below it with a dialog,
  not a crash; both architectures pass CI's tests (S04 can only run one; the other is a manual
  gate until a second runner exists).
- **Touchpoints:** `scripts/release.sh`, `Info.plist`, `src/main.rs`.

### [ ] S10 — A DMG, and what is in it

- **Problem:** There is no installer artefact. A zip of the bundle works but looks like a
  build, not a product.
- **Deliver:** A DMG with the app, an Applications symlink, a background with the logo, and the
  licence (S24) as a file. `create-dmg` or `hdiutil` in S03. Sign and notarize the DMG itself
  (S08).
- **Done when:** The DMG from S03 is what the site links to.

### [ ] S11 — Updates: Sparkle with an appcast

- **Problem:** No way to tell a user a new version exists, so every fix needs a new download
  found by hand.
- **Deliver:** Sparkle 2 via its framework in the bundle (an `objc2` binding or a thin
  Objective-C shim called from `main.rs`), EdDSA-signed appcast hosted with the site (S28),
  "Check for Updates…" in the app menu (S21), automatic check on launch with the user's consent
  on first run (S27), and release notes shown from S34. A beta channel for S36.
- **Done when:** A tester on version n is offered n+1 within a day of its tag and lands on it
  with the catalog intact (S17 covers the schema side).
- **Depends:** S07, S21, S28.
- **Touchpoints:** `src/main.rs`, `scripts/release.sh`, new `site/public/appcast.xml`.

### [ ] S12 — Full Disk Access and privacy strings

- **Problem:** The Photos reader needs Full Disk Access. The import sheet explains it, but
  `Info.plist` has no usage strings, and a user who declines sees the same button again.
  macOS also prompts for Desktop/Documents/Downloads and removable volumes on first touch,
  with no description from the app.
- **Deliver:** `NSDesktopFolderUsageDescription`, `NSDocumentsFolderUsageDescription`,
  `NSDownloadsFolderUsageDescription`, `NSRemovableVolumesUsageDescription`,
  `NSNetworkVolumesUsageDescription` and `NSPhotoLibraryUsageDescription` (for later
  PhotoKit, D1). A detection of "FDA not granted" that distinguishes it from "library not
  found", and an explanation of what the app reads from the library and what it never writes
  (the README's "never writes to the library" paragraph, in the app).
- **Done when:** A user who declines FDA can still import files and folders and sees, under
  Catalogs → Apple Photos, exactly why that source is unavailable.
- **Touchpoints:** `scripts/bundle.sh` (plist), `src/apple_photos.rs`, `src/importer.rs`.

## Milestone 3 — It never loses work silently

Implementation in progress. Foreground flushes now finish a queued write before writing newer
edits, and a failed flush stops window close or an in-place restore. Desktop opens take an OS-held
catalog lock and run a read-only SQLite check before upgrading. If an unavailable catalog has a
backup, Catalogs can recover it into a new file. Migration backups use SQLite snapshots, including
committed WAL pages, and expire after 30 days only after the live catalog loads again. Desktop
logs rotate locally and record panics, backtraces and per-photo
file import steps. Save Diagnostics bundles logs, recent timings and selected settings locally,
without copying catalog and preferences paths into the bundle.
The checked-in schema 11 fixture was written by the published v0.2.0 code. The earlier v0.1.x
releases used a different format that still needs an upgrade path.

The checkboxes below still track the full acceptance criteria. In particular, the recovery UI
doesn't yet offer a live read-only session or a move out of synced folders, the panic hook doesn't
yet flush a recovery batch or show a native alert, and the diagnostics UI still needs a macOS
walkthrough.

### [ ] S13 — Panics: catch, save, tell

- **Problem:** No `panic::set_hook` in the Mac build. A panic in a GPUI frame takes the window
  with it; the user sees the app vanish. Saves run within 400 ms so little is lost, but the
  user cannot know that. `src/` has 972 `.unwrap()` and 246 `.expect(` calls; most are in
  tests, but no lint keeps them out of release paths.
- **Deliver:** A panic hook that writes the panic and backtrace to the log (S14), flushes any
  pending `WriteBatch` through `save.rs` if the database thread is alive, and shows a native
  alert: what happened, that the catalog was saved, and a button that opens the bug report
  (S15). `clippy::unwrap_used` and `expect_used` as warnings on non-test code, with an audit
  of each remaining one in `app.rs`, `importer.rs`, `export.rs`, `db/`, `save.rs` and
  `imaging/` (the `catch_unwind` around `ColorProfile::new_from_slice` in `proof.rs` is the
  pattern for untrusted input: ICC profiles, XMP, EXIF, Photos databases and lens XML all come
  from outside).
- **Done when:** A test injects a panic in a render and the catalog on disk is complete; the
  user-facing alert exists; clippy passes with the lints on.
- **Touchpoints:** `src/main.rs`, `src/save.rs`, `src/app.rs`.

### [ ] S14 — A log file and a diagnostics bundle

- **Problem:** The crate uses `log::` 189 times, but on the Mac no logger is installed, so
  nothing is recorded. `LAIKA_TIMING` writes timings to a file only when set. When a
  tester says "import hung", there is nothing to ask for.
- **Deliver:** A logger writing to `~/Library/Logs/Laika/laika.log`, rotated at a
  few MB, `info` by default, with the version, macOS version, hardware model, GPU adapter name
  (wgpu reports it), display colour space and catalog schema version on every launch. Help →
  "Save Diagnostics…" (S21) zips the log, the catalog's `meta` table, the preferences file and
  the `LAIKA_TIMING` output, with no photo paths beyond what the log already has. A
  `--verbose` launch argument.
- **Done when:** A tester attaches one file and the log answers which photo, which step and
  how long.
- **Touchpoints:** `src/main.rs`, `src/app.rs` (`timing`), new `src/diagnostics.rs`.

### [ ] S15 — Bug reports from inside the app

- **Problem:** No feedback channel exists in the app or on the site.
- **Deliver:** Help → "Report a Problem…" opens a mail draft (or a form on the site, S28) with
  the diagnostics bundle attached and the version pre-filled. No automatic upload, no
  telemetry: that is the promise on the site and the privacy policy (S31) says so.
- **Done when:** A report arrives with enough to reproduce without a follow-up question for
  the version and machine.
- **Depends:** S14, S21.

### [ ] S16 — Catalog integrity and the second instance

- **Problem:** The catalog opens without `PRAGMA quick_check`. A catalog on iCloud Drive,
  Dropbox or a network volume is accepted silently, and SQLite over a syncing folder is the
  classic corruption story. Nothing but a 2 s busy timeout stands between two instances (or
  the app and a sync client) writing one file.
- **Deliver:** `quick_check` on open with the backup-and-offer-restore path on failure (restore
  exists in `catalogs.rs`). A warning dialog when the catalog's path is under a known syncing
  folder or on a non-local volume, with "Move catalog…". A lock file beside the catalog with
  the PID and hostname; a second launch on the same catalog offers read-only or quit. WAL mode
  if it is not already on (check `db/sqlite.rs`).
- **Done when:** Tests cover a corrupt header, a stale lock from a dead PID, and a live lock;
  the dialog copy is reviewed with S33's docs.
- **Touchpoints:** `src/db/sqlite.rs`, `src/catalogs.rs`, `src/save.rs`.

### [ ] S17 — Upgrades across versions, both ways

- **Problem:** Migrations are ordered and backed up (`.schema-n.backup`), and a newer schema is
  refused. Nothing tests that a catalog from the previous release opens in this one after real
  use, and the "newer catalog" refusal has no copy telling the user which version they need.
- **Deliver:** A fixture catalog per released schema under `tests/fixtures/catalogs/`, built by
  the app at that release with the sample shoot, a collection, a smart collection, a virtual
  copy, a mask and a snapshot; a test that opens each and finds everything. Release notes
  (S34) say when a release changes the schema. The "newer" dialog names the version. Backups
  before migration are kept for 30 days and pruned after.
- **Done when:** Every release's catalog opens in every later release in CI.
- **Touchpoints:** `src/db/sqlite.rs` (`MIGRATIONS`, `migrate_with`), `tests/fixtures/`.

### [ ] S18 — Caches with a ceiling

- **Problem:** `~/Library/Caches/Laika/thumbs` grows without a cap; `thumbs.rs` has no
  eviction. Smart previews live in the catalog (per README) and have a per-photo size but no
  total. A 50 000-photo archive makes a multi-GB cache the user never asked for.
- **Deliver:** A size cap for the thumbnail cache (default a few GB, settable in S22) with LRU
  eviction by access time, and a "Purge cache" in Preferences showing the current size. Smart
  previews: a total shown in Preferences and "Discard smart previews" for a selection, as
  Lightroom has.
- **Done when:** The cache stays under the cap through a full import and a session of
  scrolling; the sizes shown match `du`.
- **Touchpoints:** `src/thumbs.rs`, `src/smart_preview.rs`, S22.

### [ ] S19 — Performance gates at 50 000 photos (L31, L52)

- **Problem:** The parity backlog set "50 000 photos, open in 3 s, scroll at refresh, under
  1.5 GB" and measured 8 812. The filmstrip is a 40-frame window. No benchmark exists to catch
  a regression. These numbers are what a reviewer tests first.
- **Deliver:** `webasm/scripts/make-library.py` or a sibling generates a 50 000-entry catalog
  with real-shaped metadata and small real JPEGs. Benchmarks in CI (S04) for: catalog open,
  grid scroll (frame time histogram over a scripted scroll), filter change, photo switch to
  first preview, slider drag to preview at Fit, import of 1 000 files, export of 100. Budgets
  from L52. Replace the filmstrip window with a virtual list. Memory measured by `footprint`
  or `task_info`.
- **Done when:** Every budget passes on the CI Mac and on the slowest machine in S09's matrix;
  a regression fails the build with the benchmark named.
- **Touchpoints:** `src/library.rs`, `src/develop.rs` (filmstrip), `src/thumbs.rs`, new
  `benches/`.

### [ ] S20 — Long-session and failure-mode runs

- **Problem:** Nothing has run the app for hours, pulled a card mid-import, filled the disk, or
  slept the Mac during an export.
- **Deliver:** A scripted soak: import 5 000 files, cull with Caps Lock auto-advance, edit 200,
  export 200, sleep/wake, repeat, for 8 hours; memory and handle counts logged every minute.
  Manual failure cases with expected behaviour written down and checked: volume ejected
  during import (the batch stops, what came in is kept), disk full during export (one error,
  the queue stops, nothing partial on disk), catalog folder made read-only, external editor
  missing, Lensfun folder missing from the bundle, no GPU adapter (CPU path, since
  `LAIKA_GPU=off` already exists).
- **Done when:** The soak finishes with flat memory; each failure case has the written
  behaviour and a test or a checklist line in S38.
- **Touchpoints:** `src/importer.rs`, `src/export.rs`, `src/imaging/gpu.rs`.

## Milestone 4 — It behaves like a Mac app

### [ ] S21 — The menu bar (L49, brought forward)

- **Problem:** No menu bar at all: no `set_menus` call anywhere in `src/`. A Mac app without
  File, Edit, View, Window and Help is not shippable, and Sparkle (S11), diagnostics (S14),
  Preferences (S22) and Help (S25) all need somewhere to live. Every one of the 60-odd
  shortcuts in the README is undiscoverable.
- **Deliver:** The native menu bar through GPUI's menu API: Laika (About, Check for
  Updates…, Preferences…, Quit), File (New Catalog, Open Catalog, Open Recent, Import…,
  Export…, Export with Previous, Save Metadata to File, Read Metadata from File), Edit (Undo,
  Redo, Cut/Copy/Paste for text fields, Select All, Select None, Copy Settings, Paste
  Settings), Library, Photo, Develop, View, Window, Help. Every item carries its shortcut and
  its enabled state follows the selection. One command registry feeds the menus and the
  existing `actions!` so there is a single dispatcher; the command palette from L49 can come
  later.
- **Done when:** Every command reachable from a button or a shortcut is in a menu; the
  shortcuts table in the README is generated from the registry, not typed.
- **Touchpoints:** `src/app.rs` (`actions!`, `key_bindings`), `src/main.rs`.

### [ ] S22 — Preferences, the shipping subset of L50

- **Problem:** No Preferences window. `prefs.rs` holds the catalog, recents and the editor.
  Everything else that a user expects to set (backup schedule, XMP writing, cache size, import
  defaults, update checks) is either fixed or hidden in a sheet.
- **Deliver:** A Preferences window with four tabs. General: catalog at launch, backups (when,
  where, how many to keep), check for updates (S11). Files: write XMP automatically or on ⌘S
  only, sidecar for all formats or embed where possible, external editors. Performance: thumbnail
  cache size and purge (S18), smart preview total, GPU on/off. Import: default destination and
  naming, skip duplicates. Shortcut customization and density stay in L50 for 1.x.
- **Done when:** Each setting round-trips through `preferences.json` and takes effect without
  a restart, with a test per tab.
- **Touchpoints:** `src/prefs.rs`, `src/save.rs` (backup schedule), `src/xmp_sync.rs`,
  `src/thumbs.rs`.

### [x] S23 — Finish or hide the two placeholder tools (L30)

V29 replaced the placeholder toolbar entries on macOS and Linux with Heal, Clone, and eye
correction. The tools are hidden on deferred platforms. V37 tracks content-aware removal.

- **Problem:** Spot removal and red eye are buttons in the Develop toolbar that read "not
  available yet" (`develop.rs:516`). A reviewer clicks them first.
- **Deliver:** Either L30 in full (healing with content-aware fill is weeks; red eye alone is
  days and most of the value for 1.0), or remove the buttons and list the two under "Coming
  in 1.x" in the release notes. **Recommendation:** ship red eye, hide spot removal.
- **Done when:** No control in the shipped app leads to "not available yet".
- **Touchpoints:** `src/develop.rs`, `backlog.md` L30.

### [ ] S24 — Licence file, third-party notices and the LGPL question

- **Problem:** `Cargo.toml` says Apache-2.0 but there is no `LICENSE` in the root. The Lensfun
  database is CC BY-SA 3.0 and the note in `assets/lensfun/README.md` is correct, but nothing
  in the app shows the attribution the licence requires. The fonts (IBM Plex, OFL) and every
  crate have their own notices. `rawler` is used in the Mac tests and the web build; if it is
  LGPL-2.1 (confirm in its `Cargo.toml`), statically linking it into a shipped binary carries
  obligations the Mac app avoids only because it is a dev-dependency there. D2 decides whether
  the app's own licence is Apache-2.0 or proprietary; if proprietary, change `Cargo.toml`.
- **Deliver:** `LICENSE` (or `LICENSE.md` with the proprietary terms), `THIRD-PARTY-NOTICES.md`
  generated by `cargo about` or `cargo deny` with every crate's licence text, the Lensfun and
  font notices, the HoloCSS and TeX Gyre Heros notices for the site; an Acknowledgements
  window reachable from About (S26) that shows the file. `cargo deny` in CI with a licence
  allowlist so a GPL crate cannot arrive unnoticed.
- **Done when:** `cargo deny check licenses` passes; the Acknowledgements window names Lensfun
  with the CC BY-SA link; legal review (a person, not this backlog) has read the file once.
- **Touchpoints:** root, `assets/lensfun/`, `assets/fonts/`, `site/public/licenses/`.
- **W53 decision:** Use user-installed FFmpeg executables. The packaging review records the
  licensing constraints for any future redistribution or in-app download. [FFmpeg distribution decision](packaging/README.md#ffmpeg-distribution-decision-w53--s24)

### [ ] S25 — Help: a manual the app opens

- **Problem:** The [user guide](docs/user-guide.md) has extensive notes from the original README,
  written for the developer. The site has a FAQ. Nothing in the app opens either.
- **Deliver:** `docs/` as Markdown (one page per module and per panel, taken from the README,
  rewritten in the second person), built by the site's Vite into `/help/`, versioned with the
  app. Help menu: "Laika Help" (opens the site's help for this version), "Keyboard
  Shortcuts" (a sheet generated from S21's registry), "Release Notes" (S34), "Report a
  Problem…" (S15), "Save Diagnostics…" (S14). The README continues to link to the guide.
- **Done when:** Every panel in Develop and every view in Library has a help page; the
  shortcuts sheet matches the registry by construction.
- **Depends:** S21, S28.
- **Touchpoints:** `README.md`, new `docs/`, `site/`.

### [ ] S26 — About box and version identity

- **Problem:** No About box. The version is in `Cargo.toml` and the plist and nowhere a user
  can read it; the site says "Captured from Laika 0.1.0".
- **Deliver:** About Laika with the version, build number, the git commit and mkit commit
  (S02), the licence holder (S33), and Acknowledgements (S24). `CFBundleShortVersionString`
  and `CFBundleVersion` set by S03 from the tag.
- **Done when:** The version in About, in the plist, in the log header and in the appcast all
  come from one place.

### [ ] S27 — First run

- **Problem:** The first launch creates an empty catalog in Application Support and shows the
  sample shoot (procedural gradients, placeholder camera details). There is no welcome, no
  "where should the catalog live", no consent for update checks, no path to a first import.
- **Deliver:** A first-run sheet: where the catalog goes (default, or choose), whether to check
  for updates (S11), then three buttons: Import a folder, Import from Apple Photos (with the
  FDA explanation from S12), or Look around with the sample shoot. Replace the procedural
  sample shoot with a small real set the project has the rights to (S05's corpus, or a
  licensed set of 20 frames), with real EXIF, so the first thing a user develops is a
  photograph. The sample set is removable in one click and never counts in the catalog's
  photo total.
- **Done when:** A new user reaches their own photos in under a minute without reading
  anything, and a user who skips the sample shoot never sees it.
- **Touchpoints:** `src/app.rs` (launch), `src/catalog.rs` (`Catalog::sample`),
  `src/imaging/scene.rs`.

## Milestone 5 — It can be sold and supported

### [ ] S28 — The site: download, requirements, support, its own home

- **Problem:** The product page's calls to action are "Explore the workspace" and "Run it from
  source". No download, no system requirements, no price, no support address, no privacy
  policy. It is built against `../holocss` and deployed by replacing a folder in the mk7s
  site, so the app's page lives under someone else's domain and deploy.
- **Deliver:** A domain (D4), its own deploy (the `.wrangler` folder suggests Cloudflare Pages
  is already in play), HoloCSS as a real dependency (S02). Pages: home with Download (the DMG
  from S03, with version, size, SHA-256 and the macOS floor from S09), Pricing (S33), Help
  (S25), Release notes (S34), Privacy (S31), Support (S15's address or form), Licence. The
  appcast (S11) is served from here. Recapture the current macOS app under the Laika name and
  after S23/S27 change what the app looks like.
- **Done when:** A visitor can go from the home page to a running, notarized app without
  touching a terminal.
- **Touchpoints:** `site/`, `scripts/publish-site-mk7s.mjs` (retire or keep as a mirror).

### [ ] S29 — Supported cameras and formats, stated

- **Problem:** RAW support is whatever `CIRAWFilter` supports on the user's macOS version,
  which Apple lists per OS release and changes without notice. The site says "RAW to the final
  export" with no list.
- **Deliver:** A page generated from Apple's supported camera list for the floor macOS and the
  current one, with a note that newer cameras need a newer macOS; the formats the app itself
  handles (JPEG, PNG, TIFF, HEIC, DNG per `imaging/decode.rs`) and what it does not (video,
  per the README). An in-app message when a file is unsupported that says so and links here.
- **Done when:** A user with a camera from 2026 can find out before buying whether their
  files open.
- **Touchpoints:** `src/imaging/decode.rs`, `src/importer.rs` (unsupported file notice),
  `site/`.

### [ ] S30 — Lightroom migration, the minimum (adoption, not parity)

- **Problem:** The target user has a Lightroom catalog. Laika reads and writes Camera Raw
  XMP already (ratings, keywords, develop settings), which covers a user who had Lightroom write
  sidecars. It does not read `.lrcat` (no mention in `src/`), so collections, flags, labels,
  history and virtual copies stay behind.
- **Deliver:** For 1.0, the honest path: a help page (S25) on exporting XMP from Lightroom
  ("Save Metadata to Files") and importing the folders here, with what carries over and what
  does not. Reading `.lrcat` (it is SQLite; the schema is well known) for collections, flags,
  labels and virtual copies is a 1.x item in the parity backlog.
- **Done when:** The help page exists and a test imports a folder with Lightroom-written XMP
  and finds the ratings, keywords and develop settings.
- **Touchpoints:** `src/xmp_sync.rs`, `docs/`.

### [ ] S31 — Privacy policy and terms that describe what the app does

- **Problem:** The app makes no network calls (no HTTP client in `Cargo.toml`), reads a Photos
  library in place, and writes to the user's files only on ⌘S or export. That is a good story
  with nowhere to tell it. Sparkle (S11) will be the first network call; the policy must say so.
- **Deliver:** A privacy policy: what is stored where (catalog, caches, prefs, logs), what
  leaves the machine (update checks, with what fields; bug reports, only when sent by the
  user), that there is no telemetry. Terms of use for D2's model. Both on the site (S28) and
  linked from About.
- **Done when:** Every statement in the policy maps to a line of code or a file path in this
  backlog, and legal review has read it.

### [ ] S32 — Accessibility floor (the shipping subset of L53)

- **Problem:** mkit components carry roles; the custom grid, filmstrip, histogram and navigator
  do not. Nothing has been checked with VoiceOver.
- **Deliver:** Roles and labels on the custom views; a defined tab order per module; visible
  focus; reduced motion honoured (the site already does); the cull path (grid → flag → rate →
  filter → export) workable with VoiceOver. Increased contrast and full keyboard completeness
  stay in L53.
- **Done when:** A VoiceOver user completes the cull path; mkit's accessibility snapshot is
  committed for both modules.
- **Touchpoints:** `src/library.rs` (`grid_cell`), `src/develop.rs`, `src/histogram.rs`.

### [ ] S33 — Licensing and trial (if D2 says paid)

- **Problem:** No licence, trial or purchase flow exists.
- **Deliver:** A payment provider that issues keys (Paddle or Lemon Squeezy handle VAT and act
  as merchant of record; Stripe does not). An Ed25519-signed licence key checked offline,
  stored in Keychain, shown in About (S26). A 14-day trial from first launch, with the count
  in the title bar's last three days and a sheet at the end that keeps the catalog readable
  and exportable (never lock a user's photos). "Enter Licence…" in the app menu. No account, no
  server call after purchase.
- **Done when:** A key bought on the site activates the app offline; an expired trial still
  exports; the flow is tested with the clock moved.
- **Depends:** D2, S21, S28.
- **Touchpoints:** `src/prefs.rs`, `src/app.rs` (title bar), new `src/licence.rs`.

### [ ] S34 — Release notes and a changelog

- **Problem:** The parity backlog records what was built and when, in developer terms. Nothing
  speaks to users.
- **Deliver:** `CHANGELOG.md` from this point, in user terms, one entry per tag, with "Catalog
  format changes" called out (S17). Rendered on the site (S28), shown by Sparkle (S11) and in
  Help (S25).
- **Done when:** Every tag has an entry before S03's script will run.

### [ ] S35 — Support loop

- **Problem:** No address, no issue tracker, no way for a tester to see that a bug is known.
- **Deliver:** A support address, a public issue tracker (the git host's, if public; a form
  otherwise), a "Known issues" page on the site per release, and a response commitment written
  down (even "within a week"). Beta testers (S36) get a private channel.
- **Done when:** A bug reported through S15 reaches a tracker and the reporter can see its
  state.

## Milestone 6 — Beta to launch

### [ ] S36 — Private beta

- **Problem:** The app has had one user.
- **Deliver:** 10–20 testers with real archives, across S09's matrix (at least one Intel Mac, one
  base-model Apple Silicon with 8 GB, one Studio Display and one non-Apple display, since
  `display.rs` cares). Four weeks on Sparkle's beta channel (S11). Each tester gets S25's help,
  S15's reporting and a weekly question: what did you not trust? Track every data-loss or
  "where did my edit go" report as a release blocker.
- **Done when:** Four weeks with no open data-loss report, and every tester has imported,
  culled, developed and exported their own photos.
- **Depends:** Milestones 1–5 in full.

### [ ] S37 — Launch content

- **Problem:** Nothing exists beyond the product page.
- **Deliver:** A two-minute screen recording of the cull-edit-export path on real photos; a
  comparison page that is honest about what Lightroom has that Laika does not (the
  parity backlog's open items, in user terms); a press kit (logo, captures, one paragraph).
  Decide where to announce (D4's name search tells you where people will search).
- **Done when:** The site's hero links to the recording and the comparison page is live.

### [ ] S38 — Release checklist, run twice before 1.0

- **Problem:** Releasing is an unwritten procedure.
- **Deliver:** `docs/release.md`: branch and tag, S03's script, S08's notarization log kept,
  the DMG installed on a fresh macOS VM and the first-run path (S27) walked, an upgrade from
  the previous DMG with a used catalog (S17), S20's failure cases that are manual, the site
  updated (S28, S34), the appcast published (S11) and the update seen from the previous
  version, the compatibility page checked (S29). Each line has a name and a date on a copy
  of the file per release.
- **Done when:** 1.0-beta.1 and 1.0-rc.1 have each gone through the whole list, and 1.0 is
  the third run.

## Explicitly not 1.0

So that the scope is a decision rather than an accident:

- Parity items L27 (AI masks: built but its own check is unmet; ship what works, say so),
  L28's export path (CPU export is correct; GPU export is speed, not function), L35–L48 (stacks,
  keyword hierarchy, map, people, publish, print, slideshow, book, merges, tethering, enhance,
  video, plug-ins), and L50's shortcut editor and density switch.
- The web edition (D3), the Mac App Store (D1), `.lrcat` import (S30's 1.x half), localization
  (the app is English; dates and numbers already follow the locale through `chrono` where they
  are formatted, which S20 should check on a non-English Mac), and any telemetry.
- A Windows or Linux build. `webasm/plan.md`'s phase 1 made the crate compile off macOS, but
  RAW decoding, colour management and the Photos reader are Core Image, CoreGraphics and a
  macOS file layout. That is a different product.

## Order of work

Milestone 1 is a week and unblocks everyone else. Milestone 2 is a week of Apple paperwork and
scripts, and can overlap with S13–S14 (a day each) and S21 (the largest single item here).
S19 and S20 are long-running and should start as soon as CI exists. Milestone 5's writing
(S24, S25, S31, S34) can be done by someone who is not the one person who can build the app,
which is the point of S01–S04. Six to eight weeks to a beta, if S21 and S27 are the only
items that touch the Develop and Library code and the parity backlog is paused for them.
