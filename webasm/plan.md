# Laika in the browser: plan

Status: the proof of concept runs and has answered its three questions (2026-10-11, see
"Findings"). All four phases have been worked through: the Mac app's own crate compiles for
the browser, the app itself runs there, it takes photos picked or dropped (camera RAW
included), keeps them and the work on them between visits, and exports. Phase 4 has parts
that were not done, each with its reason: see the end of that section. The earlier prototype was
published as an [artifact](https://claude.ai/artifact/DPWdc3MmpbtiShgKsGRSgq). It does not track
local builds or the Laika rename automatically.

## Goal

A web edition of Laika: the Develop module running in a browser tab on WebAssembly and
WebGPU, sharing the develop pipeline (`src/imaging/`) with the Mac app. It is a reduced edition,
not a recompile: the parts of the Mac app that lean on macOS or a real file system are replaced
or left out (see "Not in the web edition").

## The proof of concept

The PoC exists to answer three questions that reading the source could not:

1. Do `gpui-pre-web` and mkit build for `wasm32-unknown-unknown` and draw in a browser?
2. Do the two develop shaders compile in a browser's WGSL compiler, and match the CPU reference
   there as they do on Metal (within 1/255)?
3. How fast is a preview develop in a browser: on WebGPU, and on the CPU without threads?

Scope: one window, one photo. A sample photo (rendered in code, no decoder) or a dropped JPEG or
PNG; a handful of Basic sliders built from mkit; the photo redeveloped on every change; the time
each develop took shown on screen. Nothing is saved.

Out of scope for the PoC: catalog, library, history, masks, RAW, export, persistence.

### How it is built

- `webasm/` is its own crate (`laika-web`, a `cdylib`). It does not touch the Mac app's
  build.
- It takes the develop pipeline from the Mac app by path (`#[path = "../../src/imaging/mod.rs"]`),
  so there is one copy of the pixel maths. Whatever in `src/imaging/` stops a wasm build is
  fixed there, behind `cfg`, with the Mac build unchanged.
- The UI is a small new view. The real Develop panels are methods on `Laika` (`src/app.rs`)
  and reach into the catalog, the database and the file system, so they cannot be lifted out
  yet. That is the job of phase 2.
- Toolchain: nightly Rust (`wasm_thread`, which the web backend always pulls in, needs an
  unstable feature), `wasm-bindgen` CLI matching the locked `wasm-bindgen` crate, a static file
  server.
- The build is single-threaded (no shared memory, no special headers). Threads come in
  phase 4.

### Run it

```bash
webasm/scripts/build-app.sh
```

```bash
webasm/scripts/serve.py
```

Then open http://localhost:5184/app/ for the app, as it is published. The proof of concept
is still built by `webasm/scripts/build.sh` and is at http://localhost:5184. Both need the
`wasm-bindgen` CLI at version 0.2.126: they look in `webasm/.tools/bin`, then in wasm-pack's
cache. (0.2.126 because that CLI was already on this machine and all of this was built
offline; the Mac app's lockfile has 0.2.128.) `build-app.sh` builds small and slowly;
`PROFILE=release webasm/scripts/build-app.sh` is the quick build for looking at a change.

To publish: `artifact.html` is the page, and everything in `dist/app/pkg` goes with it under
`pkg/`, the `snippets` folder included (the JavaScript `src/page.rs` carries). The artifact
declares the `downloads` capability, which export needs. `build-app.sh` packs the module
with the `brotli` command when there is one (and publishes it as it is when there isn't).

What is where:

- `src/lib.rs`: start-up, fonts, theme.
- `src/view.rs`: the screen, the develop loop, the Compare and Time both checks.
- `src/page.rs`: the clock, and picked and dropped files.
- `src/checks.rs`: the settings the checks run.
- Changed in the Mac app for this: `src/imaging/mod.rs` (module gates; `cores` and `scope`,
  which the thread fan-out now goes through), `src/imaging/gpu.rs` (the GPU work as futures,
  the blocking functions as wrappers), and one-line changes at the fan-out sites in
  `detail.rs`, `effects.rs`, `detect.rs`, `geometry.rs`, `proxy.rs`. Phase 1 lists the rest.

### Steps

- [x] 1. Hello window: `gpui-pre-web` + mkit build for wasm32 and draw a themed window with text
      (fonts embedded, since the web font database starts empty).
- [x] 2. `src/imaging/` compiles for wasm32: fix the `cfg` gates (`effects`, `encode`, `tiles`),
      stand in for `std::thread::scope` fan-out and `Instant` where wasm has neither.
- [x] 3. CPU develop on screen: sample photo, Basic sliders, redevelop on change, timing shown.
- [x] 4. WebGPU develop: `webgpu` backend, device creation and read back made async, device kept
      on the main thread. Timing shown beside the CPU's.
- [x] 5. CPU and GPU compared in the browser (the 1/255 test, run in the page).
- [x] 6. A dropped or picked JPEG/PNG as the photo (the page's own drop and file input, since
      the web backend delivers neither).
- [x] 7. Write up the answers to the three questions under "Findings".

## After the PoC

Each phase ends with something that runs.

### Phase 1: the Mac app builds off macOS

The app's own crate (`laika`, the repository root) is to compile for a target that is
not macOS, with what it leans on the system for behind seams. The measure is

```bash
webasm/scripts/check-app.sh
```

which checks the crate for `wasm32-unknown-unknown` and counts the errors by kind and by
file. It started at 25 errors in four places and is at none (2026-10-11). Compiling is not
running: the open items below are what would fail, or be missing, once it runs.

The script ends with a list of calls that compile for a browser and then stop or fail there
(std's clocks, threads, processes, waiting on a future), outside tests. What is on it now is
expected: the tile workers' threads, `imaging::scope` and the `pollster` waits are all behind
`cfg(not(target_family = "wasm"))`, and the processes (Show in Finder, Edit In, `df`) fail
with an error rather than stopping the page. A clock or a thread turning up there is a bug.

How a seam is built: the front module keeps the types and the calls the app makes, and picks
a back end by target. The back end that asks nothing of the system is compiled on the Mac
too, so the Mac's test run tests it.

Done:

- [x] Dependencies by target (`Cargo.toml`): SQLite and `pollster` everywhere but the browser,
      wgpu's Metal backend on the Mac and WebGPU in the browser.
- [x] GPU develop awaited (`src/imaging/gpu.rs`, `src/app.rs`): the develop job awaits
      `develop_to_async` on every target, and `gpu::open` warms the GPU on every target.
- [x] Zoom tiles (`src/imaging/tiles.rs`): Core Image on the Mac (`tiles/core_image.rs`);
      elsewhere the photo is decoded once and regions are cut from it (`tiles/whole.rs`).
- [x] Export encoding (`src/imaging/encode.rs`): ImageIO on the Mac (`encode/image_io.rs`);
      elsewhere the `image` crate writes JPEG, PNG and TIFF at 8 or 16 bits with the colour
      space's profile (`encode/plain.rs`).
- [x] Colour space profiles (`src/imaging/space.rs`): where the system gives none, P3, Adobe
      RGB, ProPhoto and sRGB profiles are made with moxcms. On the Mac a test holds them to
      within a level of the system's.
- [x] Catalog storage (`src/db.rs`): SQLite where there is SQLite (`db/sqlite.rs`); elsewhere
      a store in memory with the same calls (`db/memory.rs`).
- [x] Apple Photos (`src/apple_photos.rs`): the reader is the Mac's alone
      (`apple_photos/reader.rs`); elsewhere there is no library to offer.
- [x] Decoding from bytes (`src/imaging/decode.rs`, `decode_bytes`): JPEG, PNG and TIFF
      through the `image` crate, turned as EXIF says. The web page uses it too.
- [x] Row fan-out in `src/imaging/` goes through `imaging::scope` and `imaging::cores`, and
      so do export's workers (`src/export.rs`).
- [x] Clocks: what is measured (develop and tile timings, how often the display is looked
      at) uses `web_time::Instant`, which is std's on the Mac and the page's clock in a
      browser. "Now" as a date or a time of day comes from chrono, which has a browser clock
      too (its `wasmbind` feature).
- [x] The zoom tile workers (`src/zoom.rs`): threads where there are threads. Where there
      are none, one task takes the same jobs in turn (`work_in_turn`), stepping aside for a
      millisecond after each so the page can draw. A test runs that task on the Mac.

What compiling does not settle was first listed here as open. Each item is now in the phase
that needs it: starting without a home folder and not offering what can't work (phase 2),
where a photo's bytes come from and what is kept between visits (phase 3), and files beyond
8-bit sRGB, XMP, export metadata and watermark text (phase 4). Linux and Windows are not
being pursued: nothing here is specific to the browser except the choice of wgpu backend,
and no backend is chosen for them in `Cargo.toml`.

### Phase 2: the real Develop module on the web

Done 2026-10-11. The page is now the app itself, not the proof of concept.

- [x] The app's own binary builds for the page (`scripts/build-app.sh`): `main` starts
      GPUI's web platform on the page's one thread, with IBM Plex Sans and Mono embedded
      (`assets/fonts/`; the web platform takes Plex Sans for the system's face). The build
      resolves from `webasm/app/Cargo.lock`, the app's lockfile with `wasm-bindgen` at the
      version of the CLI at hand. The module is 19 MB and is published in two parts, which
      `artifact.html` puts back together: a published file may be 15 MB at most.
- [x] It starts without a home folder. Preferences and the three kinds of preset are not
      written anywhere, the catalog is the one in memory, and since an empty catalog is all
      there would ever be to open, the sample shoot is there from the start.
- [x] The sample photos open in Library and develop in Develop, on WebGPU (the console says
      which, once: "develops run on the GPU"). Looked at in the page: the Basic sliders,
      history, 1:1 zoom, lens distortion, Upright, a brush mask, a sky mask, the crop tool,
      typing a title.
- [x] What can't work in a page is not offered (`src/host.rs` says what the place the app
      runs in can do, and the interface asks it): Import and Export, Edit In, the catalog
      menu and backups, folders on disk, Show in Finder, smart previews, XMP, preset and
      profile files, soft proofing, and the masks the system finds (subject, background,
      people, depth). Their shortcuts do nothing there.
- [x] Paste in text fields: the paste keys are left to the browser in a page, whose paste
      reaches the field through GPUI. (Checked with a paste event made in the page; a real
      ⌘V was not driven.)

Known and left:

- The app is laid out for a window at least 1100 px wide. It was only looked at in a pane
  691 px wide, where it is cramped but works.
- Shortcuts are bound to ⌘ alone, which a browser on Windows or Linux gives to the Windows
  key, and the hints beside menu items read "Super".
- The lens profile database is not in the page (5 MB of XML read from disk on the Mac): the
  Lens panel says it wasn't found, and the manual corrections work.
- A develop the GPU doesn't do (a photo with masks, an overlay) runs on the page's one
  thread and holds it up while it does.

### Phase 3: photos and persistence

Done 2026-10-11, by a different road from the one first planned. The plan was file handles
(the File System Access API) with copies in OPFS as the fallback, and `Origin` taught to hold
a handle. But the page is published in a frame, where a browser shows no file picker of that
kind, and the app already had the right idea for a photo whose file isn't there: the smart
preview. So:

- [x] Photos are handed to the page as bytes, picked ("Add photos…" in the header) or
      dropped (`src/handed.rs`, `src/page.rs`). Each is read with `decode_bytes`, and its
      smart preview (at most 2560 px, about half a megabyte) is all that is kept of it: the
      photo is an `Origin::File` whose file is nowhere, which the app already knows how to
      develop. JPEG, PNG and TIFF; the same bytes twice are one photo.
- [x] Where there are no files, smart previews are kept in memory under the names they
      would have had on disk (`src/shelf.rs`, and `Proxies` in `src/smart_preview.rs`).
- [x] The catalog in memory makes one JSON document of itself and starts again from one
      (`src/db/memory.rs`): photos with their settings, history, snapshots and masks,
      collections, the view, and what was found in which photo. The masks' coverage maps go
      on the shelf, a PNG each.
- [x] The page keeps the document and the shelf in IndexedDB (`src/kept.rs`, `src/page.rs`).
      It is read once, before the window opens, and written within a second of anything
      changing: there is no moment of quitting to save at. If the browser refuses, that is
      said once.
- [x] A photo removed from the catalog takes its smart preview with it.

Looked at in the page: two JPEGs dropped (4500 × 3000 and 2400 × 3600), an edit made, the
page reloaded, and both photos, the edit and its history were there. On the Mac the same
flow runs in the whole-app test, and the document's round trip has a test of its own.

Known and left:

- The original's pixels are not kept, only the smart preview: a handed photo is developed
  at 2560 px at most, and so would an export of it be.
- Nothing is read of the camera, lens or date (phase 4): a handed photo is dated when it
  was handed over.
- Everything kept is read into memory when the page opens, about half a megabyte a photo.
- Thumbnails are not kept: they are made again from the smart previews each visit.
- The file picker was not driven (a drop made in the page was): the button's click reaches
  the hidden input, which is as far as it was followed.

### Phase 4: threads, RAW, export

Worked through 2026-10-11. Done:

- [x] Export from the page (`src/export.rs`, `hand_back`; `src/export_dialog.rs`). One photo
      at a time: each is developed and encoded as on the Mac, then handed to whoever is
      using the page to save (`page::save`). Published as an artifact that goes through the
      viewer's own "save this file?" (the `downloads` capability, which the publish has to
      declare); served on its own it is the browser's ordinary download. The dialog there
      offers naming, JPEG or PNG, quality, colour space, depth, size and sharpening, and fits
      a narrow window. A test hands three sample photos back and checks the stops.
- [x] What a file says of itself (`src/imaging/exif.rs`): camera, lens, exposure, date and
      place, read from the file's bytes with the `exif` crate. A handed photo is dated when
      it was taken, and the lens profile has a lens to look up.
- [x] Files beyond 8-bit sRGB (`decode_bytes`, and `Reader` in `src/imaging/space.rs`): a
      file whose profile is a wider space's (a phone's Display P3) or whose samples are 16
      bits comes with its pixels as light, as ImageIO's decode gives them.
- [x] Camera RAW (`src/imaging/camera_raw.rs`), through the `rawler` crate: demosaiced, with
      the camera's white balance and colour, as light. Three Nikon D600 files (24 MP) read
      on the Mac in about 4 s each and look like Apple's rendering of them; one was dropped
      on the page and came up there with its EXIF. The page's build uses a copy of the
      crate with its clocks taken out (`scripts/vendor-rawler.sh` says why); the Mac's
      tests use the crate as published, and the Mac app itself doesn't link it.
- [x] ICC profiles for P3, Adobe RGB and ProPhoto (done in phase 1, with moxcms).

Not done:

- Threads. A shared-memory build needs the page to be cross-origin isolated, and the frame
  an artifact is shown in is not allowed that (its `allow` list has no
  `cross-origin-isolated`). So in the place this is published there can be none, and the
  work was not started. What it costs: a develop the GPU doesn't do (masks, overlays), a
  RAW being read, and an export each hold the page's one thread while they run. Served
  from a host of its own with the right headers it would be worth doing: `imaging::scope`
  and the tile workers' `work_in_turn` are where a pool would go.
- A RAW is not told apart as a RAW: its As-shot white is not worked out as a temperature
  (Temp and Tint are relative, as a JPEG's are), highlights past white are cut off, and
  there is no camera rendering to match.
- `rawler` is LGPL-2.1, and the page's module links it. Whether that suits how this is
  given out is a decision still to make; taking it out again is one dependency, one module
  and one call in `decode_named`.
- XMP without ImageIO: nothing reads or writes settings in or beside files off the Mac.
- Export without ImageIO writes no metadata (the original's EXIF, the catalog's title,
  caption, keywords and rating) and draws no watermark text.
- Export in bands, for full-size photos: a page's photos are smart previews, 2560 px at
  most, so there is nothing that large to export yet. Keeping originals is the step before.
- The lens profile database (5 MB of XML) is not in the page.
- The module itself is still 21.5 MB once unpacked (see "Loading" below for what is fetched).
  By crate, its code is GPUI 2.8 MB, Laika 2.3, the RAW decoder 1.1 with another 0.5
  for the JPEG XL inside it, the WebGL fallback's shader compiler and core 1.2, and image
  formats nobody opens here (EXR, WebP) 0.6; the rest is small. None of the large pieces
  can be left out without giving up what they are for, or changing GPUI's own features.
- In the published page, export was followed as far as a visitor who is not signed in can
  go: the dialog opens (⌘⇧E; the header's button is off the edge of a very narrow pane),
  and the hand-over answers "Files can't be saved from this view", which is the viewer
  saying it gives such a visitor no way to save. With the owner signed in it should ask
  "save this file?"; that was not seen. Served locally the export does hand over a JPEG.
- Where the viewer gives no way to save, Export is still offered and says so when tried.
  It would be better not offered.

### Loading (2026-10-12)

- [x] What is fetched is a third smaller. Whoever serves the page already packs files on
      the way (gzip: the 21.5 MB module was 7.35 MB over the wire). The module is now
      published packed with brotli, 4.56 MB, and unpacked in the page by a 200 KB module of
      its own (`webasm/unpack`; browsers have no brotli a page can call), which takes
      about 0.1 s. In all 4.7 MB is fetched, in one part where there were two.
- [x] The page's "Loading" stays up, with its meter, until the app has drawn a frame
      (`page::ready`), where it used to go as soon as the canvas was made. A start that
      stops partway says so there; a tab that isn't in front says it will finish when it is.
- Measured in the published page, in a tab in front, on a first visit: the loading screen
  at once, the module fetched by 2.7 s, the app drawn at 3.5 s.
- What was tried and left: `wasm-opt -Os` (7% off the unpacked module, nothing off the
  packed one), and building everything for size alone (`opt-level = "z"`: 3% off both, for
  slower code).
- The "blank for over a minute" written here earlier was a mistake of testing, not of the
  page: it was looked at in tabs that were not in front, where a browser stops drawing and
  slows timers to one a second. The page reports its stages to whoever frames it
  (`postMessage`, `{ laika: stage, at: ms }`), which is how that was found.

### Phase 5: the Mac's Photos library, from the page

Worked through 2026-10-13, after finding 4 below said a page can read the library. Served on
its own (localhost for now) and in Chrome or Edge, the page follows the Photos library as the
Mac app does (`src/photos_sync.rs` says what following is). No server is involved: the page
reads the library's own files, through a folder its visitor chooses. Done:

- [x] The way in (`src/photos_page.rs`). The header's **Photos library…** asks for a folder:
      the library, or the Pictures folder it is in. Only reading is asked for. The folder is
      kept in the browser's storage, so a later visit has it again: at once if the browser
      still allows it, and after **Reconnect Photos…** if it wants its visitor asked. The
      button is not offered where a page can't ask (a published artifact's frame, Safari,
      Firefox).
- [x] The database, read by SQLite in the module (`rusqlite` 0.40 through `sqlite-wasm-rs`;
      the Mac app moved to 0.40 with it), with the Mac app's own reader. SQLite is C, so the
      page's build needs a clang that makes WebAssembly (`scripts/wasm-cc.sh` finds
      Homebrew's). What Photos wrote last is in a journal beside the database, and SQLite
      can't use the journal here, so the journal's pages are laid over the database's
      (`src/apple_photos/journal.rs`).
- [x] Read in a worker, a piece at a time (`src/photos_worker.rs`,
      `src/apple_photos/paged.rs`). The first way read the whole of `Photos.sqlite` (323 MB
      in the user's library) into the module's memory, which a module never gives back: the
      page held 1.4 GB afterwards. Now the page starts a worker on the same module, which
      finds itself with no window and waits to be asked. SQLite there reads the database
      where it lies, 256 KB at a time as it wants them (a worker can read a file and wait
      for it, which the page can't), keeping 12 MB of them. What was read goes back as text
      and the worker is ended. If no worker starts, the library is read the first way.
- [x] Following. The catalog is brought up to the library when the page opens and when
      **Sync Photos** is pressed: photos added in Photos come in, photos deleted there show
      under Missing photos, the collections follow the albums. It is the Mac app's code
      (`compare`, `take_library_changes`).
- [x] Pixels, fetched as they are wanted and held for the last four photos worked on
      (`src/fetched.rs`). The grid's thumbnails are Photos' own small previews. A photo
      opened shows Photos' larger preview at once, and in Develop its original is then
      fetched and takes the preview's place: a NEF is decoded in the page. Export fetches
      the original too. An original the page can't decode (HEIC) stays on Photos' preview.
- [x] Checked in the browser against a library made for it (`scripts/make-library.py`,
      served beside the page and opened with `?library=../library/`, since nothing can work
      a file dialog for a check): a NEF, a JPEG, a PNG with no previews, an HEIC, a video
      and an album. All of the above was seen there, and a change made to it (a photo added,
      one deleted, the album renamed, all still in the journal) came through a sync.

Measured there (the quick `release` build, the browser pane on the user's Mac):

- Photos' preview of a photo is on screen about 0.1 s after it is chosen.
- A 24 MP NEF is fetched and decoded in 2.7 s, on the page's one thread, which is held
  while it decodes. It is kept at 2560 px, as every photo in the page is.
- The made library is read through in 0.03 to 0.3 s. With 9,000 more photos in its database
  (rows only) the reading took 0.14 s, and the grid and the panels stayed usable with 9,028
  photos in the catalog.
- The catalog with 9,028 photos is a 7.8 MB document, and writing it out takes 0.13 to
  0.22 s of the page's thread. It is written whole whenever anything changes, so it is now
  written less often the longer it takes (`src/kept.rs`: at most a fifteenth of the time).

On the user's own library (2026-10-13, their Chrome 153, the `web` build, Pictures chosen
with the page's button):

- The library was read through in 2.6 s, database and all, and its 8,831 photos came into
  the catalog. The grid and the filmstrip filled with Photos' previews.
- A photo's preview was on screen in 0.13 to 0.2 s. Two NEFs were fetched and decoded in
  1.5 s and 2.4 s. An HEIC stayed on its preview, as expected.
- The catalog is then an 8.1 MB document that takes 0.12 to 0.13 s to write out.
- The page held 1.4 GB afterwards (`measureUserAgentSpecificMemory`). Most of that is the
  module's memory, which grew to hold the 323 MB database and, being WebAssembly's, never
  shrinks again.

The prototype was deployed to Cloudflare Pages in October 2026 under the previous name.
The rename does not change that deployment or move browser storage to another origin. A future
deployment of Laika should contain only `webasm/dist/app`, without server-side code, the
made library or the experiments. Use the chosen Pages project, after it has been created:

    webasm/scripts/build-app.sh --offline
    wrangler pages deploy webasm/dist/app --project-name "$LAIKA_PAGES_PROJECT" --branch main --commit-dirty=true

Seen on the previous deployment: the app starts on the sample shoot, develops on the GPU, and
offers **Photos library…**. A library has not been opened from there yet.

What the browser kept was lost once (2026-10-13). After that reading, the user's tab was
reloaded and came up with the sample shoot: both of the page's databases in the browser's
storage were gone, and nothing had been refused. The disk had 295 MB free at the time (a
build here filled it), and a browser clears a page's storage when the disk runs short. The
page now asks the browser to hold on to its storage (`page::hold_storage`) and says in the
console whether it agreed. Chrome did not agree for localhost. A catalog saved as a file in
a folder the visitor chooses would not depend on it.

Not done, or not seen:

- The worker's reading of the user's own library, and what memory the page holds after it.
  The made library reads right through it (the same photos, nothing new or gone).
- The catalog as one document. With a library's worth of photos an edit costs a 0.2 s
  pause every few seconds. Photos kept one to a row would cost nothing to speak of.
- Nothing watches the library from the page: it is read on opening and when asked.
- No way to stop following from the page (the Mac's is in the Catalogs dialog, which the
  page doesn't have).
- A RAW decoded here comes out darker than Photos' rendering of it, which is now seen one
  after the other. That is phase 4's RAW decode, which has no camera rendering to match.
- HEIC originals. Chrome doesn't decode them and the module has no decoder for them.
- Full-size work. Everything is still developed at 2560 px at most, originals included.

## Not in the web edition

The Photos library where the page is not served on its own, Move to Trash, Edit In, Show in Finder, card detection, the ColorSync
profile scan and soft proofing with it, per-display ICC (the browser manages colour; the
canvas is sRGB or Display P3), folders on disk, catalogs as files with their backups, and
the Vision masks (subject, background, people, depth) unless a model is shipped for them.

## Known constraints

- Nightly Rust is required by the web backend.
- Without WebGPU the develop runs on the CPU, and without threads that is on the main thread.
- wasm32 memory tops out at 4 GB and never shrinks.
- Keyboard layout is fixed to US in the web backend; menus, file dialogs and file drops are not
  provided by it.

## Findings

Measured on 2026-10-11 on an M1 Max, in the Claude desktop app's browser pane (Chromium,
WebGPU), on the 1800 × 1200 sample photo. Release build, one thread, no `wasm-opt`.

### 1. Do GPUI's web backend and mkit build and draw? Yes.

- `gpui-pre-web` 0.3.5 and mkit built for `wasm32-unknown-unknown` on nightly with no source
  changes and no special flags. A clean build took 2 min 36 s.
- GPUI chose WebGPU for its own drawing. mkit's precision slider, segmented control and button
  draw and take clicks and drags.
- Text needs fonts added before the window opens. The page embeds Inter and Fira Mono (both
  OFL, copied from the `cosmic-text` crate's sources).
- The module is 17 MB (5.3 MB gzipped, 3.5 MB with Brotli), fonts included.

### 2. Do the shaders compile in the browser and match the CPU? Yes.

- Both shaders compiled unchanged. Device and passes were ready in 13 ms.
- On 18 cases (each pipeline stage alone, then many together), all are within 1/255 in every
  channel of every pixel, and 0.011% of values differ at all.
- At first the perspective transform had one pixel 70 levels out, at (1044, 5): the CPU put it
  outside the photo and the GPU inside. The Mac app did exactly the same on Metal at this size
  (same pixel, same values), so the browser added nothing: the photo ended at a line half a
  pixel past its edge, and the two round where a pixel comes from differently. Fixed the same
  day in `src/imaging/geometry.rs` and `gpu/geometry.wgsl`: the photo now ends in a fall a
  pixel wide, centred on where the line was. The Mac app has a test for it at this size.
- Counts of values a level apart are the same as on Metal or within a few (grain: 16,621 both).
- Not compared yet: 16-bit output, and the wide colour spaces (P3, Adobe RGB), whose profiles
  come from CoreGraphics today.

### 3. How fast is a preview develop?

| | Browser | Mac app |
|---|---|---|
| GPU, default settings | 13.7 ms median, 11.2 best | 6.5 ms |
| GPU, many stages | 16.0 ms median, 13.5 best | |
| CPU, default settings | 82.9 ms (one thread) | 13.8 ms (all cores) |
| CPU, many stages | 579.9 ms (one thread) | |

- WebGPU is about twice the Mac app's GPU time and stays interactive: sliders redevelop the
  photo as they move. The page never waits on the GPU; the read back arrives as a future.
- The CPU path on one thread is sluggish at default settings and not usable for editing with
  many stages on, and it runs on the main thread, so the page freezes for as long as it takes.
  Without WebGPU the web edition needs threads (phase 4) before it is worth having.
- The Mac app's column is from a test build of the same photo and settings (the crate
  optimised, its dependencies not), run the same day as a control.
- Once per photo: drawing the sample 135 ms, preparing it (brightness and two blurs) 60 to
  100 ms, reading and shrinking a dropped 24 MP JPEG 580 ms. All on the main thread today.

### Other things learned

- Offline builds work: every crate the web backend needs was already in the lockfile.
- wgpu's handles are not `Send` on the web. The PoC turns on wgpu's
  `fragile-send-sync-non-atomic-wasm` so `gpu.rs` can keep them in its statics. That stops
  being allowed in a shared-memory build, where the device has to stay on the main thread.
- GPUI's web window is sized wrongly under the browser pane's emulated viewport sizes (it drew
  into about half of an emulated 1280 × 800). At the pane's own size it is right. Not looked
  into; it may only be the emulation.
- The file picker button was checked by intercepting the input's `click()` and by feeding the
  input a file; the system's own dialog was not driven.
- Not tried: Safari, Firefox, a phone, a browser without WebGPU (the code falls back to the
  CPU when `open` finds none, but that path has only been taken by switching to CPU by hand).

### 4. Can a page read the Mac's Photos library, with no server? Yes, through Pictures.

Asked on 2026-10-13 with `webasm/experiments/photos-access.html`, served from localhost and
opened in Chrome 153 on the user's Mac, against their real library (8,831 photos).

- **Handing it over:** the folder picker, given the Pictures folder, gives the page the
  library inside it as an ordinary folder, read-only. The first try with the picker was
  cancelled, so whether the library itself can be chosen there is not known. A drop from
  Finder was not tried, nor was asking for the same folder again on a later visit (the handle
  was put in IndexedDB for that).
- **macOS:** nothing was refused. Everything below was read from inside the library.
- **The database:** `Photos.sqlite`, 323 MB, in WAL mode with a 1 MB journal beside it. Read
  whole in 0.4 s.
- **Originals:** 10,713 files listed in 0.4 s. A 34 MB NEF read in 31 ms.
- **What Chrome decodes by itself:** JPEG and PNG originals. Not NEF, DNG or HEIC.
- **Photos' own previews** (`resources/derivatives`), all JPEG, all decoded by Chrome:
  `_1_105_c` about 1084 × 724 for 9,233 assets, and `_1_100_o` at full size (6016 × 4016) for
  6,180, which is about as many as there are RAW files. Listed in 0.7 s.
- **SQLite in the page:** `rusqlite` 0.40 builds for `wasm32-unknown-unknown` (through
  `sqlite-wasm-rs`) and can open a database from bytes. Both are already in cargo's cache. The
  app is on 0.32, for the Mac only. Not built or run for the page yet.
