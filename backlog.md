# Laika backlog — Lightroom Classic parity

Updated: 2026-10-11. L01–L26, L29 and L32–L34 are done. L27 is built but its sky check is not met. Partial progress is noted under L08, L28 and L31; everything else is open.

## Product goal

Grow Laika from a faithful build of the design canvas into a photo editor that a
photographer can move a real shoot into. That means import, cull, organize, edit, and export
without losing work, and coming back next week to find everything as they left it.

**Lightroom Classic is the benchmark.** Laika already follows its Library/Develop structure
and vocabulary. Where Lightroom's behaviour is well understood by users (shortcuts, panel order,
slider semantics, history), match it unless there is a stated reason not to.

The kit is part of the product. Build on mkit components first. Where mkit lacks something an
item needs, the item says so, and the fix goes into mkit (spec first, per mkit's `AGENTS.md`)
rather than becoming a one-off in this app.

This backlog is grounded in the current source, not in a live usability study.

## Current baseline

| Area | Implemented foundation | Gap against Lightroom Classic |
| --- | --- | --- |
| Catalog | In-memory `Catalog` with photos, folders, three collections, quick collection, previous-import batch | **Nothing persists.** Quitting loses every edit, rating, keyword and import. No catalog file, no sidecars, no backup |
| Import | File picker for JPEG/PNG; decodes to a 2048 px source in memory; previous-import source | No RAW, no EXIF, no folder import, no copy/move/rename, no duplicate detection, no progress or cancel, no drag and drop |
| Library | Grid with filter, search, sort, thumbnail size; multi-select with batch actions (L06); ratings, pick flag, quick collection, keywords, title, caption; Loupe, Compare and Survey views (L08) | Smart collection "Five stars" is hard-coded; collections can't be created |
| Develop | CPU pipeline on a 1800 px preview: WB, tone, presence, B&W, vignette; presets, auto tone, history, copy/paste, before/after, loupe with Fit/Fill/1:1/3:1 | 1:1 shows an upscaled preview, not full resolution; history and presets are not saved; Detail and Lens panels are placeholders; no crop, healing, masks, profiles, snapshots or virtual copies |
| Output | Saves the selected photo to JPEG (quality 92) or PNG at full resolution through a save panel | No export dialog, presets, resizing, sharpening, color space, naming, watermark, batch export, or publish services |
| Shell | Two modules, header notices, keyboard shortcuts for navigation, rating, pick, copy/paste, import/export | No menu bar, context menus, preferences, undo for non-develop actions, resizable panels, full screen, or secondary display |

Source anchors: `src/app.rs` (state, jobs, import/export, actions), `src/develop.rs`,
`src/library.rs`, `src/catalog.rs` (model, presets, collections), `src/imaging/develop.rs`
(pipeline), `src/imaging/scene.rs` (sample shoot) and `src/ui.rs` (`COMPACT_DARK`, layout).

## Priorities and delivery order

- **P0 — Trust and a complete shoot:** work survives restart, real camera files come in with
  their metadata, and a shoot can be culled, cropped, batch edited and exported.
- **P1 — Lightroom-class editing and organization:** the Develop panels, local adjustments,
  and the Library tools that make thousands of photos manageable.
- **P2 — Broader workflow:** output modules, merges, tethering and specialist features.

| Milestone | Exit condition | Items |
| --- | --- | --- |
| 1. Trust | Edits, metadata and imports survive quit and reopen; failures are visible | L01–L05 |
| 2. Complete one shoot | Import RAW from a card, cull with flags and labels, crop, batch edit, export a set | L06–L15 |
| 3. Editing depth | Every placeholder panel works; snapshots, virtual copies and sync settings | L16–L25 |
| 4. Local adjustments | Masks, healing and red eye, with a full-resolution GPU pipeline | L26–L30 |
| 5. Organize at scale | 50 000-photo catalogs stay fast; filter bar, smart collections, keyword hierarchy, stacks, map | L31–L39 |
| 6. Output and pro workflow | Export presets, publish, print, slideshow, merges, tethering, external editors | L40–L48 |
| Cross-cutting | Shell conventions, preferences, performance and accessibility gates | L49–L53 |

Performance and image fidelity gates apply from milestone 1. L28 (GPU pipeline) is listed in
milestone 4. Full-resolution zoom (L09) turned out not to need it: CPU tiles from Core Image
meet L09's targets. L28 still matters for edit speed on large files and export throughput.

## mkit: what exists and what the app needs from it

Components already in mkit's registry that this backlog uses: `curve-editor`, `colour-tools`,
`gradient-editor`, `layer-panel`, `tree`, `data-table`, `dialog`, `sheet`, `toast`,
`context-menu`, `dropdown-menu`, `menu-bar`, `command-palette`, `shortcut-editor`, `progress`,
`status-bar`, `file-drop-zone`, `date-picker`, `calendar`, `split-pane`, `virtual-list`,
`reorderable-list`, `property-inspector`, `multi-select`, `scrubbable-number-field`,
`form-layout`, `checkbox`, `switch`, `radio-group`, `tabs`, `key-hint`.

Gaps found while building Laika. Each is referenced by the items that need it:

| ID | Gap | Needed by |
| --- | --- | --- |
| K1 | `Button`, `IconButton` and `Tooltip` take a new id from a global counter on every construction, so rebuilt-each-frame buttons lose clicks that span frames unless the caller passes `.id()`. A tooltip's id is part of its child's identity, so a button inside a tooltip without one dropped real clicks whatever the button's own id (Before / after did). `Tooltip::id` was added 2026-10-04 and all 25 tooltips in the app now pass one; the headless app test clicks Before / after for real and fails without it | Everything (workaround in place: `ui::id`, on the button and on its tooltip) |
| K2 | `Slider`/`PrecisionSlider` tracks can't be tinted (Temp, Tint, HSL hue sliders). Closed for `PrecisionSlider` 2026-10-04: `track_gradient(from, to)`, used by Temp, Tint and the colour mixer. Two colours only, and `Slider` has no equivalent | L18, L19 |
| K3 | `Histogram` stacks channels; Lightroom overlays them, and dragging regions edits tone. Closed 2026-10-03: `overlay`, `bare`, `channel_colors` and the `InteractiveHistogram` view | L16 |
| K4 | No virtualized 2D grid for thousands of thumbnails | L31 |
| K5 | `Viewport` starts at 100%, with no initial Fit. Its zoom strip can be hidden (`show_toolbar(false)`, added 2026-10-02 for L08). Partly closed 2026-10-05 for L23: `pointer_events` reports the pointer in world coordinates (`PointerInput`: moved, pressed, dragged, released, left) without panning, and `overlay` paints a layer over the scene that can draw text. Still open: an initial Fit, a way to set the overlay after construction, and overlay handles that take the pointer themselves | L09, L26 |
| K6 | `ToggleButton` is text only; toolbars need icon + label toggles with `aria-pressed` | L08, L26 |
| K7 | `DisclosureTrigger` has no slot for a header control (Lightroom's per-panel on/off switch). Closed 2026-10-04: `DisclosureTrigger::trailing` and `Switch::label_hidden` | L17–L22 |
| K8 | No colour-label swatch control | L07 |
| K9 | No date scrubber: `timeline` is a tracks-and-clips editor, so the Library timeline's year/month scrubber is custom (`timeline.rs`) | L08 |
| K10 | No justified (aspect-preserving) photo layout; the gallery's `justify` lives in the app | L08, L31 |
| K11 | **Fixed 2026-10-01.** An open `Select` list didn't occlude, and `Slider`/`PrecisionSlider` hit-tested raw bounds in the capture phase, so clicking a menu item also pressed the slider under it. The popup now occludes and the sliders use a hitbox (`is_hovered_at`) | L04 |
| K12 | `Tree` rows were an id and a label. Partly closed 2026-10-05 for L34: a trailing `detail`, `ContextRequested` on a right-click or Shift+F10, `set_roots`, `set_active` and `expanded()`. Still open: an icon on a row, and something dropped on a row (the Collections panel needs both, so its rows stay the app's own) | L33, L34 |
| K13 | `DatePicker`'s calendar can't be clicked unless the picker is the window's root: its outside-press handler covers only the input row, so a press on a day counts as outside and closes it. A typed date only counts after Enter, and the calendar opens on the month it first showed. Found 2026-10-05 by the smart collection editor, which takes typed dates instead | L33 |
| K14 | **Fixed 2026-10-05.** An open `ContextMenu` didn't occlude, so a click on a menu row also clicked whatever lay under it (choosing from a collection's menu selected the photo behind the menu). Its panes now occlude, with a test that fails without it | L33 |
| K15 | `SplitPane`'s two panels must be views, and its orientation is fixed when it is built. A parent that draws both halves itself (Develop's loupe, with its tools' overlays) needs a wrapper view per half that calls back into it, and a new pane to turn the split | L24 |
| K16 | `LayerPanel` had eyes on layers only, a lock on every row and no room for a word beside a label. Partly closed 2026-10-06 for L26: a group can carry visibility (`with_visibility`), `lockable(false)` leaves the locks out, and `with_detail` puts a muted word after the label. Still open: a layer row always has an eye (a mask's components have nothing to hide, so theirs does nothing), and a click on a row's own buttons also reaches the row, so a group's move arrows fold it | L26 |

## P0 — Trust and a complete shoot

### [x] L01 — Persist the catalog

**Result: done 2026-10-01.** `cargo test` (37 tests) passes. These checks were run in the app on
the 8,812-photo test catalog:
- I selected a photo in Timeline view, rated it, killed the process with SIGKILL, and relaunched.
  The rating, the selected photo and the view came back, and the timeline opened at that photo's
  day.
- A brand-new catalog file opens to the empty-catalog screen.
- The Catalogs dialog opens with ⌘⇧O.

What was built:
- **Schema migrations:** `db.rs` runs an ordered list. Each step is one transaction with its
  `user_version` bump. Released migrations are never edited.
- **Upgrade safety:** before upgrading, the catalog is copied to `<file>.schema-<n>.backup`.
  Catalogs from a newer Laika, and SQLite files that aren't catalogs, are refused before
  anything is written. Tests check they stay byte-identical.
- **Migration test:** opens a frozen schema-1 fixture. Another test upgrades it with a test-only
  migration and checks the backup and every row.
- **When edits are written:** discrete edits (rating, flag, presets, auto, reset, paste, history,
  white balance, keywords, title, caption, quick collection) are written immediately. Only slider
  drags wait for the 400 ms debounce, so a kill loses at most the drag in progress. Pending
  writes also flush at quit.
- **Restored at launch:** the selection, module, Library view, source, filter, sort and
  thumbnail size are stored in the catalog's `meta` and restored. A photo or collection that no
  longer exists falls back to the default.
- **Catalogs dialog** (mkit `Dialog`, from the catalog name in the header or ⌘⇧O): shows the
  open catalog and recent ones, with New and Open. The last-opened catalog and the recent list
  live in `preferences.json`. Background jobs carry a catalog generation, so a develop,
  thumbnail or import that finishes after a switch is discarded.
- **First run:** a new catalog starts empty, with an mkit `EmptyState` offering Import or "Try
  with sample photos". Photo actions and Export are inactive while the catalog is empty.

Not built here, by design:
- Save-failure UI beyond the existing header message, and scheduled backups (L02).
- Renaming or deleting catalogs from the dialog.
- Merging catalogs.

- **Problem:** The catalog lives only in memory. Quitting discards every rating, keyword, edit,
  history step and imported photo.
- **Deliver:** A SQLite catalog (WAL) holding photos, folders, collections, settings, history
  and metadata, opened at launch and written through on every change. Store develop settings
  as a versioned, named-field record, not as positional arrays, so new sliders don't break old
  catalogs. Create the catalog on first launch, offer to open or create another, and keep the
  bundled sample shoot as an opt-in "Try with sample photos" item.
- **Done when:** Quit and reopen restores the selection, every edit, the full history, ratings,
  flags, keywords, collections and imported files. A schema migration test opens a catalog
  from the previous version. Killing the process mid-edit loses at most the in-flight drag.
- **mkit:** `dialog` (open or create catalog), `empty-state` (first run).
- **Touchpoints:** `catalog.rs` (becomes the persistence layer), `app.rs` (load at launch,
  write on edit).

### [x] L02 — Show save state and recover from failures

**Result: done 2026-10-01.** `cargo test` (42 tests) passes. These checks were run in the app on
a copy of the 8,812-photo test catalog:
- **Locked catalog:** another process held an exclusive lock for 30 s while I rated a photo. The
  write failed, the Error banner and "Not saved" appeared, and the rating stayed in memory. Once
  the lock was released, the automatic retry wrote it.
- **Quit:** closing the window with a selection change still inside its debounce wrote it, then
  made the scheduled backup. That backup passes `PRAGMA integrity_check` and holds all 8,812
  photos.

What was built:
- **Write queue** (`save.rs`): writes run on a background thread, one at a time. Each is a
  snapshot (`db::WriteBatch`) of changed photos, catalog state and view state, applied in one
  transaction. Changes made during a write go into the next one, so an older snapshot can never
  overwrite a newer one.
- **Failure handling:** a failed batch goes back into the dirty set, so edits stay in memory. It
  is retried every 10 s, on any later edit, or from Retry.
- **When writes happen:** a trailing write on photo switch and module switch. A blocking flush
  on quit and before switching catalogs; the switch is refused if edits can't be written.
- **Save indicator:** the header shows Saved (the tooltip gives the time), Saving… or Not saved.
  Not saved is red and clickable to retry.
- **Failure banner:** an mkit `InlineAlert` (Error) gives the reason, says edits are kept, and
  offers "Retry now". If the catalog couldn't be opened at all, it explains that and offers
  "Open another catalog…".
- **Notices:** these are now mkit `Toast`s in the bottom-right corner instead of a 4-second
  header line.
- **Backups:** made with SQLite `VACUUM INTO` into `Backups/` next to the catalog. The newest 10
  are kept. The schedule follows Lightroom (once a week at quit by default; also daily, every
  quit, never) and is stored per catalog.
- **Back up and restore:** "Back up now" and Restore are in the Catalogs dialog, which acts as
  catalog preferences until a Preferences window exists (L50). Restore asks for confirmation,
  backs up the current catalog first ("before restore"), restores through SQLite's
  online-backup API on the open connection, then migrates an older backup forward.
- **Quitting:** ⌘Q is bound, closing the window quits, and quit work runs once either way.
- **Read-only and locked catalogs:** they open and show their photos; writes fail with the
  SQLite reason. A 2 s busy timeout absorbs short locks without blocking the UI.

Not verified in the app, and why:
- **Clicking Restore and Back up now:** the testing tool's background clicks don't reach GPUI.
  The database restore, backup listing and pruning are unit-tested.
- **The banner's on-screen look:** the window was hidden behind other apps during the lock test,
  so macOS had paused its drawing. The accessibility tree showed the banner's "Retry now"
  appear on failure and disappear after recovery.

- **Problem:** Once L01 exists, writes can fail (disk full, permissions, locked catalog). Today
  there is nowhere to surface that, and header notices disappear after four seconds.
- **Deliver:** A save indicator (saved, saving, failed with reason, retry), a background write
  queue with a trailing flush on photo switch, module switch and quit, and automatic catalog
  backup before migrations and on a schedule (Lightroom asks at quit; offer the same).
- **Done when:** A read-only catalog shows a persistent failure with a reason and keeps edits in
  memory until retry succeeds. Quit flushes pending writes. A backup can be restored from
  Preferences.
- **mkit:** `toast` (replaces the header notice), `inline-alert`, `status-bar`.
- **Touchpoints:** `app.rs` (`show_notice`), the new persistence layer.

### [x] L03 — Real import: folders, copy or add, previews, progress

**Result: done 2026-10-01.** `cargo test` (50 tests, including 7 for `ingest`) passes. The
in-app runs used a generated 510-file card (500 unique JPEGs plus 10 byte-identical copies),
opened with Laika the way Finder's "Open With" does, into a copy of the 8,812-photo test
catalog. That catalog was schema 1, so opening it also ran the real schema 1 → 2 upgrade with
its backup.
- **Copy import:** 500 photos were copied into `Pictures/2026/2026-10-01/` and recorded in the
  catalog. The 10 copies were skipped as duplicates. Every copy's SHA-256 matches its original
  and the hash stored in the catalog. No partial files remained, all 510 originals stayed on
  the card, and previews were built during the import.
- **Responsive UI:** the sheet repainted "Copying 22 of 510" with a progress bar while the copy
  ran in the background.
- **Cancel:** with 114 files copied, Escape cancelled the import. Nothing was left in the
  destination (no files and no dated folders), and the catalog was unchanged.
- **Duplicates are real:** a first run reported 254 duplicates. They were genuine: my test-card
  generator repeated images every 256 frames, so those files were byte-identical. I fixed the
  generator, not the importer.

What was built:
- **`ingest.rs`** (no UI):
  - recursive scan for 27 photo and RAW extensions, skipping hidden files and packages
  - camera cards (any mounted volume with a `DCIM` folder)
  - Add / Copy / Move, with dated folders (`YYYY/YYYY-MM-DD`)
  - naming templates (original, date + original, custom name + sequence) with collision-free
    names
- **Verified copies:** each copy is written as `.<name>.laika-partial`, synced, re-hashed
  and checked against the source's SHA-256, then renamed into place.
- **Duplicates:** an exact content hash catches duplicates within a run and against the catalog.
  A name + size match flags "suspected" duplicates in the review grid before import, as
  Lightroom does.
- **Cancel and failure:** a cancelled run, or one the catalog can't record, removes its copies
  and any folders left empty. A move deletes originals only after the catalog commit.
- **Schema 2** adds `file_size` and `content_hash`, with an index on the hash.
- **The import sheet** (mkit `Sheet`):
  - **Sources:** cards, folder or files, dropped or opened items, and the Apple Photos library.
  - **Review grid:** virtualized, with lazy thumbnails, tick and untick, Select all/none and
    Duplicate badges.
  - **Options:** Import as (`SegmentedControl`), destination, dated folders and skip-duplicates
    (`Checkbox`), naming and develop preset (`Select`), keywords (`TagInput`).
  - **Progress:** a footer with `Progress`, Cancel and a summary listing problems.
  - **Shortcuts:** ⌘↩ imports. Escape (or ⌘.) cancels a running import, otherwise it closes the
    sheet. Closing mid-import also cancels.
- **Remembered options:** import settings are saved per catalog and restored the next time.
- **More ways in:** folders and photos dropped on the window, or opened with Laika (`open
  -a`, Finder's Open With; the bundle declares folders and images), open the sheet with them.

Not verified in the app, and why:
- **Drag and drop, a real mounted card, Move mode, renaming, presets and keywords on import:**
  the testing tool can't drag or click inside GPUI, and no card was mounted. Move, naming and
  rollback are unit-tested; card detection and drop handling are not.
- **mkit focus gap:** the `Sheet` doesn't take keyboard focus when it opens, so its own Escape
  handling never fired. The app routes Escape itself.

- **Problem:** Import accepts single JPEG/PNG files only, decodes everything on one task, and
  shows no progress. Lightroom's import is the front door of the app.
- **Deliver:** An import sheet with sources (folder, card, drag and drop) and three modes:
  **Add** (reference in place), **Copy**, and **Move** to a dated folder structure. It also
  needs a destination picker, file renaming templates, metadata and keywords to apply on
  import, a develop preset to apply, a "don't import suspected duplicates" option (content
  hash), and a selectable thumbnail grid of incoming files. Generate thumbnails and previews in
  a background queue with progress and cancel.
- **Done when:** Importing a 500-file card copies, verifies, previews and lists every file. The
  UI stays responsive. Cancel leaves no half-imported photos. Duplicates are skipped and
  reported.
- **mkit:** `sheet`, `file-drop-zone`, `file-field`, `form-layout`, `select`, `tag-input`,
  `checkbox`, `progress`, `virtual-list`.
- **Touchpoints:** `app.rs` (`import`, `finish_import`), `catalog.rs` (`Origin`, folders).

### [x] L04 — RAW decoding and camera profiles

**Result: done 2026-10-01 (macOS).** `cargo test` passes (54 tests, including 4 for the new
`imaging/color.rs`). The two ignored RAW tests also pass when pointed at the sample set
(`RAW_SAMPLES=<dir> cargo test --release raw -- --ignored --nocapture`).
- **Test set:** 8 CC0 files from raw.pixls.us, covering seven manufacturers: Canon CR2, Fujifilm
  RAF, Nikon NEF, Olympus ORF, Panasonic RW2, Pentax PEF and DNG, Sony ARW. Each decodes at
  1800 px in 0.2–0.5 s. The first decode in a process takes about 4.6 s while Core Image warms
  up.
- **Colour:** each file was developed at default settings with its As shot white balance,
  through the same `develop` path export uses. It was compared with the camera's embedded JPEG
  (the maker's in-camera rendering) as CIEDE2000 at 120 px, so the test compares colour, not
  framing. **Stated bound: median ΔE00 ≤ 3.** All seven standard renderings pass:

  | File | As shot | Median ΔE00 | p90 |
  | --- | --- | --- | --- |
  | canon.cr2 | 3693 K, +15.6 | 2.16 | 3.53 |
  | nikon.nef | 8475 K, +20.8 | 1.35 | 4.63 |
  | olympus.orf | 4880 K, +12.1 | 1.76 | 2.95 |
  | panasonic.rw2 | 5291 K, +12.5 | 1.38 | 4.54 |
  | pentax.dng | 5065 K, +6.1 | 1.13 | 1.85 |
  | pentax.pef | 5065 K, +6.1 | 1.12 | 1.83 |
  | sony.arw | 4490 K, +7.7 | 2.85 | 4.46 |
  | fujifilm.raf | 6195 K, +26.4 | 7.67 (stylised, bound 10) | 15.73 |

  The Fujifilm file was shot with the camera's Color setting turned down (EXIF
  `Fujifilm.Color` 0x180), so its JPEG is deliberately desaturated. A neutral conversion isn't
  meant to match it, so the test lists it as stylised, with the reason.
- **In the app:** the 8 RAWs were imported (Add) into a test catalog, and each had its As shot
  stored. With panasonic.rw2 open in Develop:
  - Temp/Tint read **5290 K / +13**.
  - The White balance menu lists As shot, Daylight, Cloudy, Shade, Tungsten, Fluorescent,
    Flash and Custom.
  - Tungsten sets 2850 K / 0 and turns the daylight scene blue. Daylight sets 5500 K / +10.
  - Edits and the white balance survive a restart.

What was built:
- **Decoder: Apple Core Image `CIRAWFilter`** (`imaging/raw.rs`, via `objc2-core-image`).
  - It demosaics, applies the camera matrix, and reports the camera neutral as Kelvin/tint.
  - Output is linear-light float in extended linear sRGB, so highlights above 1.0 survive into
    the pipeline.
  - **Licence:** it's a system framework, so it carries no distribution obligations, unlike
    `rawler` (LGPL-2.1, which Laika used). The trade-off is macOS only, with Apple's camera
    support list and Apple's colour rendering.
- **Linear working space:** `SourceImage` carries the linear buffer when there is one.
  - White balance and exposure apply in linear light before the tone stages.
  - JPEG/HEIC still decode through ImageIO and use the sRGB LUT.
  - Previews and thumbnails (≤ 600 px) use ImageIO's fast path.
- **Real Kelvin/tint** (`imaging/color.rs`):
  - Planckian locus from Kang et al. (2002).
  - Tint is a Δuv shift off the locus.
  - Bradford adaptation from the chosen white to the camera's As shot white, with luminance
    preserved.
  - The Temp slider is linear in mireds (Lightroom's feel): 2 mired per step, 2000–50000 K.
- **Absolute presets:** `WHITE_BALANCE` is now absolute (e.g. Tungsten 2850 K / 0). RAW photos
  get the full preset list. Rendered files get As shot and Custom only, as in Lightroom.
- **Catalog:** schema 3 adds `as_shot_kelvin` and `as_shot_tint`.
  - Import probes the RAW for it.
  - Photos imported earlier record it the first time Develop decodes them.
  - Temp reads "#### K" whenever As shot is known; otherwise it falls back to the old signed
    offset.

Not done, and why:
- **Camera profiles** (Adobe Color/Standard/Landscape-style looks, DCP/ICC selection): Core
  Image renders with Apple's single camera rendering. A profile browser belongs with L18
  (Profiles and presets), on top of the linear pipeline built here.
- **Not verified:**
  - CR3 and RAF X-Trans beyond this one file. Apple lists CR3, but no CR3 sample was tested.
  - Comparison against the makers' desktop converters (DPP, NX Studio and so on). The
    reference here is the in-camera rendering embedded in each file.
- **Other platforms:** there is no RAW decoding outside macOS yet.
- **A real Apple decode failure:** a Panasonic G9 high-resolution *secondary* RW2 (raw.pixls.us
  P1000476) decodes to garbage through Core Image. It was replaced with a normal G9 file and
  is kept outside the test set. Laika has no way to detect this; it shows whatever Core
  Image returns.
- **Found while testing, fixed in mkit:** clicking an item in an open `Select` also clicked the
  slider underneath it, which added a stray Contrast −33 to history. See K11.

- **Problem:** Only JPEG and PNG decode. Lightroom users shoot RAW.
- **Deliver:** RAW decode for the major formats (Canon CR2/CR3, Nikon NEF, Sony ARW, Fujifilm
  RAF, DNG). Include demosaic, camera white balance as "As shot", and a camera-matrix
  transform into a linear working space. Pick the decoder deliberately and record the licence
  implications. Laika used `rawler`, which is LGPL-2.1, and its backlog flagged static linking
  as a distribution issue. Move the pipeline's white balance to real Kelvin/tint from the
  camera's neutral instead of today's relative ±100 offset.
- **Done when:** A test set of RAW files from five manufacturers imports, shows correct "As
  shot" white balance, and exports with colour within a stated ΔE of the camera maker's
  converter. The Temp readout shows the real colour temperature.
- **mkit:** none.
- **Touchpoints:** `imaging/` (new decode module), `imaging/develop.rs` (WB stage),
  `catalog.rs` (`WHITE_BALANCE` presets become absolute).

### [x] L05 — Read and write metadata (EXIF, IPTC, XMP sidecars)

**Result: done 2026-10-01 (macOS).** `cargo test` passes (63 tests, including 6 for `metadata`,
4 for `imaging::xmp` and 1 for `imaging::tiff_xmp`). Three more ignored tests pass when run:
writing into a real Pentax DNG, reading an IPTC-only JPEG (made with exiftool), and the RAW
tests.

**Lightroom Classic, both directions.** I used a throwaway Lightroom catalog in the scratch
folder, with your approval. Lightroom was then switched back to your own catalog and quit.
The test folder held canon.cr2, nikon.nef, pentax.dng, and a JPEG carrying only IPTC title,
caption and keywords.
- **Laika → Lightroom:**
  - Laika imported the folder (Add). The JPEG's IPTC title, caption and keywords came
    in.
  - In Laika:
    - canon.cr2: ★3, keyword "harbour", Exposure +1.00, saved with ⌘S to `canon.xmp`.
    - pentax.dng: ★4 and a title, written into the DNG by auto-write.
    - The JPEG: ★5, embedded by ⌘S.
  - Lightroom then imported the folder. It showed all three ratings, the keyword, and
    Exposure +1.00 with WB As Shot.
- **Lightroom → Laika:**
  - In Lightroom: canon set to ★5 and WB Tungsten, nikon to ★2 plus a keyword, then Save
    Metadata to Files.
  - On reopening, Laika flagged canon and nikon as changed in another app. It
    correctly left pentax alone: Lightroom had rewritten the DNG without changing any shared
    field.
  - Read from file brought in ★5, Tungsten (2850 K / 0) and the keywords. For develop
    settings this is one undoable "Read metadata" history step.
- **Unknown fields survive:**
  - Laika then changed Contrast to +20 in Lightroom's own canon.xmp (184 properties).
    Compared with exiftool, all 184 survived. The only differences were Contrast and the XMP
    toolkit name.
  - Lightroom's Read Metadata from Files then showed Contrast +20 with Tungsten and
    Exposure intact.
- **Bugs this run found, all fixed:**
  - Overwriting Lightroom's `crs:ProcessVersion` 15.4 with 11.0.
  - Apple's XMP toolkit dropping empty properties (`crd:LookName=""`); they're now restored on
    write.
  - Treating Lightroom's re-sorted keywords as a change (keywords are an unordered bag).
  - Sidecars for PNG, where Lightroom embeds.

What was built:
- **`imaging/xmp.rs`:** XMP through Apple's `CGImageMetadata`.
  - Parse, serialize, and get/set simple values, bags and language alternatives.
  - Lossless metadata merge into JPEG and PNG via `CGImageDestinationCopyImageSource`; pixels
    are tested byte-identical.
- **`imaging/tiff_xmp.rs`:** ImageIO can't write DNG, so this replaces a TIFF/DNG's XMP
  packet (tag 700) itself.
  - Rewrites in place with padding when the packet fits. Otherwise it appends the packet and a
    new IFD0, and no existing byte moves.
  - Works on a cloned temp file that's renamed over the original.
- **`metadata.rs`:**
  - **Fields:** the shared ones are rating, keywords (kept consistent with Lightroom's
    `lr:hierarchicalSubject`), title, caption, and develop settings under Camera Raw names.
  - **White balance:** RAW uses `crs:WhiteBalance`/`Temperature`/`Tint`, and presets are
    written by Lightroom's names. JPEG uses `crs:IncrementalTemperature`/`Tint`.
  - **Where:** Lightroom's choices. Sidecars for RAW and HEIC; embedded for JPEG, PNG, TIFF
    and DNG.
  - **Writing:** every write is read back and compared before it counts.
  - **Change detection:** a cheap stamp (size and mtime) of the file holding the XMP.
- **Sync (`xmp_sync.rs`):**
  - ⌘S Save Metadata to File, and ⌘⌥R Read Metadata from File.
  - The catalog setting "Automatically write changes into XMP" (off by default, as in
    Lightroom), with "Save to files" to catch up.
  - Writes run after each catalog save.
  - Change checks run at catalog open, on window activation and on selection.
  - A photo another app changed gets a grid badge and Read/Overwrite actions. With auto-write
    on, such a file is never overwritten silently.
  - Apple Photos originals and samples are never written.
- **Catalog:** schema 4 adds `xmp_digest` and `xmp_stamp`.
- **Import:**
  - Reads XMP and IPTC (or the sidecar). The file's rating, keywords, title, caption and
    settings come in, with the import's keywords and preset on top.
  - Copies sidecars with RAW files, and removes them on rollback and after a move.
- **EXIF:** camera make and model (company suffixes trimmed) and GPS are read. They're shown
  as Camera and Location in the Metadata panel. Capture-time sorting already used EXIF
  `DateTimeOriginal` (L03).

Not done, and why:
- **Bridge:** not installed here, so not tested. It reads XMP and sidecars through the same
  Camera Raw conventions Lightroom uses.
- **Colour labels:** added in L07, which reads and writes `xmp:Label`. The reject flag stays in
  the catalog, as in Lightroom.
- **Edit Capture Time:** `date-time-field` isn't used yet. Capture time is read-only.
- **Full metadata inspector:** the panel shows the main fields, not every EXIF/IPTC field
  (`property-inspector`).
- **Selection:** when L05 landed, Save and Read acted on one photo. Since L06 they act on the
  whole selection in the Library.
- **Develop settings in XMP:** only the sliders Laika has are written. Lightroom's other
  settings in a file are kept but not applied.
- **Other platforms:** XMP reading and writing is macOS-only, like decoding.

- **Problem:** Camera details for the samples are placeholders, and imported files show only
  their dimensions. Edits and metadata never leave the catalog.
- **Deliver:** Read EXIF (capture time, camera, lens, exposure, ISO, focal length, GPS,
  orientation) and IPTC on import, and apply orientation. Write XMP sidecars, or embed XMP in
  DNG/JPEG, for ratings, labels, keywords, title, caption and develop settings, with
  Lightroom's "Automatically write changes into XMP" as a preference. Also offer Read Metadata
  from Files and Save Metadata to Files commands, and detect external changes.
- **Done when:** Capture time sorting uses real EXIF time. Ratings and keywords written by
  Laika appear in Lightroom and Bridge, and the reverse. Unknown XMP fields survive a
  round trip.
- **mkit:** `property-inspector` (full metadata panel), `date-time-field` (edit capture time).
- **Touchpoints:** `catalog.rs` (`Exif`, `captured`), `library.rs` (Metadata section).

### [x] L06 — Multi-select and batch actions

**Result: done 2026-10-02.** `cargo test` passes (67 tests, including 3 for `selection` and 1
for batch export). The in-app run used a catalog of 60 generated JPEGs, plus the sample shoot
for collections.
- **Rate 40:** click, then ⇧-click the 40th photo: "40 selected". Pressing `3` rated all 40
  (the catalog held 40 at ★3 and 20 unrated).
- **Relative quick develop:** 40 photos were at +1.00 EV and 20 at 0. With all 60 selected,
  one +⅓ EV step left them at +1.33 and +0.33.
- **Export 40:** ⌘D then ⇧→ 39 times gave 40 selected. ⌘⇧E asked for a folder ("Export 40
  photos") and wrote 40 JPEGs named after the originals.
- **Also checked:**
  - ⌘-click removes one photo (39 selected), and a keyword typed then went onto exactly
    those 39.
  - B put all 60 in the quick collection.
  - In Develop, `5` rated only the active photo while the filmstrip showed 60 selected.
  - The + on a collection row added the selection ("Added 15 to Portfolio; 5 already there").
  - Backspace removed the selected photo from the collection on show.

What was built:
- **`selection.rs`:** the selection model, with Lightroom's grid rules.
  - A plain click selects one photo. Inside a multi-selection it only changes the active
    photo.
  - ⌘-click adds or removes; ⇧-click selects the run from the active photo.
  - The active ("most selected") photo has the bright frame, and the others a quieter one.
- **Where it works:** grid, gallery, timeline and the Develop filmstrip. ⌘A selects
  everything shown, ⌘D goes back to the active photo, and ⇧←/⇧→ grow the selection. Changing
  the filter, search or source drops photos no longer shown.
- **What applies to the selection** (in the Library; in Develop only the active photo
  changes, as in Lightroom without Auto Sync):
  - ratings, pick/unpick, and the quick collection (B)
  - keywords: what's added or removed in the field is added to or removed from each photo
  - quick develop steps (relative to each photo), presets, Reset, and Paste settings
  - Save and Read Metadata (⌘S, ⌘⌥R)
  - a toast says how many photos an action touched
- **Collections:** a + on collection rows (on hover) adds the selection. Backspace removes it
  from the collection on show. Creating collections is still L33.
- **Export:** several selected photos export into a folder you choose, from either module.
  Names follow the originals and never overwrite an existing file.
- **Fixed on the way:**
  - A ⌘- or ⇧-click right after another click counted as a double-click and opened Develop.
  - Grid rows sized cells to their content instead of filling the width evenly.

Not done, and why:
- **⌘D keeps one photo.** Lightroom deselects everything; Laika's panels always describe
  a photo, so the active one stays selected.
- **Title and caption** edits apply to the active photo only. Lightroom applies them to the
  selection after a confirmation; that belongs with the metadata panel work.
- **Auto tone and Previous** stay per photo. Syncing settings across a selection, and Auto
  Sync in Develop, are L11.
- **Colour labels** come with L07.
- **Keyword field** shows the active photo's keywords, not the union with "some photos"
  markers.
- **⇧-arrow only grows** the selection; it doesn't shrink it when you reverse direction.
- **No `key-hint` menus:** there's no menu bar yet.
- **Batch export** has no cancel or progress bar, only start and finish toasts (L12, since
  done).

- **Problem:** Exactly one photo can be selected. Every Lightroom batch workflow (rate,
  keyword, sync, export, add to collection) starts with a multi-selection.
- **Deliver:** Click, ⌘-click and ⇧-click selection in the grid and filmstrip, with ⌘A, ⌘D
  (deselect) and a distinct "most selected" photo. Ratings, flags, labels, keywords, collection
  membership, presets, quick develop and export apply to the whole selection. The count
  labels already say "1 selected"; make them true.
- **Done when:** Selecting 40 photos and pressing `3` rates all 40. Quick develop +⅓ EV applies
  relative to each photo's own exposure. Export writes 40 files.
- **mkit:** none (selection is app state); `key-hint` in menus.
- **Touchpoints:** `app.rs` (`selected` becomes a selection set), `library.rs` (`grid_cell`),
  `develop.rs` (filmstrip).

### [x] L07 — Reject flag, colour labels and full culling shortcuts

**Result: done 2026-10-02.** `cargo test` passes (71 tests, including the new ones for labels,
removal, schema 5 and the confirmation's wording). An ignored test that moves a file and its
sidecar to the Trash also passes. The in-app run used a fresh catalog of 60 JPEG copies.
- **Keyboard cull:** X, P, 6, 8, 9 and a rating, stepping with →, set the flag, label and
  rating on five photos. Rejected photos were dimmed with a crossed flag, and labels showed as
  coloured dots.
- **Caps Lock auto-advance:** with Caps Lock on, `2`, `2`, `X` landed on three successive photos
  and the selection moved to the fourth. (Caps Lock was set from a script, since the testing
  tool can't press it.)
- **Filter and remove in one command:**
  - The Rejected filter showed the 3 rejected photos.
  - ⌘⌫ asked "Remove 3 rejected photos from the catalog? Move to Trash also puts their files,
    and any XMP sidecars, in the Trash."
  - Move to Trash left 57 photos in the catalog and 57 files in the folder, with the 3 files
    in the Trash.
- **Labels in files:** ⌘S wrote `xmp:Label` "Red" into a JPEG (read back with exiftool).
  Renaming Red to "Select" in the Catalogs dialog renamed the label on the photo that had it.

What was built:
- **Flag:** `Photo::flag` is Unflagged, Picked or Rejected. P picks, X rejects, U unflags, and
  the Develop toolbar has Pick and Reject buttons. Rejected photos are dimmed in the grid,
  gallery, timeline and filmstrip. The filter bar gains Rejected.
- **Labels:** five colours, set with 6–9 (red, yellow, green, blue; again to clear) or the
  swatches in the Library's Metadata panel and the Develop toolbar.
  - A label is stored as its name, as in XMP and Lightroom. Its colour is that name's position
    in the catalog's five names, which are editable in the Catalogs dialog.
  - A label from another app's set is kept, without a colour.
  - Searching for a label's name finds its photos.
- **Whole selection:** flags and labels apply to every selected photo in the Library (L06).
- **Auto-advance:** with Caps Lock on, a rating, flag or label key moves to the next photo.
- **Delete Rejected Photos (⌘⌫):** covers the rejected photos in the current source.
  - The confirmation names how many photos go, and how many files would be trashed.
  - "Remove from catalog" leaves files alone.
  - "Move to Trash" uses the system Trash (so Finder's Put Back works) and takes sidecars too.
  - Apple Photos originals are only ever removed from the catalog, and the dialog says so.
  - A photo whose file can't be trashed stays in the catalog.
- **Catalog:** schema 5 adds `rejected` and `label`. Label names are catalog metadata.

Not done, and why:
- **mkit K8:** the label swatch is still drawn in the app (`ui::label_dot`). It should become
  an mkit component, spec first.
- **Purple has no key**, as in Lightroom.
- **Flags aren't written to XMP.** Lightroom keeps flags in its catalog too.
- **No undo** for a removal. "Remove from catalog" loses that photo's edits and history;
  trashed files can be put back from the Trash but must be re-imported.
- **Shift-key advance** (⇧P and so on) isn't bound; Caps Lock is the only auto-advance.
- **Label filter:** there is no label button in the filter bar; search by the label's name.
- **Apple Photos dialog path:** the wording for Apple Photos originals is unit-tested, not run
  in the app.

- **Problem:** Only "picked" exists. Lightroom culling relies on Pick (P), Reject (X), Unflag
  (U), colour labels (6–9), and auto-advance.
- **Deliver:** A three-state flag, five colour labels with editable names, a dimmed treatment
  for rejected photos in the grid, Delete Rejected Photos (with a confirmation that offers
  Remove or Trash), and Caps Lock auto-advance after a rating or flag.
- **Done when:** A shoot can be culled entirely from the keyboard. Rejected photos can be
  filtered and removed in one command, and the confirmation names how many will be removed.
- **mkit:** **K8** colour-label swatches; `dialog` for the delete confirmation.
- **Touchpoints:** `catalog.rs` (`picked` becomes a flag enum), `app.rs` (actions,
  `key_bindings`), `library.rs` (grid badges, filter).

### [x] L08 — Library loupe, compare and survey views

**Result: done 2026-10-02.** `cargo test` passes (74 tests, including 3 for the shared zoom
maths in `review`). In mkit, the 11 `viewport` tests pass, including the new one. The in-app
run used the 20-photo sample shoot.
- **Burst, keyboard only:**
  - Ten photos were selected in the grid, and N showed them in Survey.
  - `/` dropped the active photo each time, and ←/→ moved along, down to two.
  - C opened the two in Compare. Tab moved to the candidate and P picked it.
- **Zoom in sync:**
  - In Compare, Z zoomed both panes to the same part of their photos.
  - A drag in one pane panned both; Z returned both to Fit.
  - The maths is unit-tested for panes and photos of different shapes.
- **Compare keys:** → changed the candidate, ↑ made it the select (the next photo became the
  candidate), and a rating went only to the pane with the keyboard.
- **Loupe:** E showed the photo large, with the info overlay from I.
- **Lights and preview:** L dimmed, then hid, the panels. F showed the photo alone on black
  in a full-screen window, → moved to the next photo, and F restored the window.
- **Escape:** it returned from the Loupe to the grid.

What was built:
- **`review.rs`:** the Loupe, Compare and Survey views.
  - Panes are mkit `Viewport`s with the toolbar hidden.
  - Previews are developed at 1800 px in the background (2 at a time, 12 kept). The thumbnail
    stands in until one arrives.
- **Shared zoom:** a zoom is stored as "how much closer than Fit" plus the point of the photo
  at the pane's centre. Each pane turns that into its own transform, so two photos of
  different sizes and shapes stay on the same spot.
- **Compare:** Select and Candidate, with Swap and Make select (buttons, and ↓/↑). The pair is
  the selection, and the pane with the keyboard holds the active photo.
- **Survey:** tiles the selection. A tile's × (on hover) or `/` drops it out.
- **Elsewhere:**
  - View buttons in the Library toolbar. E, Enter and a double-click now open the Loupe; D
    opens Develop.
  - In these views a rating, flag or label goes to the active photo only.
  - F is the preview. The window's own full screen moved to ⌃⌘F.
- **mkit:** `Viewport::show_toolbar(false)`, with its spec updated and a test. It's
  uncommitted in the mkit repo and needs maintainer review as public API.

Problems found while testing, and what was done:
- **Focus after a drag:** a `Viewport` keeps the keyboard after it's pressed, so its own arrow
  keys (pan) replaced the app's. The review views now hand the keyboard straight back.
- **Testing tool keys:** the tool can't deliver `/` or Escape to the app, so those two were
  sent through System Events. Both work.
- **One odd frame:** one screenshot showed the Loupe photo off-centre right after first
  opening it. It didn't reproduce in three more tries, so it's unexplained.

Not done, and why:
- **True 1:1:** the close-up is of the 1800 px preview, at least twice Fit. Real pixel-level
  zoom is L09.
- **Lights Out in Develop:** L only dims the Library's panels.
- **No filmstrip** in the Library views.
- **Compare isn't restored** at launch (it opens as the grid); Loupe and Survey are.
- **K6:** the view switcher uses `IconButton` variants. mkit still has no icon toggle button.
- **Escape from the full-screen preview:** it runs the same handler as the Loupe case but
  wasn't separately pressed in the app. F and → were.

**Progress 2026-10-01:** two other Library views shipped. **Gallery** (⇧G) is chromeless,
edge-to-edge and justified. **Timeline** (T) groups by day and has a year/month scrubber on the
right. Both are virtualized and keyboard-navigable. Loupe, Compare and Survey are still open.

- **Problem:** The Library has only the grid. Culling needs a large single view (E), side-by-side
  Compare (C) with linked zoom, and Survey (N) for picking from a burst.
- **Deliver:** Library loupe with an info overlay (I) cycling through file name, capture time
  and exposure. Compare view with select and candidate photos, swap, make select, and linked
  zoom and pan. Survey view that tiles the selection and lets you drop photos out of it. Also
  Lights Out (L) and full-screen preview (F).
- **Done when:** Choosing the best of a 10-frame burst can be done in Survey and Compare with
  only the keyboard, and zoom stays in sync between the two Compare panes.
- **mkit:** `viewport` ×2 with shared transform (**K5**); **K6** icon toggle buttons for the view
  switcher.
- **Touchpoints:** `app.rs` (`Module` gains Library sub-views), `library.rs`.

### [x] L09 — Full-resolution zoom

**Result: done 2026-10-02, on the CPU, ahead of L28.**
- **Tests:** `cargo test` passes (77 tests). New ones: tile development against a
  whole-image develop, which agrees within 1/255 with texture, clarity, vignette, exposure
  and shadows on; and the choice of tiles and levels for a view.
- **Test files:** a 45.4 MP Nikon D850 NEF (8256×5504, CC0 from raw.pixls.us) and a
  full-size JPEG made from it.
- **Logging:** `LAIKA_TRACE_TILES=1` logs each tile's render time and how long after
  it was asked for it arrived.

| Check | NEF | JPEG |
| --- | --- | --- |
| First tile on screen after pressing 1:1 | 41 ms (fresh launch) | 15 ms |
| Each later tile | 24–55 ms | 11–17 ms |
| Whole 1:1 view (16 tiles, 2 workers) | 248 ms | 106 ms |

- **1:1 is one image pixel per device pixel:**
  - The zoom scale is (original width ÷ preview width) ÷ display scale factor.
  - The readout now says "1:1 · 100%" and "Fit · 21%" as Lightroom would.
  - At 1:1 the screenshot shows individual leaves from the original; at 3:1 the pixels are
    enlarged.
- **Edits:** Auto tone re-rendered the visible tiles with the new settings within 56–84 ms.
- **Seams fixed:** the first build showed thin lines between tiles at 3:1, from soft texture
  edges. Tiles now carry one texel past their right and bottom edges, are painted in reading
  order, and snap to device pixels. Screenshots at 3:1 show no lines.

How it works:
- **`imaging/tiles.rs`:** renders any region of the original through Core Image. A RAW is
  demosaiced only around the region; a JPEG or HEIC is decoded lazily.
  - Levels are full size, half, quarter and so on; RAW uses `CIRAWFilter`'s own scaling.
  - Each worker thread keeps the photo open.
- **`develop_region`:** the preview pipeline, split so the per-pixel work is shared. A tile
  computes its texture blur over a small margin and samples clarity's wide blur from the
  preview, since it's low-frequency. The vignette uses the tile's place in the whole frame.
- **`zoom.rs`:**
  - Two dedicated tile threads keep the original open.
  - The original is opened, with a tile-sized warm-up render, as soon as a photo shows in
    Develop. The first render of a size is otherwise 140–290 ms.
  - Tiles are requested for what's on screen, nearest the centre first, at the level that
    gives about one image pixel per device pixel.
  - They're painted over the scaled-up preview, coarser levels first. A change of photo or
    settings starts a new generation. 240 tiles are kept.
- **Zoom controls:**
  - A click on the loupe toggles Fit and the last ratio at the click point, and Z/space do
    the same at the centre.
  - Clicking or dragging in the Navigator moves the view there, zooming in from Fit.
  - The Navigator's zoom options are now accessible buttons.
  - The loupe hides mkit's zoom strip, whose "100%" meant preview pixels.

Not verified in the app, and why:
- **Mouse and keyboard input:** a pan at 1:1, click-to-zoom, Navigator clicks and Z couldn't
  be run. The test ran with background control only (accessibility presses work; drags and
  raw keys don't reach GPUI), and full-screen control wasn't approved.
- **Panning at display refresh:** not measured. Each frame paints at most a few dozen tile
  images and recomputes the visible tile list. The queue is rebuilt only when that list
  changes.

Not done:
- **Library views:** the Library's Loupe and Compare still zoom into the 1800 px preview.
- **Samples and missing files:** the sample shoot and offline files have no original to tile.
- **L28:** a GPU pipeline would make both edits and tiles faster. The CPU path meets this
  item's targets on an M-series Mac.
- **Tile edges:** tiles at the image's edge get black beyond it rather than repeated pixels.
  It could only show as a darker rim from texture at the frame edge.

- **Problem:** The loupe always shows the 1800 px preview, so 1:1 and 3:1 enlarge a downscaled
  image. Checking focus is impossible.
- **Deliver:** Render the visible region at the requested zoom from the full-resolution source,
  using tiles, while showing the preview scaled up until the tiles arrive. Navigator shows and
  sets the visible region. Clicking toggles between Fit and the last zoom ratio at the click
  point, as Lightroom's space/Z do.
- **Done when:** At 1:1 one image pixel maps to one device pixel. Panning a 45 MP file at 1:1
  stays at display refresh with tiles appearing within 150 ms.
- **mkit:** `viewport` (**K5**: initial Fit, optional chrome, overlay hook).
- **Touchpoints:** `app.rs` (`Loupe`, `DEVELOP_EDGE`), `imaging/` (tiled renderer); depends on
  L28.

### [x] L10 — Crop, straighten and aspect ratios

**Result: done 2026-10-03.** `cargo test` passes (88 tests). New tests cover:
- geometry: an upright crop cuts exactly; a straightened crop stays off the empty corners and
  is as large as fits; aspect and swap; the vignette's frame; turning there and back
- Auto straighten on synthetic horizons tilted −4° to +2.5°, with soft and 2-pixel edges
- locked and free drags; a drag onto an empty corner stopping at the photo
- persistence: a crop in the catalog and in a history state
- history revert
- export at the cropped size
- a turned crop round-tripping through XMP
- the photo's aspect after a crop
- full-resolution tiles moving with an upright crop

Checked in the app (accessibility presses only; full-screen control wasn't approved):
- **Opening the tool:** the overlay (rule of thirds, eight handles, dimmed outside) and the
  Crop & Straighten panel appeared.
- **Auto straighten:** on a copy of the D850 JPEG turned 3° with `sips`, it read −3.0° (−2.97
  stored), leaving the field level. It shrank the crop off the turned corners and recorded
  "Straighten −3.0°" in history.
- **On the D850 itself:** Auto said "No clear horizon or upright lines". Its edge is a ragged
  tree line, so declining was right.
- **Done:** the loupe and the filmstrip thumbnail showed the cropped, level photo, and the crop
  was in the catalog and survived a relaunch.
- **Esc cancels:** Reset cleared the crop, and Escape put the straightened crop back exactly.

Two bugs found and fixed:
- **Crash (from L09):** when a photo of another shape loaded in Develop, the loupe's new
  `Viewport` was asked for its focus handle before its first render. It's fixed by clearing
  the loupe's bounds whenever the viewport is replaced.
- **Stale readout:** after the view changed size, the zoom readout stayed wrong ("Fit · 116%"
  for 59%). The repaint the loupe asked for while painting was being dropped; it now asks for
  one after the frame. The Library's review panes had the same issue.

What was built:
- **`imaging/geometry.rs`:** the crop is an upright rectangle on the straightened canvas, as
  fractions of its size, plus an angle (clockwise).
  - It's applied after the tone and colour stages (bilinear sampling), so editing stays fast
    and the detail maps stay on the uncropped source.
  - The post-crop vignette is measured on the crop.
  - `fit` keeps a crop off the empty corners a turn leaves, and `largest` gives the biggest
    crop of an aspect at an angle.
  - Auto straighten: Sobel gradients on a lightly blurred preview, only strong edges voting,
    the near-level or near-plumb direction found to 0.1° within ±15°. It declines when no
    direction stands out.
- **`crop.rs`, the tool (R, or the Crop icon):**
  - While it's open, the loupe shows the whole straightened photo with the overlay.
  - Dragging edges or corners resizes and dragging inside moves; a drag stops at the photo's
    edge.
  - ⌘-drag along a horizon straightens; O cycles thirds, grid, diagonals, golden ratio and
    none; X turns the aspect on its side.
  - Aspect presets (Free, Original, 1×1, 4×5, 5×7, 2×3, 16×9, Custom with a ratio), and a
    lock.
  - Angle slider with a readout, Auto, Reset and Done. Enter or R keeps the crop; Esc puts
    back what it was.
  - Turning a crop that filled the frame keeps it filling the frame.
- **Everywhere a photo is shown:** thumbnails, export, the Library's Loupe, Compare and
  Survey, and the gallery's aspect ratios.
- **Full-resolution zoom** (L09) follows an upright crop; a straightened crop zooms into the
  preview.
- **XMP:** written as Camera Raw's `HasCrop`, `CropLeft`/`Top`/`Right`/`Bottom` and
  `CropAngle`, converted using the original's shape, and read back the same way.

Not verified, and why:
- **Mouse and keyboard:** dragging handles, ⌘-drag straightening, the aspect menu, the lock,
  and the O and X keys couldn't be driven. Without full-screen control, System Events
  delivered Escape to the app but not letter keys. The drag maths is unit-tested.
- **Lightroom with a turned crop:** the crop is written in Lightroom's terms, but the sign of
  `CropAngle` and its rectangle convention for turned crops weren't checked against Lightroom
  (an upright crop matches by construction).
- **Vignette while cropping:** the editing view measures it on the whole canvas, not the
  crop.

- **Problem:** The Crop tool is disabled. Every edit session uses it.
- **Deliver:** A crop overlay with handles, rule-of-thirds and other guides (O cycles them),
  aspect presets and a custom ratio, a lock toggle, X to swap orientation, a straighten tool
  and angle slider, and Auto straighten from detected horizon lines. Make post-crop vignette
  follow the crop.
- **Done when:** Crop settings persist, survive history revert, apply on export, and show in
  thumbnails. Straighten auto-crops to keep the frame free of empty corners.
- **mkit:** `viewport` overlay (**K5**), `select` (aspect), `precision-slider` (angle), **K6**
  (lock toggle).
- **Touchpoints:** `develop.rs` (tool strip), `imaging/develop.rs` (geometry stage).

### [x] L11 — Sync settings, auto sync and Previous

**Result: done 2026-10-03.** `cargo test` passes (92 tests). New ones:
- syncing only white balance to 19 photos leaves every other setting alone
- white balance between RAW files arrives as the same Kelvin and tint, and As Shot stays As
  Shot
- changed groups are detected
- total exposures match across shutter, aperture and ISO

Checked in the app (full-screen control approved):
- **White balance only, to 30:** in a catalog of 60 JPEGs with mixed exposures, one photo got
  Temp +91 / Tint −46. With 30 selected and it active, Sync settings… → Check none → White
  balance → Synchronize said "Synchronized 29 photos".
  - All 30 then had +91/−46, and their exposures stayed their own (28 at +1.33, 2 at +0.33).
  - The other 30 photos were untouched.
- **Auto Sync:** in Develop, ⌘-clicking Sync… turned it on ("Auto Sync on"). Dragging Exposure
  to −4.75 darkened the whole filmstrip, and all 30 selected photos were saved at −4.75.
- **Match Total Exposures** (⌥⇧⌘M): on four sample photos (1/125 ƒ/8 ISO 100 at +0.35 as the
  reference; 1/250 ƒ/5.6; 1/60 ƒ/11; 1/500 ƒ/4 ISO 400), it set +0.32, +0.21 and −1.65, the
  values worked out by hand.
- **Copy dialog** (⌘⇧C): showed the groups with Check all / Check none, Cancel and Copy.

A false alarm along the way: reading the catalog with plain `sqlite3` while the app ran
deleted SQLite's live WAL, because Claude's shell and the app don't share file locks. The
app's writes then only landed at quit. Reading with `sqlite3 -readonly` avoids it. Normal
apps share locks, so users aren't affected.

What was built (`sync_settings.rs`):
- **Groups:** White balance, Basic tone, Presence, Treatment, Post-crop vignette, and Crop and
  straighten. Tone curve, HSL and the rest join as those panels arrive.
- **Copy Settings** (⌘⇧C, "Copy settings…") asks which groups to copy, and **Paste** (⌘⇧V)
  applies only those.
- **Sync Settings** (⌘⇧S; in Develop the Previous button becomes "Sync…" with several selected;
  in the Library, Quick develop gets a "Sync settings…" button) copies the chosen groups from
  the active photo to the rest of the selection.
- **Remembered:** the choice of groups is remembered per catalog.
- **White balance** goes as absolute Kelvin and tint between RAW files, since Temp and Tint are
  offsets from each photo's own camera white. As Shot stays As Shot, and JPEGs take the
  relative offsets, as in Lightroom.
- **Crop** is refitted to each photo's shape.
- **Auto Sync** (⌘-click Sync…, or ⌥⌘⇧A): once per frame, whatever changed on the active photo
  since last time is copied to the rest of the selection. That covers sliders, the white
  balance menu, presets, the crop tool and undo alike.
- **Paste from Previous** (⌥⌘V) is bound to the existing Previous.
- **Match Total Exposures** (⌥⇧⌘M) uses the recorded shutter, aperture and ISO. Photos without
  them are left alone, and the notice says how many.

Not done:
- **Auto Sync history:** each synced photo gets an "Auto Sync" history step, coalesced per
  photo. Lightroom records the setting's own name.
- **Switch:** Auto Sync is a button state, not an mkit `switch`; the feature is enabled in
  Cargo.toml for a later panel.
- **Library undo:** a sync in the Library can only be undone per photo through its history.

- **Problem:** Copy/paste moves every setting; Lightroom lets you pick which ones, and syncs a
  whole selection.
- **Deliver:** A Copy Settings / Sync Settings dialog with grouped checkboxes (White balance,
  Basic tone, Presence, Tone curve, HSL and so on), Check All and Check None, and remembered
  choices. Add Auto Sync mode, where edits apply to all selected photos as you drag, Paste from
  Previous (⌥⌘V), and Match Total Exposures.
- **Done when:** Syncing only White balance to 30 photos leaves their tone untouched. With
  Auto Sync on, dragging Exposure moves every selected photo.
- **mkit:** `dialog`, `checkbox`, `form-layout`, `switch`.
- **Touchpoints:** `app.rs` (`copy_settings`, `paste_settings`, `apply_previous`),
  `imaging/develop.rs` (setting groups).

### [x] L12 — Export dialog and presets

**Result: done 2026-10-03.** `cargo test` passes (102 tests, plus an exiftool check run with
`--ignored`). New ones:
- naming templates
- name planning with new name / overwrite / skip
- presets and settings round-trip through JSON
- a Web 2048 run with cancel, and crops at their size
- resize modes, sharpening, colour conversion and watermark placement
- sRGB / P3 / Adobe RGB profiles, 16-bit TIFF, GPS and serial stripping
- text watermarks and the JPEG size limit

What was built:
- **Pipeline:** `export.rs` develops each photo at full size in 16 bits (`develop16`), then
  resizes (Lanczos), sharpens, watermarks, converts to the output space and encodes through
  ImageIO (`imaging/encode.rs`).
  - ImageIO embeds the ICC profile. It leaves sRGB JPEGs untagged, so Laika adds the
    profile itself.
  - Metadata comes from the original, filtered by scope: all, all except camera info, or
    copyright only. Location and person-info stripping are separate options. Catalog title,
    caption, keywords and rating are written as IPTC.
- **Background run:** two or three photos at a time. Each file is written under a hidden name
  and renamed into place, so Cancel never leaves a partial file.
- **Dialog (⌘⇧E):** presets in a `tree` on the left: five built in (Web 2048, Email,
  Full-size JPEG, Print TIFF 16-bit, Originals) plus user presets, with Add / Update / Remove.
  Sections on the right use `form-layout`, `select`, `scrubbable-number-field`, `text-field`
  and `checkbox`. The header shows progress with Cancel.
- **Export with Previous:** ⌥⌘⇧E.
- **Storage:** presets and the last settings live in `export-presets.json` beside the
  preferences, or beside the catalog when `LAIKA_CATALOG` is set.

Checked in the app (full-screen control approved), on 200 generated 3000×2000 JPEGs (half
portrait) tagged with GPS, a serial number and an owner. Selected all, ⌘⇧E, Web 2048, folder
set to the scratchpad:
- All 200 files were named `IMG_0001.jpg`…, with long edge 2048 (100 at 2048×1365, 100 at
  1365×2048).
- Every file had an embedded "sRGB IEC61966-2.1" profile, no GPS, the capture date, and
  Orientation 1.
- Edge energy was about 17% above a plain Lanczos resize of the same original, so output
  sharpening was applied.
- The header read "Exporting 14 of 200" while Develop opened and the grid scrolled normally.
  The toast said "Exported 200 photos to …".
- **Export with Previous, then Cancel:** "Export cancelled after 26 photos". There were 26
  complete `IMG_00xx-1.jpg` files and no temporary files.
- **Saving a preset:** naming it "Scratch web" and pressing Add preset listed it under User
  presets.

Not done:
- **DNG output:** this needs a DNG writer and is left for the RAW work.
- **Status bar:** progress lives in the header (as in Lightroom's activity area), so
  `status-bar` isn't used.

Found in mkit, and fixed there the same day (`registry/text-field`):
- `TextField` didn't scroll sideways, so long text spilled past the field. It now clips its
  value and scrolls to keep the caret in view, so the dialog's own clipping was removed.
- Triple-click didn't select all. It now does, and double-click selects a word.

Found later (2026-10-05, during L19): the Lightroom check above used RAW files with sidecars.
For settings embedded in a JPEG or TIFF, Lightroom also needs `crs:AlreadyApplied="False"`,
which Laika didn't write, so Lightroom ignored them. Fixed in L19, along with not
re-applying settings from files Lightroom exported.

Original spec:

- **Problem:** Export writes one JPEG at quality 92 to a path chosen in a save panel.
- **Deliver:** An export dialog with the following sections:
  - Location: folder, subfolder, existing-file policy.
  - File naming templates.
  - Format (JPEG, PNG, TIFF, DNG, original), quality, file size limit, colour space (sRGB,
    Display P3, Adobe RGB) with an embedded ICC profile, and bit depth.
  - Resize: long edge, dimensions, megapixels, percentage; don't enlarge.
  - Output sharpening for screen or paper.
  - Metadata inclusion, with options to strip location and personal info.
  - Watermark text or image.
  - Post-processing: Show in Finder, open in an app.

  Saved, editable export presets; Export with Previous; background progress with cancel.
- **Done when:** Exporting 200 photos with a "Web 2048" preset produces correctly named,
  resized, sharpened sRGB files with profiles embedded and location stripped. The UI stays
  usable throughout.
- **mkit:** `dialog`, `form-layout`, `tree` (preset list), `select`, `scrubbable-number-field`,
  `text-field`, `checkbox`, `progress`, `status-bar`.
- **Touchpoints:** `app.rs` (`export`, `export_to`).

### [x] L13 — Persisted history and snapshots

**Result: done 2026-10-03.** The right-click menus couldn't be tried by hand that day; since
L14 a headless app test (`src/app_tests.rs`) right-clicks the rows and uses every item.
`cargo test` passed (105 tests). New ones:
- history has no cap, Clear History and Clear Above keep the photo's settings
- snapshots stay sorted, rename, update, delete, and apply as an undoable step
- a 300-step history, where the photo stands in it, and snapshots survive a save and load

What was built:
- **History:** it was already saved with each photo; the 200-step cap is gone. The list is
  virtualised (`uniform_list`), so a long history costs nothing to show.
- **Snapshots:** schema 6 adds a `snapshots` column (name and settings, as JSON). A new
  Snapshots panel sits between Presets and History.
  - **+** or ⌘N saves the current settings, after asking for a name.
  - A click applies a snapshot as a history step ("Snapshot: name"), so it can be undone.
  - Right-click: Rename…, Update with current settings, Delete.
- **History steps:** right-click gives Create snapshot… (from that step) and Clear history
  above this step. The ✕ in the panel title clears the history after a confirmation. One step
  remains ("History cleared"), so there is still a state to undo back to.
- **Hover preview:** hovering a history step or snapshot develops the photo's thumbnail-size
  source with those settings in the background and shows it in the Navigator. The photo, its
  history and the loupe don't change.

Checked in the app (background control only; the full-screen approval went unanswered):
- A catalog at schema 5 upgraded to 6, with a backup made first.
- Two snapshots made through the dialog were listed by name. After quitting and relaunching,
  both snapshots and the 3-step history were back.
- Clear history left one step, the same settings and both snapshots.
- Clicking a snapshot applied it as a step ("Snapshot: Base look").
- **Hover:** with the photo set to the High contrast black-and-white preset, hovering the
  "After auto" snapshot, and then the oldest history step, showed the colour version in the
  Navigator while the loupe stayed black and white and the history kept its place. Moving the
  pointer away put the Navigator back.
- ⌘N opened the New snapshot dialog and Enter confirmed it.

Not checked by hand:
- **The right-click menus** on snapshots and history steps (rename, update, delete, snapshot
  from a step, clear above). Background control can't right-click. They are covered by the
  headless app test added with L14, which right-clicks the rows in a test window.

Not done:
- Snapshots aren't written to XMP, so other apps don't see them.
- The snapshot list is a plain sorted list (as Lightroom's is), not mkit's `reorderable-list`;
  mkit's `virtual-list` rows carry a label only, so the history uses GPUI's `uniform_list`
  with the app's own rows.

Original spec:

- **Problem:** History is per-session memory and limited to 200 steps. Lightroom keeps full
  history in the catalog and lets you save named snapshots.
- **Deliver:** Store history in the catalog (L01). Add a Snapshots panel (create from current or
  from any history step, rename, delete, update), Clear History, and hover-to-preview a
  history step in the Navigator.
- **Done when:** History and snapshots survive restart. Hovering a step shows it in the
  Navigator without changing the photo.
- **mkit:** `reorderable-list` or `virtual-list` (snapshot list), `context-menu`.
- **Touchpoints:** `catalog.rs` (`HistoryEntry`, `record`), `develop.rs` (left panel).

### [x] L14 — User presets: create, organize, import

**Result: done 2026-10-03.** `cargo test` passes (113 tests). New ones:
- a preset carries only its groups (the first "done when")
- a Lightroom preset with Basic settings and a tone curve imports its Basic settings and
  reports the curve (the second "done when")
- white balance travels as the same light between RAW files; Amount; the store's groups and
  favourites; export reads back the same; built-in presets keep the crop
- a headless app test: the New preset dialog, then every right-click item on presets, groups,
  snapshots and history steps
- (`--ignored`) all 1,045 preset files shipped with Lightroom Classic read without a panic:
  360 import, 599 are look profiles, 83 use only features Laika lacks, 3 are empty

What was built:
- **Model (`presets.rs`):** a preset holds the parameters it was made with, not a whole
  settings block, so applying one changes only those. White balance is As shot, offsets, or a
  Kelvin value (applied as the same light to RAW files). Built-in presets now go through the
  same path and no longer reset the crop.
- **Store:** presets, groups, favourites and which groups are closed live in
  `develop-presets.json` beside the preferences (beside the catalog under
  `LAIKA_CATALOG`).
- **Panel (`preset_panel.rs`):** collapsible groups, Favourites first; + / ⌘⇧N opens New
  preset (name, group or new group, setting groups); click applies, hover previews in the
  Navigator; right-click for favourites, rename, update, move to group, export, delete, and
  rename / delete on your own groups.
- **Amount:** shown while the photo's current history step is a preset step. It moves the
  settings between the step before and the preset's result (0–200%), rewriting that one step.
  It's kept in the history, so it survives a restart.
- **Lightroom `.xmp`:** import (button, drop, or open with Laika) and export. Imports
  take Basic tone, presence, vignette amount, white balance and treatment; everything else is
  named in the notice and left out. Look profiles are refused.
- **Elsewhere:** quick develop's preset list and the import sheet's Develop preset include
  your presets.

Checked in the app (background control):
- Applying Warm evening showed Amount at 100; dragging it to 151 rewrote the step as
  "Preset: Warm evening 151%" and moved the sliders in proportion. After a restart the slider
  still read 151.
- **Only the chosen groups:** a preset "Tone only" (Basic tone and vignette ticked) made on one
  photo and applied to another, already set to the Soft black-and-white preset, replaced its
  six tone values and left white balance, presence and the black-and-white treatment alone.
- **Lightroom import:** opening a Lightroom-format preset with Basic settings and a tone curve
  showed "Imported preset “Faded Warm” into Film looks. Not available in Laika yet, so
  left out: Tone curve." Applying it set Exposure +0.60, Contrast −30, Highlights −45,
  Shadows +40, Blacks +35, Vibrance −25 and Saturation −20 as one step.
- Hovering a black-and-white preset showed it in the Navigator while the photo stayed colour.

Not checked:
- The Import and Export file panels themselves (I don't drive macOS file panels). The import
  code ran through "open with"; the export writer is tested by reading its output back.
- An exported preset hasn't been opened in Lightroom itself.

Not done:
- **Tone curve:** Laika has no tone curve yet, so "imports and applies" means the Basic
  part applies and the curve is reported. The same goes for colour mixer, colour grading,
  detail, grain, profiles and the rest.
- **Amount** changes the active photo only, not a whole selection.
- mkit's `tree` isn't used for the groups: its rows can't carry hover previews or right-click
  menus, so the panel uses the app's own rows.

Original spec:

- **Problem:** The six presets are compiled in, and the "+" button is disabled.
- **Deliver:** New Preset from current settings, with a choice of which setting groups it
  captures. Preset groups (folders), rename, update with current settings, delete,
  favourites, and hover preview in the Navigator. Import and export Lightroom `.xmp` presets
  for the settings Laika supports, and report the ones it ignores. Add an Amount slider
  for applied presets.
- **Done when:** A preset made from one photo and applied to another reproduces only the
  chosen groups. A Lightroom preset using Basic and Tone curve imports and applies.
- **mkit:** `dialog`, `checkbox`, `tree` (groups), `context-menu`, `precision-slider` (amount).
- **Touchpoints:** `catalog.rs` (`PRESETS`), `develop.rs` (Presets section).

### [x] L15 — Virtual copies

**Result: done 2026-10-03.** `cargo test` passes (116 tests). New ones:
- copies share a file and nothing else; Set Copy as Master swaps the roles; removing a master
  promotes its oldest copy
- copies persist, also for an Apple Photos original (whose library id only one row may hold)
- a file is offered to the Trash only when every version over it is going
- the headless app test: ⌘' makes a copy beside its master; a colour and a black-and-white
  version export as two files (one grey, one colour); the thumbnail's right-click menu sets a
  copy as master and removes a copy; deleting a rejected copy of a real file with Move to
  Trash leaves the file in place

What was built:
- **Model:** a virtual copy is another photo in the catalog with `copy_of` pointing at its
  master and a `copy_name` ("Copy 1"). Schema 7 adds the two columns. Everything else
  (settings, history, snapshots, rating, flag, label, keywords, title, caption) is its own.
- **Catalog only:** a copy's metadata is never written to the file's XMP; that belongs to the
  master. The Metadata panel says so and offers Set copy as master.
- **Create Virtual Copy:** ⌘' or the thumbnail's right-click menu, for every selected photo. A
  copy made while a collection is shown joins that collection.
- **Badges:** mkit `badge` on the grid thumbnail ("Copy 1") and, shortened ("C1"), in the
  filmstrip. The versions of a file sort together, master first, and keep their place when
  the master changes.
- **Export:** copies are photos like any other, so selecting two versions exports two files;
  the second gets a numbered name (`IMG_0006-1.jpg`).
- **Deleting:** Remove virtual copy (right-click) takes a copy out of the catalog. Delete
  Rejected Photos only offers a file to the Trash when the master and all its copies are going,
  and says when a file is kept. If a master is removed while copies stay, the oldest copy
  becomes the master.

Checked in the app (background control):
- A schema-6 catalog upgraded to 7 with a backup.
- A copy showed "C1" in the filmstrip and "Copy 1" in the grid, right after its master; the
  Metadata panel showed its copy name and the catalog-only note.
- Set copy as master (the panel's button) swapped the roles, the two stayed in place with the
  master first, and the new master showed "Changes not saved to the file".

Not checked by hand:
- ⌘' and the right-click menu: background control can't send either. Both are exercised by
  the headless app test.

Not done:
- Renaming a copy, a `{copy}` token for export file names, and a filter for copies versus
  masters.
- The gallery and timeline views don't show the badge.

Original spec:

- **Problem:** Trying a black-and-white and a colour version of the same frame means
  overwriting one with the other.
- **Deliver:** Create Virtual Copy (⌘'), shown as a copy badge in the grid and filmstrip, with
  independent settings and metadata over the same file. Make it a selectable export target
  and Set Copy as Master.
- **Done when:** Two virtual copies with different treatments export as two files, and
  deleting a copy never touches the original file.
- **mkit:** `badge`.
- **Touchpoints:** `catalog.rs` (photo vs. file identity), `library.rs` (grid badge).

## P1 — Lightroom-class editing and organization

### [x] L16 — Interactive histogram and clipping overlays

**Result: done 2026-10-03.** `cargo test` passes (119 tests). New ones:
- clipping marks land on exactly the pixels the histogram counts as clipped
- region drags map to slider values; chart values are smoothed and normalised
- the headless app test: dragging the Highlights region a tenth of the width gives −20 as one
  history step, a double-click resets it, J paints marks that grow as Exposure rises and turn
  blue when the photo is crushed, the corner indicator toggles one end, and the RGB readout
  follows the pointer and reads the photo rather than the marks

What was built in mkit (K3, `registry/histogram`):
- `Histogram` gained `overlay(true)` (all series in one plot on a shared scale, with quarter
  grid lines), `channel_colors` (data colours for the RGB series) and `bare(true)` (no card).
- A new `InteractiveHistogram` view: caller-supplied regions that highlight, drag, nudge from
  the keyboard and reset; clickable clipping indicators; a readout line. It only emits events
  (`RegionDragged`, `RegionNudged`, `RegionReset`, `RegionHovered`, `ClippingToggled`); the
  host owns every value.
- Spec, book chapter and site preview updated; 5 registry tests; the screenshot matrix went
  from 24 to 36 captures (the 24 existing ones unchanged).

What was built in Laika:
- `develop::histogram_view` and `clip_indicators` are gone. Develop uses `InteractiveHistogram`
  and the Library uses the stateless overlay plot (`src/histogram.rs`).
- **Regions:** Blacks 0–10%, Shadows 10–30%, Exposure 30–70%, Highlights 70–90%, Whites
  90–100%. A full-width drag is four stops of Exposure or the whole range of the others.
- **Clipping overlays:** the marks are painted into the develop output (preview and zoom
  tiles), so they update with every edit. J toggles both; each indicator toggles one.
- **RGB readout:** percentages under the histogram while the pointer is over the photo, read
  from the unmarked pixels.

Checked in the app (background control):
- Dragging the Highlights region left by about a tenth of the width took Highlights from −45
  to −66 as one new history step, with the readout showing "Highlights −66".
- With both overlays on, raising Exposure to +3.80 marked nearly the whole frame red; lowering
  it to +1.20 left marks on the blown patches only.

Not checked by hand:
- The J key and the RGB readout (background control can't send J or move the pointer without
  pressing). Both are covered by the headless app test.

Not done:
- The overlay choice isn't remembered across restarts.
- The Navigator shows the marks too, since it shares the loupe's image.
- mkit: the seven generated keyboard cases for the histogram have no conformance adapter yet,
  and the new public API needs maintainer review (noted in its spec).

Original spec:

- **Problem:** The histogram is display-only, and clipping shows only as two indicator squares.
- **Deliver:** Clickable clipping indicators and J to toggle red/blue clipping overlays in the
  loupe. Hover regions (Blacks, Shadows, Exposure, Highlights, Whites) with a drag-to-adjust
  that edits the matching slider. Show RGB values under the cursor in the loupe.
- **Done when:** Dragging the highlight region of the histogram changes Highlights and records
  one history step. J shows clipped pixels in real time while dragging Exposure.
- **mkit:** **K3** — overlay mode and interactive regions for `histogram`; then replace
  `develop::histogram_view`.
- **Touchpoints:** `develop.rs` (`histogram_view`, `clip_indicators`), `imaging/develop.rs`.

### [x] L17 — Tone curve

**Result: done 2026-10-04.** `cargo test` passes (133 tests). New ones:
- the curve maths: a point curve passes through its points and is flat beyond them; the
  parametric curve rises for every combination of amounts and splits; splits keep their order;
  the lookups combine regions, RGB and channel curves
- the pipeline: the curve applies after the tone sliders and before colour, in the preview and
  the 16-bit export, and the switch turns it off without losing it
- storage: a curve in a history step and in a snapshot comes back from the catalog; a default
  curve takes no room
- sync, copy and presets: the Tone curve group travels whole and only when chosen; an exported
  preset reads back the same; a Lightroom preset's curve now imports instead of being reported
- XMP: a curve as Lightroom writes it reads in; written to a JPEG, PNG, TIFF and a sidecar it
  reads back the same; the panel switch survives a read
- the headless app test: dragging the curve over Lights raises Lights as one history step; a
  split handle moves Shadows/Darks; the header switch turns the curve off and leaves the panel
  open; a press in a point curve adds a point and the drag moves it (one step); the red curve
  is its own; a right-click removes a point; the target button takes a real click; a drag on
  the photo moves the region, or adds and lifts a point, under the pointer; history brings the
  earlier curve back

What was built in mkit (nothing there is committed):
- `curve-editor`: `toolbar(false)`, `height`, `free_endpoints` (the ends are ordinary points),
  a curve colour, a histogram backdrop, host-drawn samples, a read-only mode whose graph drags
  report `GraphDragged`, region splits with draggable handles (`SplitChanged`), a marker for
  the tone under the pointer, `PointDrag` start and end events, and `set_disabled`. A popup
  over the graph no longer adds points. A drag whose release never arrives ends where it last
  was. Spec and book chapter updated; 8 registry tests; one new screenshot state (6 baselines,
  the 36 existing ones unchanged).
- **K7**, `disclosure`: `DisclosureTrigger::trailing(control)`. Presses, clicks and Enter inside
  it go to the control and don't toggle the disclosure. One registry test.
- `switch`: `label_hidden(true)` leaves just the track (the label stays as the accessible
  name). One registry test.
- **K1**, `tooltip`: `Tooltip::id`. See the K1 row: the target button's real clicks were being
  lost until its tooltip had a stable id. One registry test, which fails without the id.

What was built in Laika:
- **Model** (`imaging/curve.rs`): the four region amounts are parameters like any slider
  (`curve_highlights` …), so sliders, history labels, Auto Sync and storage came with them. The
  splits, the four point curves (up to 16 points each, on Camera Raw's 0–255 grid) and the
  panel switch are `Settings::curve`.
- **Maths:** point curves are the natural cubic spline the DNG SDK's solver draws. The
  parametric curve is Laika's own (Lightroom's isn't published): each region has a
  control point at its middle that its amount moves by up to 45% of the room to its
  neighbour, joined by a monotone spline, so it can't fold back.
- **Pipeline:** one lookup per channel (regions, then RGB, then the channel's curve), applied
  to display values after the tone and presence stages and before B&W, vibrance and
  saturation. The preview, zoom tiles, thumbnails and export all go through it.
- **Panel** (`tone_curve.rs`): Regions / RGB / R / G / B, the graph with the photo's histogram
  behind it, the selected point's In and Out, Reset for what's showing, the four sliders or
  the Point curve menu (Linear, Medium contrast, Strong contrast, Custom), and the header
  switch. Arrow keys nudge the selected point; Delete removes it.
- **Targeted adjustment tool** (the target button, ⌥⇧⌘T): press on the photo and drag up or
  down. In Regions it moves the region that tone falls in; in a point curve it picks up the
  point at that tone, or adds one. While it's on, the photo doesn't pan or zoom on a drag.
- **XMP and presets:** `crs:ToneCurvePV2012` and its Red/Green/Blue lists, `ToneCurveName2012`,
  `ParametricShadows/Darks/Lights/Highlights` and the three `Parametric…Split` values, in
  sidecars, in files and in Lightroom presets (both ways).
- **Groups:** Tone curve is a group in Copy, Sync, Auto Sync and New Preset. The built-in
  presets set it (to linear), as they set every group.

Checked in the app (a scratch catalog, the sample shoot and one real JPEG):
- Dragging the curve 4 px up over Lights moved Lights from −100 to −81 (the 19 the maths
  gives), and a 10 px drag down over Shadows took it to −100.
- A split handle dragged right moved the shadow split from 25 to 35, as one "Shadow split"
  step.
- A real press on the header switch recorded "Tone curve · Off" and the photo rendered without
  the curve; a second press turned it back on. The panel stayed as it was.
- In RGB, two drags gave two history steps and points where the pointer was (129, 177 for a
  press at the middle of the graph released 25 px higher).
- With the target tool on, a 40 px drag down on the sky added a point at that tone (85) and
  lowered it 24 levels, as one step, and the photo didn't pan.
- ⌘S on an imported JPEG: `exiftool` reads the curve back from the file
  (`ToneCurvePV2012: 0, 0, 64, 63, 189, 191, 255, 255`), and the packet holds it as an
  `rdf:Seq` of `x, y` items, as Lightroom writes it.

Not checked:
- A round trip through Lightroom Classic itself (it needs a go-ahead each time). The format
  was checked with exiftool and against a Lightroom-written sidecar in the tests.
- ⌥⇧⌘T and the arrow and Delete keys on a point, by hand. The key bindings are registered;
  the actions behind them are tested in mkit.

Not done, and where it differs from Lightroom:
- The same parametric amounts won't look identical in Lightroom, since the two curves are
  shaped differently. Point curves should match.
- The curve is applied to each channel as is. Lightroom's adds a hue-preserving step.
- The panel switch isn't written to XMP: Lightroom sees the curve as on.
- A preset's Amount scales the region amounts but takes the splits and points whole.
- A point curve read with more than 16 points keeps its ends and an even spread of the rest.
- Tone curves from process versions before 2012 (`crs:ToneCurve`) and Refine Saturation aren't
  read; a preset using them says so.
- With the switch off the graph is dimmed and can't be edited (the sliders can).
- Which view the panel shows, and whether it's open, aren't remembered across restarts.
- Accessibility: the switch sits inside the header's button, and an assistive press on the
  switch reaches the button instead (seen with background control). Pointer and keyboard are
  fine. Recorded in the disclosure spec's open questions.
- mkit: the site preview wasn't updated; the trailing slot and the hidden label have tests but
  no screenshots; the new public API needs maintainer review (noted in each spec).
  `check_component_specs.py` fails on `layer-panel` and `property-inspector`, which this
  didn't touch.

Original spec:

- **Problem:** The Tone curve panel is a placeholder.
- **Deliver:** A parametric curve (Highlights, Lights, Darks, Shadows, with draggable region
  splits) and a point curve with RGB and per-channel modes. Include presets (Linear, Medium
  contrast, Strong contrast), the targeted adjustment tool (drag on the photo), and a panel
  on/off switch.
- **Done when:** Point and parametric curves combine, apply in the pipeline before HSL, survive
  history, and read and write as Lightroom's ToneCurvePV2012 in XMP.
- **mkit:** `curve-editor`, `segmented-control` (curve mode), **K7** (panel switch).
- **Touchpoints:** `develop.rs` (`PLANNED_PANELS`), `imaging/develop.rs` (LUT stage).

### [x] L18 — Color mixer (HSL) and B&W mix

**Result: done 2026-10-04.** `cargo test` passes (143 tests). New ones:
- the mixer maths: bands' shares add up to one and never jump, all the way round the wheel;
  Blue luminance darkens blues with no step between neighbouring hues, and leaves greens, reds
  and greys alone; Saturation at −100 makes its colour grey; Hue turns a band towards its
  neighbour and hues never cross whatever the sliders say; the grey mix changes the black &
  white conversion and does nothing to a colour photo; Auto spreads a photo's colours apart
- the pipeline: Blue luminance darkens the sample frame's sky and leaves its warm pixels
  untouched; in black & white the grey mix darkens it instead; the switch turns both off
- storage, sync and files: a mix in a snapshot comes back from the catalog; the colour mix and
  the B&W mix sync as two groups; a preset exports every band under Camera Raw's names; written
  to a JPEG, PNG, TIFF and a sidecar the mix reads back the same
- the headless app test: the Luminance tool's button takes a real click; a 60 px drag down on
  the sky moves that colour's band by 30 and its neighbours by less, as one history step, and
  the sky gets darker; in black & white Auto sets the mix, and the same tool then moves the
  grey mix from the colour under the grey; the header switch turns the mix off and keeps it;
  the Color view's swatches pick a colour and Reset clears only what's showing

What was built in mkit (nothing there is committed):
- **K2**, `precision-slider`: `track_gradient(from, to)` paints the track as a scale between
  two colours and hides the value fill, so the scale stays readable. Spec and book updated, 2
  registry tests, the 36 existing screenshots unchanged.

What was built in Laika:
- **Model:** 32 more parameters, `Param::Mix(Hue | Saturation | Luminance | Grey, band)`, so
  sliders, history, storage, presets and XMP came with them, and `Settings::mixer_on` for the
  panel switch.
- **Maths** (`imaging/mixer.rs`): band centres at 0°, 30°, 60°, 120°, 180°, 240°, 270° and
  300°. Each band reaches half as far again as the distance to its neighbour, so neighbours
  overlap; a hue's shares are normalised and smooth. At a band's centre its share is two
  thirds, and one slider alone still acts in full there. Hue turns a band up to 45% of the way
  to its neighbour and keeps the pixel's brightness; Saturation scales colourfulness (−100 is
  grey); Luminance and the grey mix scale brightness by up to about a stop, weighted by how
  colourful the pixel is, so greys and near-greys stay put.
- **Pipeline:** the mixer runs first in the colour stage, after the tone curve: in colour, Hue
  then Saturation then Luminance, each from the pixel's own hue; in black & white, the grey
  mix sets the grey. What each hue gets is looked up from a table built once per develop.
- **Panel** (`color_mixer.rs`): Hue / Sat / Lum / All / Color, eight tinted sliders per set,
  Reset for what's showing, and the header switch. In black & white it is the B&W mix with
  Auto. Temp and Tint use the same tinted track now; the gradient strip drawn under them is
  gone.
- **Targeted adjustment tool** (`target.rs`, shared with the Tone curve): one per set. It reads
  the colour under the pointer from a develop made without the mixer and in colour, so it
  finds the right band on a black & white photo and after a Hue change. That develop is made
  when the tool is turned on and again only when something other than the mixer changes.
- **XMP and presets:** `crs:HueAdjustment…`, `SaturationAdjustment…`, `LuminanceAdjustment…`
  and `GrayMixer…` for each band, in files, sidecars and Lightroom presets (both ways).
- **Groups:** Color mixer and Black & white mix in Copy, Sync, Auto Sync and New Preset.

Checked in the app (a scratch catalog, the sample shoot):
- With the Luminance tool on, a drag down on the sky took Blue to −75 as one "Blue luminance"
  step, and the sky darkened. After a relaunch the value was still there.
  (This was with the first version of the tool, before the bands were widened.)
- Black & white: the panel became "B&W mix". Auto set Red +20, Orange +40, Aqua −13, Blue −12,
  Purple −6 and Magenta +12 as one step. A drag of about 80 px down on the sky then took Blue
  to −54 and Aqua and Purple down by 10 each, as one "B&W Blue" step, and the sky came out near
  black.
- The tinted tracks show on all mixer sliders and on Temp and Tint.

About the "no banding" check: there is no step. With the first version (each hue shared by
its two nearest bands) the sample sky still showed a soft line where Blue hands over to
Purple, because that sky's hue swings from blue to magenta in a few rows. The bands were
widened to overlap as described above, which turned it into a gradual blend. A strong cut to
one band next to an untouched one still shows as a gradation in such a sky; the tool moves the
neighbours too for that reason.

Not checked:
- A round trip through Lightroom Classic (it needs a go-ahead each time). The tests show the
  fields are written and read back under Camera Raw's names; that Lightroom takes them up
  wasn't checked.
- The Color view and the All view by hand; the Color view is in the headless test.

Not done, and where it differs from Lightroom:
- The band shapes and strengths are Laika's own, so the same numbers won't look
  identical in Lightroom.
- Auto for the B&W mix is a simple rule (colours lighter than the photo's average get lighter,
  darker ones darker, up to ±40). It reads the photo before white balance and tone.
- A slider at a band's centre has full effect, and neighbouring sliders add to it there by a
  quarter each: three neighbours all at −100 go further than one.
- The panel switch isn't written to XMP, and presets don't carry it.
- Which view the panel shows isn't remembered across restarts. The tool has no shortcut.
- The Hue tracks show the two neighbouring colours only (mkit's gradient has two stops).
- Point color, and Lightroom's "Auto" flag for the grey mix, aren't read; a preset using them
  says so.
- mkit: no screenshot covers the gradient track; `Slider` has no equivalent; the site preview
  wasn't updated; the new public API needs maintainer review (noted in the spec).

Original spec:

- **Problem:** The Color mixer panel is a placeholder, and black and white uses fixed luminance
  weights.
- **Deliver:** Hue, Saturation and Luminance for eight colour bands (Red through Magenta), with
  an All view and a per-colour view, and a targeted adjustment tool. In B&W, the panel becomes
  a B&W mix with per-band grey levels, plus Auto.
- **Done when:** Lowering Blue luminance darkens a sky without banding at the band
  boundaries. The B&W mix changes the monochrome conversion.
- **mkit:** **K2** — hue-tinted slider tracks; `tabs` or `segmented-control` for HSL/Color/All.
- **Touchpoints:** `imaging/develop.rs` (`Settings`, colour stage), `develop.rs`.

### [x] L19 — Color grading and split toning

**Result: done 2026-10-05.** `cargo test` passes (153 tests). New ones:
- **the comparison with Lightroom**, which runs with every `cargo test`: Lightroom Classic's
  rendering of a test chart under fifteen grades is kept as fixtures, and Laika's must
  stay within the tolerance stated below
- the grading maths: zone weights follow brightness, share every tone at the default Blending,
  move smoothly, and Balance and Blending reshape them; a tint colours its zone and leaves
  black and white alone; Global reaches every tone; each zone's Luminance works on its zone
- the pipeline: the grade tints a black & white photo (split toning) and a colour one, reaches
  the 16-bit export, and the switch turns it off
- storage, sync, presets and XMP: a grade in a snapshot comes back from the catalog, with
  Blending resting at 50; it syncs as one group; it exports and reads back under Camera Raw's
  names; written to a JPEG, PNG, TIFF and a sidecar it reads back the same
- XMP: settings are marked `AlreadyApplied="False"`, and settings marked as applied are not
  applied again
- the headless app test: a drag on the Shadows wheel sets its hue and saturation as one
  history step and tints the photo; a double-click takes the colour away; a click on the
  large Global wheel sets it; Reset clears the zone on show (or everything in All) and
  Blending goes back to 50; the header switch turns the grade off and keeps it

**The stated tolerance.** On the chart (a grey ramp and ramps of a skin tone, a sky blue, a
foliage green and a saturated red) Laika is within **2.65 levels of 255 of Lightroom on
average (about 1%)** across fourteen grades; the worst grade (Midtones green at 60) is 4.4
levels off on average. An ungraded chart is the same to within a level. Single pixels are
further off where a strong tint drives a channel to 0 or 255 (up to 54 levels, under the
green midtone tint). The test fails above 3 levels on average or 5 for any
one grade.

How the match was made:
- Fifteen chart files carrying grades as XMP were imported into Lightroom Classic (a throwaway
  catalog), rendered and exported. The first version of the grade, written without looking
  at Lightroom, was 7.0 levels off on average.
- The renderings showed that Lightroom tints in ProPhoto RGB with the sRGB tone curve, adds
  colour by brightness with no room at black or white, splits the tones between the zones as
  a partition, and makes the Global wheel about 0.6 as strong as a zone. The grade was rebuilt
  on that model and its 18 constants fitted to the renderings.

What was built in mkit (nothing there is committed):
- `colour-tools`: a standalone `ColourWheel` view (angle is hue, distance from the centre is
  saturation), controlled or not, with drag start and end events, a reset on double-click,
  keyboard steps and a disabled look. Spec and book updated, 10 registry tests, one new
  screenshot state (6 baselines; the 24 existing ones unchanged).

What was built in Laika:
- **Model:** 14 more parameters: `Param::Grade(zone, Hue | Saturation | Luminance)` for
  Shadows, Midtones, Highlights and Global, `GradeBlending` and `GradeBalance`; and
  `Settings::grade_on` for the panel switch. Parameters now have a default of their own
  (Blending rests at 50) and know whether their slider runs both ways.
- **Pipeline** (`imaging/grading.rs`): the grade is the last step of the colour stage, after
  black & white, vibrance and saturation and before the vignette. What each brightness gets
  is looked up from a table built once per develop.
- **Panel** (`color_grading.rs`): All (three wheels) / Shadows / Mid / High / Global (one
  large wheel with its sliders), Blending, Balance, Reset and the header switch.
- **XMP and presets:** `crs:SplitToningShadowHue/Saturation`,
  `SplitToningHighlightHue/Saturation` and `SplitToningBalance` (Lightroom kept Split
  Toning's names for these), `ColorGradeMidtoneHue/Sat`, `ColorGradeShadowLum/MidtoneLum/
  HighlightLum`, `ColorGradeGlobalHue/Sat/Lum` and `ColorGradeBlending`. A file Lightroom
  itself exported uses exactly these names.
- **Groups:** Color grading in Copy, Sync, Auto Sync and New Preset.

Found on the way, and fixed (it goes back to L05):
- **Lightroom ignored every develop setting Laika embedded in a JPEG or TIFF.** It only
  applies embedded settings marked `crs:AlreadyApplied="False"`; without the mark it takes
  them as already baked into the pixels. Laika now writes it. With it, Lightroom showed
  all fourteen grades after Read Metadata from Files.
- The other way round, Laika applied settings from files Lightroom had exported, whose
  pixels already contain them (marked `AlreadyApplied="True"`). Those are now left alone.

Checked in the app (a scratch catalog, the sample shoot):
- A drag on the Shadows wheel towards blue and one on the Highlights wheel towards orange
  set 239° 68 and 42° 68 as two history steps, and the photo took the split tone.
- The Shadows view shows the large wheel with its three sliders, Blending at 50 and Balance.

Checked in Lightroom Classic (Camera Raw 18.7; a throwaway catalog, with your go-ahead):
- Lightroom reads Laika's grade fields from the charts' XMP and renders them.

Not checked:
- A real photograph graded in Lightroom and opened here side by side. The tolerance is from
  the chart, which covers greys and four colours; a photo with other colours may differ more.
- Hues other than the four on the chart (0°, 40°, 120°, 230°), saturations other than 60 and
  100, luminances other than ±60, and Blending and Balance together with Midtones or Global.
- The sliders in the single-zone views and the wheel's keyboard steps by hand.

Not done, and where it differs from Lightroom:
- The wheels put hue 0 at the top and run clockwise (mkit's orientation); Lightroom's put
  red at the right and run the other way. The numbers mean the same.
- A photo's pixels above white are clipped by the grade, so Highlights recovery after a
  strong grade has less to work with.
- The panel switch isn't written to XMP, and presets don't carry it. The view the panel shows
  isn't remembered across restarts.
- mkit: the site preview wasn't updated; the new public API needs maintainer review.

Original spec:

- **Problem:** The Color grading panel is a placeholder.
- **Deliver:** Shadows, Midtones, Highlights and Global wheels with hue, saturation and
  luminance, plus Blending and Balance sliders.
- **Done when:** Settings map to Lightroom's ColorGrade* XMP fields, and a Lightroom-graded
  photo imported with its sidecar looks the same within a stated tolerance.
- **mkit:** `colour-tools` (wheels), `precision-slider`, **K2**.
- **Touchpoints:** `imaging/develop.rs`, `develop.rs`.

### [x] L20 — Detail: sharpening and noise reduction

**Result: done 2026-10-05.** `cargo test` passes (163 tests). New ones:
- the maths (`imaging/detail.rs`): the blur keeps brightness; no amounts means no work;
  **Masking at 100 leaves a flat area exactly as it was and still sharpens the edge**; more
  Amount and Radius sharpen more, and Detail holds sharpening back from grain; luminance
  noise reduction smooths flats and keeps an edge; colour noise reduction takes colour
  speckle and leaves brightness alone
- the pipeline: sharpening and noise reduction apply at full size, reach the 16-bit export,
  do nothing on a small preview of something larger, and switch off; a tile developed on its
  own is within 2 levels of the same pixels of the whole image, photo and mask alike
- the 1:1 preview's geometry: it shows a pane's worth of the original around its focus and
  never runs off the photo's edge
- storage, sync, presets and XMP: the settings come back from the catalog with Radius
  resting at 1.0; they sync as one group; they export and read back under Camera Raw's names
- the headless app test: the preview shows the middle of the original at one pixel per
  screen pixel; sharpening shows in it, and Masking at 100 cuts the sharpened pixels by more
  than half; the header switch turns the panel off and keeps its settings; with ⌥ held, a
  drag on Masking turns the photo and the preview into a black-and-white mask, and letting
  go of ⌥ brings the photo back; a drag in the preview moves it by that many pixels;
  a scroll passing over it doesn't move it (removing that guard fails the test); Reset puts
  the ten sliders back

What was built:
- **Model:** 10 more parameters (`SharpenAmount`, `SharpenRadius`, `SharpenDetail`,
  `SharpenMasking`, `NoiseLuminance`, `NoiseLuminanceDetail`, `NoiseLuminanceContrast`,
  `NoiseColor`, `NoiseColorDetail`, `NoiseColorSmoothness`) with Lightroom's ranges and
  resting values (Radius 1.0, Detail 25, the noise Details and Smoothness 50), and
  `Settings::detail_on` for the panel switch. A source image now knows its size relative to
  the original (`SourceImage::scale`), because the radii are in pixels of the original.
- **Pipeline** (`imaging/detail.rs`): worked out once per develop as two maps over the
  source, which the per-pixel pipeline reads: a brightness gain (luminance noise reduction,
  then sharpening, held back by the mask) and a colour shift (colour noise reduction). The
  maps are cached with the prepared source, so a tone or colour edit doesn't redo them. The
  mask can be painted in place of the photo (`Show::SharpenMask`).
- **Full size:** the loupe's 1:1 tiles and the export run the same code on the original's
  pixels. A Fit preview applies the radii scaled down, and skips a step whose radius falls
  under a third of a pixel.
- **Panel** (`detail_panel.rs`): the 1:1 preview, Sharpening, Noise reduction, Reset and the
  header switch. The preview is a second mkit `Viewport`, held at 1:1; it develops a region
  half as large again as it shows, so a short drag doesn't wait.
- **Mask preview:** while ⌥ is held and Masking moves, the loupe, its tiles and the preview
  all show the mask. Letting go of ⌥, or the window losing focus, brings the photo back.
- **XMP and presets:** `crs:Sharpness`, `SharpenRadius`, `SharpenDetail`,
  `SharpenEdgeMasking`, `LuminanceSmoothing`, `LuminanceNoiseReductionDetail/Contrast`,
  `ColorNoiseReduction`, `ColorNoiseReductionDetail/Smoothness`. Lightroom presets that
  carry sharpening or noise reduction now apply it instead of reporting it as left out.
- **Groups:** Detail in Copy, Sync, Auto Sync and New Preset.
- mkit: nothing changed. `Viewport` did the job as it is.

Checked in the app (a scratch catalog; the sample shoot and a generated 24 MP JPEG with
noise, hard edges and flat areas):
- The preview shows the middle of the file at 1:1 and follows a drag.
- Amount 134 with Detail 90 visibly sharpens edges and grain in the preview; Masking at 99
  puts the flat walls and sky back to how they were and keeps the edges sharpened.
- Luminance and Color at 73 take the grain out of the flats in the preview and in the loupe
  at 1:1, with the window edges kept.
- Scrolling the panels with the pointer passing over the sliders leaves the preview alone.

Not checked:
- **The ⌥ key on a real keyboard.** The mask preview was driven with simulated modifier and
  pointer events in the headless test, not by holding ⌥ in the running app.
- A RAW file in the preview (the app check used a JPEG and the samples), and how long the
  preview takes on a large RAW. Tiles of a RAW at 1:1 use the same code path.
- A comparison with Lightroom. None was asked for and none was made: see below.
- An exported file opened elsewhere at 100%. The export is covered by a test only.

Not done, and where it differs from Lightroom:
- **The strengths and shapes are Laika's own.** The sliders have Lightroom's names,
  ranges and XMP fields, but Sharpness 40 here is not Lightroom's Sharpness 40, and a photo
  moved between the two will look differently sharpened and denoised.
- Amount and Color rest at 0. Lightroom starts RAW files at Sharpness 40 and Color 25;
  Apple's RAW decoder, which Laika uses, already applies some of both.
- ⌥ shows the mask for Masking only. Lightroom also has ⌥ previews for Amount, Radius,
  Detail and the noise sliders.
- The mask shows once Masking moves with ⌥ held; pressing ⌥ on a slider that is held still
  doesn't show it.
- The preview shows the photo uncropped and unstraightened, starting at the centre of the
  crop, and has no click-on-the-photo tool to pick its spot.
- Export holds the full-size maps in memory, on top of the image, while it runs.
- The panel switch isn't written to XMP, and presets don't carry it.

Original spec:

- **Problem:** The Detail panel is a placeholder; there is no sharpening or noise reduction.
- **Deliver:** Capture sharpening (Amount, Radius, Detail, Masking, with ⌥-drag mask
  preview), luminance noise reduction (Detail, Contrast) and colour noise reduction
  (Detail, Smoothness), plus a 1:1 detail preview pane. Treat AI denoise separately (L46).
- **Done when:** Sharpening masking at 100 leaves flat sky untouched, and the ⌥-drag preview
  shows the mask. Noise reduction is applied at full resolution on export and in 1:1 views.
- **mkit:** `viewport` (detail pane), `precision-slider`.
- **Touchpoints:** `imaging/develop.rs` (texture/clarity blur caches already exist and are
  reusable), `develop.rs`.

### [x] L21 — Lens corrections and Transform

**Result: done 2026-10-05.** `cargo test` passes (220 tests). New ones:
- **the backlog's check** (`imaging/geometry.rs`): a facade photographed looking up 12° leans
  by more than 2°; Upright Vertical, worked out from the pixels, stands it within half a
  degree; the correction leaves the canvas empty at the sides, and with Constrain Crop the
  crop is pulled in until nothing empty is left in it, as large as fits; the 16-bit export
  is corrected too, and the panel's switch puts the photo back
- distortion: a profile straightens a bowed facade to within 0.4 px and keeps the frame
  full; half the amount leaves about half the bow; the manual slider bends the same way; a
  correction that pulls the edges in is enlarged until they fill the frame
- the warp walks back through every step (a canvas point to the photo and back within a
  third of a pixel), and gives the same answer on a preview a quarter the size
- the Transform sliders move the photo as named, with Lightroom's signs
- chromatic aberration: the size of the red and blue images is measured from a photo's own
  edges to within 0.02%, and correcting it closes the fringes
- vignetting: the profile's is undone in proportion to its amount, the manual one works
  outwards from its midpoint; defringe takes purple and green beside an edge and leaves a
  blue sky, a flat area and a neutral edge alone
- the Lensfun reader (24 tests): the whole database parses (1,057 cameras, 1,569 lenses,
  unique ids); each model's coefficients convert to Laika's units as worked out by
  hand; calibrations interpolate by focal length, aperture and distance; realistic EXIF
  names find their camera and lens, and a nonsense name finds none
- Upright's maths (22 tests): the homography's algebra and signs; Level, Vertical, Full and
  Auto on synthetic buildings shot at known angles (verticals within 0.03°, horizontals
  within 0.13°); no answer from noise or a smooth gradient; Guided from two to four lines,
  with the focal length recovered from two pairs
- storage, sync, presets and XMP: the sliders, the switches, a chosen lens, the hue ranges,
  what Upright worked out and its guides come back from the catalog and from XMP; Lens
  corrections and Transform sync as groups; a Lightroom preset with profile corrections and
  chromatic aberration applies them, and one with Upright says it was left out
- the headless app test: clicks on the two tick boxes turn profile corrections and
  chromatic aberration on; the manual sliders change the photo and the header switch takes
  them away; with the Guided tool, two drags on the photo draw two lines that lean
  together, the photo is stood up and the lines come out upright on screen, one line alone
  corrects nothing, a slip of the pointer is no line, a double-click on an end removes a
  line, a drag on an end moves it; a click on Constrain crop pulls the crop in, and Scale at
  70 takes it in further (without the refit the test fails); the loupe stays at Fit
  throughout; a press on Vertical runs Upright in the background and the panel comes to rest

**The lens profile data source, and its licence.** Profiles come from the
[Lensfun](https://lensfun.github.io/) database: its `data/db` XML files, copied unchanged
at commit `bbd4332` (24 September 2026) into `assets/lensfun` and bundled in the app as
`Contents/Resources/lensfun` (5 MB). You chose this over reading a database installed on
the Mac, using only the camera makers' embedded corrections, or leaving profiles out.
- **Licence:** the database is Creative Commons Attribution-ShareAlike 3.0. The licence text
  and the attribution are in `assets/lensfun`; share-alike applies to the data, so a changed
  copy of those files stays CC BY-SA.
- **Not used:** Lensfun's library (LGPL-3.0). The reader (`imaging/lensfun.rs`) and the
  correction maths are Laika's own code, written from the formulas, so nothing LGPL is
  linked or copied.
- **Not considered further:** Adobe's lens profiles, which ship with Lightroom on this Mac
  but are licensed for Adobe's software.

What was built:
- **One geometry stage** (`imaging/geometry.rs`): lens distortion, chromatic aberration,
  Upright, the manual transform, straighten and crop are a single resampling. `Warp` says,
  for each pixel of the output, where on the photo as shot it comes from, and the other way
  for the post-crop vignette and the guides. Preview, thumbnails and the 16-bit export use it.
- **Profiles** (`imaging/lensfun.rs`, `imaging/lens.rs`): the camera and lens are read from
  each file's EXIF when it is decoded, matched in the database, and the calibrations
  interpolated for the shot's focal length, aperture and distance. Distortion models
  `ptlens`, `poly3` and `poly5`, chromatic aberration `linear` and `poly3`, vignetting `pa`.
- **Chromatic aberration without a profile:** measured from the photo, once, by finding each
  green edge again in red and blue along lines out from the centre.
- **Vignetting** is a gain in linear light before white balance; **Defringe** works on
  colour, beside edges only.
- **Upright** (`imaging/perspective.rs`): perspective as a camera turned back by pitch, yaw
  and roll. From the photo it finds straight edges, groups them around a vertical and a
  horizontal vanishing point and reads the angles off; it looks at the photo after the lens
  corrections, in the background. What it worked out is kept with the settings.
- **Constrain crop:** the crop tool and Constrain crop ask the same question of the warp
  (does every point along the crop's edge show the photo?), so a crop also stays clear of an
  edge a lens correction bowed. With Constrain on, a crop that was as large as the canvas
  allowed stays as large as it now allows when a slider moves.
- **Panels** (`lens_panel.rs`): Lens corrections (profile tick box, lens box, amounts,
  chromatic aberration, manual, defringe with two-ended hue sliders) and Transform (Upright's
  six choices, the Guided tool over the loupe, seven sliders, Constrain crop). 14 more
  parameters; Lens corrections and Transform groups in Copy, Sync, Auto Sync and New Preset.
- **XMP:** `crs:LensProfileEnable`, `LensProfileDistortionScale/VignettingScale`,
  `LensManualDistortionAmount`, `VignetteAmount/Midpoint`, `AutoLateralCA`,
  `DefringePurpleAmount/HueLo/HueHi`, `DefringeGreenAmount/HueLo/HueHi`,
  `PerspectiveUpright`, `PerspectiveVertical/Horizontal/Rotate/Aspect/Scale/X/Y` and
  `CropConstrainToWarp`. What Upright worked out, its guides and a lens chosen by hand go
  under Laika's private XMP namespace (`Upright`, `UprightGuides`,
  `LensMaker`, `LensModel`).
- mkit: nothing changed. Combobox (the lens box), Checkbox, the two-ended Slider and
  SegmentedControl are new to the app; the Guided lines are painted over the viewport the
  way the crop overlay is.

Checked against the camera makers' own corrections (three RAW files from earlier sessions):
- Olympus, Fujifilm and Panasonic write their lens correction into the RAW file, and macOS
  applies it. Decoded without it and corrected with the Lensfun profile instead, each photo
  lands on the maker's version: Olympus 17 mm f/1.8, mean difference in the corners down
  from about 20 levels of 255 to about 4, with only thin residue along edges; Fujifilm
  XF 35 mm f/2 and Panasonic 12–60 mm also closer than uncorrected. That is the check that
  the distortion coefficients are read in the right units and the right way round.
  (`LENS_SAMPLES=<dir> cargo test profiles_agree_with_the_makers -- --ignored --nocapture`.)
- All eight RAW samples (Canon, Nikon, Sony, Pentax, Olympus, Fujifilm, Panasonic) find
  their camera and their lens from EXIF.

Checked in the app (a scratch catalog; a generated 13.5 MP JPEG of buildings as a 16 mm lens
looking up 14° sees them, with EXIF naming a Sony body and lens):
- Upright Vertical stands the buildings up and leaves black wedges at the bottom corners;
  Full does the same; the stored result is a pitch of 13.996° for the true 14°.
- Constrain crop pulls the crop in to the photo, and the result is still there after a
  restart.
- The Lens corrections panel names the lens it found (Sony FE 16-35mm f/2.8 GM) and what
  its profile corrects.

Found on the way, and fixed (it goes back to L10):
- A crop's "is it on the photo" test allowed 1% of the photo's height of slack, so a
  straightened or constrained crop could keep a sliver of empty corner (it showed as a
  chamfered corner in the app). The slack is now a fifth of a pixel per thousand.

Not checked:
- **A real architectural photograph.** Upright has only seen synthetic buildings; its
  thresholds for what counts as a clear line are untuned guesses.
- **Vignetting and chromatic aberration against a reference.** Only distortion was compared
  with the makers' corrections. Lensfun itself was never run for comparison.
- The Guided tool, the lens box, the sliders and the tick boxes by hand in the running app
  (the headless test drives them with real pointer events). Profile corrections switched on
  in the running app. The session's live checks were cut short: you were working in another
  window and both of us were sending input to Laika.
- Lightroom reading the new XMP fields.
- A RAW file with a profile through the whole app, and speed on large files.

Not done, and where it differs from Lightroom:
- **Above Fit, a corrected photo shows the preview enlarged**, not the original's pixels:
  the 1:1 tiles sit on the original's grid, which a bent photo no longer follows (as for a
  straightened crop since L10). The Detail panel's 1:1 preview shows the photo before the
  geometry. Exports are corrected at full size.
- **Upright is Laika's own.** Lightroom's Upright transform in a file is not read (it
  is in terms this pipeline can't use), and Lightroom doesn't read Laika's. The mode
  is written; the result is not shared. Sync copies what Upright worked out, not the mode
  to be worked out again on each photo. Presets don't carry Upright or Constrain crop.
- The manual sliders have Lightroom's names, ranges and signs, but how far each one goes is
  Laika's own (±100 on Vertical is a 30° tilt of an assumed 35 mm lens). The same for
  Defringe and its hue scales.
- **Camera JPEGs:** many cameras correct their lens in the JPEG already. A profile on such a
  file corrects twice; profile corrections are off until ticked. RAW files whose maker's
  correction macOS applies can't have it scaled or turned off here.
- A fisheye's profile corrects towards its own projection, not to straight lines.
- Empty canvas is black, and exports with it.
- A chosen lens is kept by an id made from its maker, model and crop factor: a database
  update that renames the lens loses the choice.
- The panel switches aren't written to XMP.

Original spec:

- **Problem:** The Lens corrections panel is a placeholder, and there is no perspective
  correction.
- **Deliver:**
  - Profile-based distortion and vignetting correction from lens identified in EXIF (L05),
    with manual Distortion and Vignetting sliders.
  - Remove chromatic aberration, and Defringe.
  - Transform: Upright (Auto, Level, Vertical, Full, Guided), plus manual Vertical,
    Horizontal, Rotate, Aspect, Scale and Offset, with Constrain Crop.
- **Done when:** A wide-angle architectural shot can be made vertical with Upright Vertical,
  and the crop constrains to the valid area. Choose and record the lens profile data source
  and its licence.
- **mkit:** `viewport` overlay (Guided Upright lines), `precision-slider`, `select`.
- **Touchpoints:** `imaging/develop.rs` (geometry stage shared with L10).

### [x] L22 — Profiles, calibration and effects

**Result: done 2026-10-05.** `cargo test` passes (232 tests). New ones:
- **the backlog's checks** (`imaging/develop.rs`): with the Vivid profile every slider is
  at rest and the photo has more colour; Amount 0 is the photo as it was and 50 is between;
  a black & white profile is grey with the Treatment untouched. A profile, calibration, a
  shaped Highlight-priority vignette and grain together, on a cropped photo, come out the
  same in a 1:1 tile as in the whole photo (within 2 levels) and in the 16-bit export
- **grain at every size** (`imaging/effects.rs`): a tile of the full-size photo carries the
  export's grain pixel for pixel; a quarter-size preview has the spread the export has when
  it is shrunk to a quarter (within the test's 0.65 to 1.5), and less than at full size
- grain follows its sliders (twice the Amount is twice the spread; larger Size is clumps;
  Roughness breaks them up; less in black and white tones; the same every time)
- the vignette at rest is exactly the one photos already had; Midpoint, Feather and
  Roundness shape it; the three styles darken differently and Highlights lets bright areas
  through in two of them
- profiles: every one has a table (but the default, which is the pipeline as it is, and the
  camera's, which is fitted); looks do what their names say; a camera rendering made from
  ours by a known curve and colour shift is found again; a table interpolates
- calibration: greys stay grey whatever the primaries do, a primary leans the way its Hue
  says and gets purer or paler with its Saturation; the shadow tint reaches dark tones only
- storage, sync, presets and XMP: the profile and its amount, the vignette's style and
  shape, grain, calibration and the two switches come back from the catalog and from XMP;
  a profile this build doesn't know reads as the default; a Lightroom preset with grain, a
  vignette style and calibration applies them and one with an Adobe profile says so
- the headless app test: a click on Browse opens the browser with a thumbnail for every
  profile and a note where the camera's would be; pointing at Vivid shows it on the photo
  and takes nothing, moving off puts the photo back; a click takes it as one history step
  with every slider where it was; Amount at 50 is between; a click on a star makes a
  favourite, lists it first and doesn't take the profile; a black & white profile leaves
  the Treatment at Color; the Effects and Calibration switches take their work away and
  Reset puts the sliders back

What was built:
- **Profiles** (`imaging/profile.rs`): a profile is a colour-to-colour table (33 points a
  side, read with trilinear interpolation) applied over everything the sliders have done,
  before the vignette and the grain. Each built-in look is written as ordinary develop
  settings (a tone curve, the mixer, saturation, a grade) and run through the pipeline's own
  colour stage to fill its table, so a profile can do what the panels can. 22 profiles in
  four groups; `Param::ProfileAmount` (0 to 200) blends from the photo to the look and past it.
- **Camera matching:** a RAW's embedded JPEG is read small when the file is decoded. The
  profile is fitted per photo between Laika's rendering and the camera's: a tone
  curve by rank, then a colour matrix by least squares held towards "leave it alone". It is
  only offered when the two can be compared and the fit is closer than the photo already is.
- **Effects** (`imaging/effects.rs`): the vignette's Midpoint, Roundness, Feather,
  Highlights and three styles; grain as value noise in the original's pixel coordinates,
  laid on after the geometry so no correction stretches it, with its strength reduced where
  one drawn pixel covers several grains.
- **Calibration** (`imaging/calibration.rs`): the three primaries as one matrix on the
  light before white balance, scaled so greys stay grey; the shadow tint on dark tones.
- **Panels** (`look_panels.rs`): the Profile row and browser, Effects (with a header switch
  and a Style box) and Calibration. 15 more parameters; Grain, Calibration and Profile groups
  in Copy, Sync, Auto Sync and New Preset, and the vignette's shape and style in its group.
  Favourite profiles are kept with the presets (`develop-presets.json`).
- **XMP:** `crs:PostCropVignetteMidpoint/Roundness/Feather/HighlightContrast/Style`,
  `GrainAmount/Size/Frequency`, `ShadowTint`, `RedHue/RedSaturation` and the same for green
  and blue. The profile and its amount go under `Profile` and `ProfileAmount` in Laika's private
  XMP namespace.
- mkit: nothing changed. The browser is a wrapping grid of the app's own tiles: with 22
  profiles there was nothing for `virtual-list` to do, and mkit has no grid (K4).

Checked against real RAW files (eight from earlier sessions; `RAW_SAMPLES=<dir> cargo test
camera_profiles_on_real_files -- --ignored --nocapture`):
- The camera's profile brings every file it is offered for closer to its camera's own
  rendering, as the median colour difference (ΔE00) from it: Fujifilm 7.7 to 4.1 (that
  camera was set to muted colour, and the match follows it), Panasonic 1.9 to 1.1, Canon
  2.2 to 1.7, Sony 3.7 to 3.5, Olympus 1.8 to 1.7, Pentax 1.1 to 1.0.
- The Nikon file is offered none: the fit was rejected, and I did not look into which of
  its checks turned it down.
- The fit takes about 4 ms a photo.

Checked in the app (a scratch catalog, a real Sony RAW, the window parked off-screen so as
not to take your focus):
- The Profile row shows in Basic; Browse opens the browser with the photo under every
  profile, the camera's among them.
- With the camera's profile, a Highlight-priority vignette and grain set, the photo shows
  them and the row shows Camera with its Amount slider.
- The Effects and Calibration panels lay out as intended.

Not checked:
- Clicking a thumbnail, pointing at one and the star in the running app. Thumbnails aren't
  reachable by the accessibility route used for the off-screen check; the headless test
  drives them with real pointer events.
- Grain by eye at 1:1 and in an exported file. The export is covered by tests only.
- The looks on a range of real photographs: they were tuned by reasoning, not by eye.
- Lightroom reading the new XMP fields.

Not done, and where it differs from Lightroom:
- **The profiles are Laika's own.** There are no Adobe profiles and no per-camera
  picture styles (Standard, Vivid, Portrait as each maker defines them): camera matching is
  one profile, fitted to the JPEG the camera embedded, so it follows whatever style the
  camera was set to. A Lightroom file's or preset's profile isn't read.
- A profile is applied after the sliders, as Camera Raw's creative profiles are, not before
  them as its camera profiles are.
- **Process version** is a line of text. There is one pipeline, so there is nothing to
  choose; no version is stored with a photo yet.
- A photo's vignette starts in the Paint overlay style, because that is what the vignette
  was before it had styles and existing photos must not change. Lightroom's starts in
  Highlight priority.
- The vignette's and the grain's strengths, the calibration's reach and the looks are
  Laika's own; the sliders have Lightroom's names, ranges and directions.
- Grain is one grain for all three channels, and the same pattern on every photo.
- The camera-matching fit is a global one: it can't follow what a camera does locally
  (dynamic-range optimisers, its own noise reduction).
- The Effects and Calibration switches aren't written to XMP.

Original spec:

- **Problem:** There is no camera profile choice; Effects has only post-crop vignetting.
- **Deliver:**
  - A profile browser: Adobe-equivalent and camera-matching looks, monochrome, artistic;
    favourites; amount.
  - A Calibration panel (shadow tint, RGB primaries hue and saturation) and process version.
  - Effects: vignette style, midpoint, roundness, feather, highlights; grain amount, size,
    roughness.
- **Done when:** Switching profiles changes the base look without moving any slider, and grain
  scales correctly between the preview and a full-resolution export.
- **mkit:** `virtual-list` or grid for the profile browser, `precision-slider`, `select`.
- **Touchpoints:** `imaging/develop.rs`, `develop.rs` (Effects section).

### [x] L23 — White balance picker and targeted adjustment

**Result: done 2026-10-05.** `cargo test` passes (241 tests); mkit's Viewport passes its own
11. New ones:
- **the backlog's checks** (`imaging/white.rs`): a click on an 18% grey card with a little
  noise on it, in a photo balanced for the wrong light, leaves the card within ΔE 2000 of 2
  from grey. Five casts each for a RAW (linear) and an 8-bit photo, with the 3 × 3 and the
  5 × 5 sample; the values are whole slider steps. In the headless app test Escape puts the
  tool away with the settings and the history as they were
- the sample follows the geometry: with a crop, a straighten and a lens distortion on, a
  click where the card lands in the developed photo still reads the card; off the photo
  there is nothing to sample
- the pick allows for Calibration (without that the card is left coloured); clipped and
  nearly black samples are refused; a light the sliders can't reach goes as far as they do
- the colour maths (`imaging/color.rs`): a light is found again from its colour (the
  inverse of the Temp and Tint model), and the white balance found for a grey shot under
  any light makes it grey
- Auto: on a scene with greys and every hue, a cast is taken off (the card ends under ΔE 4
  and under a third of what it was) and a balanced photo stays within 3 steps; a black
  photo gets no answer
- the headless app test: W shows the picker's bar and turns on the viewport's pointer
  reports; over a spot the loupe has the 121 pixels around it, the block's colour and a
  Kelvin and Tint, and the Navigator previews the result with nothing edited; the bar's
  3 × 3 takes; off the photo there is no readout; the pipette in Basic opens it too; a click
  makes the spot grey (within 3 levels) as one "White balance" step, dismisses the tool and
  doesn't zoom; with Auto dismiss off the tool stays and the loupe shows the photo as the
  click left it; R takes the picker's place and W takes the crop tool's; ⇧⌘U is one "White
  balance: Auto" step that moves only Temp and Tint, and ⌘U is Auto tone
- mkit (`registry/viewport`): pointer reports carry the right world and canvas coordinates
  and don't pan; a release outside the canvas still arrives; Space-drag and the wheel work
  with reports on; nothing is reported when off; the overlay is painted after the scene
  with the tracked pointer

What was built:
- **The picker** (`white_picker.rs`): W, or the pipette beside the White balance menu.
  Under the pointer it averages the photo's own light (before white balance, in linear
  light) over a 3 × 3 or 5 × 5 block of the pixels on show, found on the source through
  the crop, straighten and lens geometry. A loupe beside the pointer shows 11 × 11 pixels,
  the block outlined, its colour in percent and the Temp and Tint a click would set; the
  Navigator shows the photo as it would become. A click sets Temp and Tint as one history
  step. The bar under the photo has the sample size, Auto dismiss and Done; both options
  are remembered with the catalog. Escape, W and Done put the tool away without an edit.
- **The answer** (`imaging/color.rs`, `neutralising`): white balance here is a Bradford
  adaptation, a scale for each cone, so the light a colour must have come from to be grey
  is read off directly and turned back into a temperature and tint on the locus. A few
  Newton steps settle it where a slider's end cuts it short, and the greyest of the four
  whole-step neighbours is taken.
- **Auto white balance** (`imaging/white.rs`, `auto`; ⇧⌘U and Auto in the menu): each
  small block of the photo is a point (red and blue against green); the estimate starts at
  grey as shot and moves to the middle of the points near it, looking more narrowly each
  time, so colours far from grey never count. Only when under 4% of the photo is near grey
  does it look at everything first. About 3 ms a photo.
- **Shortcuts** follow Lightroom: ⇧⌘U is now Auto white balance and Auto tone moved to ⌘U.
- **mkit** (K5, spec first): `Viewport::pointer_events` / `set_pointer_events` emit
  `PointerInput` (phase, world and canvas coordinates, whether on the content, modifiers)
  in place of the primary-drag pan; `Viewport::overlay` paints over the scene and guides
  and under the rulers, with the window and app at hand so it can draw text. The picker
  uses both: there is no pointer-catching layer over the photo, so the wheel and trackpad
  still zoom and scroll with the tool on. Spec, tests, book chapter and the generated
  mirror are updated; the 24 screenshot baselines still match.

Checked against real RAW files:
- **A real colour chart** (the Panasonic sample, a ColorChecker; `CHART=<file>
  CHART_AT=<x>,<y> cargo test a_click_on_a_real_grey_patch -- --ignored --nocapture`):
  three of its grey patches are ΔE 6.6 to 7.2 from grey as shot and 0.13 to 0.22 after a
  click on them, with either sample size.
- **Auto** on the eight samples (`RAW_SAMPLES=<dir> cargo test auto_on_real_files --
  --ignored --nocapture`): five stay within 7 steps of as shot. The chart photo moves from
  5290 K to 6900 K, which leaves those grey patches ΔE 0.8 to 4.6 from grey instead of
  about 7. A tungsten-lit interior goes from 3690 K to 2510 K (its cream walls come out
  white), and a concrete wall from 4880 K to 4120 K.

Checked in the app (a scratch catalog, the chart photo, the window parked off-screen so as
not to take your focus):
- The pipette turns the tool on and the bar replaces the rating strip.
- A real press on the chart's mid-grey patch set 6540 K, Tint +14 (the same as the test
  finds there) as one history step, the menu read Custom, the patches came out grey, the
  zoom stayed at Fit, and with Auto dismiss off the tool stayed. The catalog had it saved.
- The loupe and the Navigator preview, with the pointer's place supplied by a temporary
  hook (since removed): the loupe draws over the photo beside the pointer, grid, outline
  and both lines of text legible, and flips to the other side at the photo's corner.

Not checked:
- The loupe following a real pointer, and Escape and W from a real keyboard. A background
  window gets no hover, so those rest on the headless test, which drives real pointer
  and key events through the same handlers.
- The crosshair cursor over the photo (a screenshot doesn't show the cursor).
- Auto on JPEGs from a camera, and on more than these eight RAW files.
- Lightroom reading the result: it is written as before (`crs:WhiteBalance` Custom with
  Temperature and Tint), which L05 checked.

Not done, and where it differs from Lightroom:
- **"Targeted adjustment" in this item's title has no deliverable of its own:** the tone
  curve's and the mixer's tools exist (L17, L18), and this item's Deliver lists only the
  picker and Auto.
- After Auto the White balance menu reads Custom, not Auto: a photo stores Temp and Tint,
  not how they were arrived at.
- The sample is a block of the pixels on show (the develop preview), so at 1:1 a 5 × 5
  block covers more than 5 × 5 of the original's pixels. Lightroom's loupe has a Scale
  slider and a Show Loupe option; here the loupe is always 11 × 11 and always shown.
- Auto goes by the photo's own colours, and a photo that is one colour all over is pulled
  towards grey. It applies to the active photo, as Auto tone does.
- For photos without an As-shot white (JPEG), the Temp slider has less room towards hotter
  light than its scale suggests: the model of the light ends at 25 000 K, which Temp +71
  reaches from the assumed 5500 K. A strong blue cast on a JPEG is brought as near to grey
  as that allows. (The slider was already like this.)
- mkit: the overlay is set when the Viewport is built, so the loupe's viewport repaints on
  every pointer move over it even with the tool off; a setter is listed in the spec's open
  questions, with the new public names, for review.

Original spec:

- **Problem:** The white balance picker (W) is disabled.
- **Deliver:** An eyedropper that samples a 3×3 or 5×5 average under the cursor, shows a loupe
  of the sampled neighbourhood and the resulting Temp/Tint before you click, and sets white
  balance in one history step. Auto white balance (⇧⌘U).
- **Done when:** Clicking a grey card neutralizes it within ΔE 2. Escape cancels the tool
  without an edit.
- **mkit:** `viewport` overlay and pointer events in world coordinates (**K5**).
- **Touchpoints:** `develop.rs` (`wb-picker`), `app.rs` (`Loupe`).

### [x] L24 — Reference view and soft proofing

**Result: done 2026-10-05.** `cargo test` passes (312 tests). Soft proofing starts from sRGB
and shows for an sRGB display, because colour management (L29) is not built: see "Not done".
New ones:
- **the backlog's checks.** For the printer profile every Mac has (Generic CMYK), the
  warning paints a saturated blue and leaves a grey, a white and a black as proofed, with the
  histogram and the values read under the pointer still the proof's (`soft_proof.rs`). A
  proof copy is a virtual copy of the same file carrying the profile, intent and simulation,
  named after the profile, and comes back from the database with them (`catalog.rs`,
  `db.rs`). Both again in the headless app test: ⇧S marks part of a photo pushed to full
  saturation and not all of it, and the panel's Create proof copy button makes the tagged
  copy, which is then read back from the catalog file
- the engine (`imaging/proof.rs`, 25): pure blue and green are outside the printer's gamut
  and greys, skin and muted colours inside it; about three fifths of a sweep of sRGB is
  outside; the warning paints exactly what `out_of_gamut` says; without simulation white and
  black stay exactly white and black and greys neutral; in-gamut colours barely move under
  Relative; simulating paper lifts black and tints the paper; the two intents differ out of
  gamut; sRGB proofs to itself and Display P3, Adobe RGB and ROMM hold all of it; a
  narrower RGB space doesn't hold sRGB's red; a grey profile shows the photo in grey and
  marks nothing; effect profiles are not offered; a damaged file is refused in plain words
- the app test's soft proofing section: S looks for profiles and offers sRGB, against which
  the photo is unchanged (within 2 levels); the printer's profile changes it; ⇧S on and off;
  Relative with paper simulated puts the photo on the paper's colour and sets the panel's
  controls; a proof copy keeps its own setup while other photos follow the last choice; a
  change made on the copy is stored on the copy; a file that isn't a profile is refused; S
  again leaves the photo plain
- the app test's reference section: ⇧R splits the loupe and says how to pin a photo; a
  thumbnail's menu pins one; it stays while the active photo changes and the keys still
  rate the active one; a thumbnail dragged from the filmstrip takes its place; the divider
  drags; one above the other; what the catalog stores; a reference removed from the catalog
  is no reference; ⇧R again makes the loupe whole

What was built:
- **Reference view** (`reference.rs`): an mkit SplitPane over Develop's loupe, the
  reference in one panel and the loupe (viewport, tools and overlays, unchanged) in the
  other. Set by dragging from the filmstrip or from a thumbnail's menu; side by side or one
  above the other; the view, its photo and the divider's place are kept with the catalog.
- **The proof engine** (`imaging/proof.rs`, by a subagent, its tests re-run here): for a
  profile, an intent and whether paper is simulated it builds a 33³ table over sRGB holding
  the print's colour and how far outside the gamut the colour started; proofing a preview
  is then a table lookup (7–9 ms for 2048 × 1365 in a debug build on a busy machine).
  - `moxcms` (already in the build through the `image` crate; nothing was downloaded)
    reads the profile. Its curves, tables and matrices are evaluated here, because moxcms
    has no black point compensation or absolute colorimetry.
  - Both intents get black point compensation. Without simulation the return leg is scaled
    so the print's white and black are the display's; with it, the colour is scaled by the
    profile's media white and black is left as weak as the ink is.
  - Out of gamut: for a table profile, a colour that a trip to the device and back moves by
    over 5 ΔE more than a second trip moves it; for a matrix profile, a linear channel
    outside 0–1. LittleCMS's ratio rule was tried and passed saturated reds as printable.
  - Checked against LittleCMS: simulated proofs within 5 levels at worst, mostly 1–2;
    black's inks within 0.5%.
- **In the app** (`soft_proof.rs`): the panel (mkit Select, SegmentedControl, Checkbox,
  Button), the note over the loupe, the paper's colour around the photo, the proof applied
  to the preview and to the full-resolution tiles, and the table built off the main thread
  once per setup.
- **Proof copies:** `photos.proof` (schema 9) holds the tag as JSON. The copy's history
  starts with "Proof copy", and its filmstrip badge reads "Proof".

Checked in the app (a scratch catalog with three generated photos; the window parked
off-screen):
- Reference view: the split, the empty half's instructions, a real drag of a filmstrip
  thumbnail onto it ("Reference ramp.jpg"), and both the view and its photo back after a
  restart.
- Soft proofing: the panel and "Proof preview sRGB IEC61966-2.1"; Generic CMYK chosen from
  the Select's list (the photo dulls, the histogram follows); the warning marking the
  saturated band of a hue sweep but not its pale end, nor the yellow and cyan a press does
  print; Create proof copy (the badge, the history step, the toast, and the row in the
  catalog file); Relative with paper simulated, which turns the surround the paper's grey
  cream and is stored on the copy.

Not checked:
- **A real printer's or paper's profile.** This Mac has none: Generic CMYK is the only
  output profile with tables. Inkjet paper profiles (RGB with tables), version 4 table
  profiles and anything under /Library/Printers are covered by synthetic tests only.
- **Against Lightroom or a print.** The engine was compared with LittleCMS, and the
  comparison of Relative without simulation predates the last change to it (white and
  black made exact).
- "Other…", which opens the system's file picker; the headless test calls what the picker
  hands its answer to. The keys ⇧R, S and ⇧S and the right-click menu in the running app
  (pressed in the headless test; the buttons were used live). One above the other, live.
- Zoomed in while proofing: the tiles take the same proof, but that path ran in no test.

Not done, and where it differs from Lightroom:
- **The proof is sRGB in and sRGB out.** The pipeline has no wide working space and does
  not know the display's profile (L29), so colours a wide-gamut photo would have are never
  there to be marked, a print colour outside sRGB is clipped on the way back, and on a
  wide-gamut display the proof looks more saturated than the print. Nothing is ever out of
  gamut for Display P3, Adobe RGB or ROMM for the same reason.
- **No monitor gamut warning**, only the destination's, and it shares red with highlight
  clipping. Clipping is judged on the proof, so a simulated paper white never reads as
  clipped.
- Editing a photo that isn't a proof copy doesn't ask whether to make one.
- The reference shows fitted to its half: it doesn't zoom or pan with the active photo, and
  it is never soft proofed. There is no lock; the reference simply stays until changed.
- The Before view is not proofed. The Navigator shows the proof, marks included.
- Export doesn't use the proof's profile: the output colour space is L29's.
- Display profiles are listed among the destinations (they are valid ones), under the names
  macOS gave them ("HDMI1").

Original spec:

- **Problem:** Matching a set to a hero frame or preparing for print has no support.
- **Deliver:** A reference view (⇧R) that pins a reference photo beside the active one.
  Soft proofing (S) with an output ICC profile, rendering intent, simulate paper and ink, a
  destination gamut warning, and Create Proof Copy.
- **Done when:** A gamut warning highlights out-of-gamut pixels for a printer profile, and a
  proof copy is a virtual copy (L15) tagged with its profile.
- **mkit:** `split-pane`, `select`.
- **Touchpoints:** `develop.rs` (loupe area), colour management from L29.

### [x] L25 — Edit in external editor and round trip

**Result: done 2026-10-05**, with two parts of the spec not met: no PSD, and no stack (see
"Not done"). `cargo test` passes (319 tests). The round trip was run in the app with a
script standing in for the editor, not with Pixelmator Pro itself (see "Not checked").
New ones:
- **the backlog's check**, in the headless app test: ⌘E, the dialog's Edit button, and a
  16-bit TIFF is beside the original and in the grid as a photo of its own; the "editor"
  then saves over it (black and white, half the size) and after two looks the grid's
  thumbnail is the black and white one, the photo's size is the new one, and the catalog
  has no more photos than before. In Develop the loupe follows the next save the same way
- noticing a save (`external.rs`): a file is taken as saved when it has changed and then
  is the same at the next look, so a half-written file is never read; a file replaced
  rather than rewritten; a change that is undone; what the catalog stores, and a save made
  while it was closed
- names (`name-Edit.tif`, `-Edit-2`, an edit of an edit, names claimed by other photos in
  the same hand-over); the known editors found in Applications folders, one level down
  too; an application opened with `open -a` and a command run with the files; the options
  stored and restored; a RAW's own file never offered
- the catalog's edit copy: its own file, the original's capture time and metadata, the
  original's collections, no adjustments, one history step naming the editor
- the rest of the app test: "Edit in Retouch…" in the thumbnail's menu; the original file
  handed over (nothing added, the original watched); a copy of the file (the same bytes);
  two photos sent together as one command with the next free names, 8 bits; the watch list
  restored without the photos that have gone; a sample photo offered only the rendering;
  Cancel opening nothing

What was built:
- **The hand-off** (`external.rs`, `edit_in.rs`): the dialog (mkit Dialog with Select and
  SegmentedControl), the files written in the background through export's own rendering
  (so the TIFF carries the photo's metadata and colour profile), the copy added to the
  catalog and selected, and all the files opened in the editor with one command.
- **The way back:** the handed-over files are looked at every 1.5 s, and at once when
  Laika's window comes forward again. A saved file drops its thumbnail (in memory
  and in the disk cache), large preview, smart preview, loupe source, Before, Detail
  preview and zoom tiles, and its size is read again. Every virtual copy of the file
  follows. The list moves with a folder that is renamed or moved in the Folders panel.
- The editor and options are in the app's preferences; the watch list is in the catalog.
- An "Edit in…" button in the header, since there is no menu bar yet (L49).

Checked in the app (a scratch catalog; `LAIKA_EDITOR` pointing at a script that
waits four seconds and then mirrors the file with `sips`; the window parked off-screen):
- The dialog: the editor, "A copy with Laika adjustments", 16 bits, sRGB.
- Edit: `hues-Edit.tif` appeared in the grid, selected, with "Opened 1 photo in retouch".
- A few seconds after the script saved, the grid's thumbnail was the mirrored one, with no
  import. The catalog file had the saved file's size and the watch list.

Not checked:
- **Pixelmator Pro, Photoshop or any real editor.** Opening one would have taken over the
  screen, and its Save dialog can't be driven. What a real editor does differently from the
  script (saving through a temporary file, or asking to keep the TIFF format) is covered
  only by the unit test of a file that disappears and comes back.
- "Other…", which opens the system's file picker, and the thumbnail's right-click menu in
  the running app (the menu item is checked in the headless test).
- Zoomed in at the moment of a save: the tiles' cache now goes by the file's date, but no
  test renders a tile across a save.
- An editor that takes minutes over one save of a very large file: a look every 1.5 s
  would read it only once it has stopped growing, but that was tried on small files.

Not done, and where it differs from Lightroom:
- **No PSD.** There is no PSD writer here; the copy is always a TIFF. (A PSD an editor
  saves beside it is not picked up: only the file handed over is watched.)
- **Not stacked with its original:** stacks are L35. The copy takes the original's capture
  time, so it sorts next to it, and joins its collections.
- If the editor saves under another name or as its own format (Pixelmator Pro offers
  `.pxd`), nothing comes back: the TIFF is what is watched.
- Only files handed to an editor are watched, not every file in the catalog.
- The original file can be handed over, as in Lightroom; what the editor saves then
  replaces it for good, and the dialog says so.
- No resolution or compression settings for the TIFF, and no second editor preset.
- A photo's embedded metadata changed by the editor is not read back by this (Read
  metadata from file does that, L05).

Original spec:

- **Problem:** No hand-off to Photoshop, Pixelmator or Affinity.
- **Deliver:** Edit In (⌘E) with a configurable external editor. Render a 16-bit TIFF or PSD
  with settings applied, add the result to the catalog stacked with its original (L35), and
  re-read it when the editor saves.
- **Done when:** Editing in Pixelmator Pro and saving shows the updated file in the grid
  without re-importing.
- **mkit:** `dialog` (edit-a-copy options).
- **Touchpoints:** `app.rs`, `catalog.rs`.

### [x] L26 — Masking: brush, linear and radial gradients

**Result: done 2026-10-06.** `cargo test` passes (357 tests); mkit's LayerPanel passes its own
18. A masked photo is developed on the CPU: the GPU pipeline (L28) leaves it alone.
New ones:
- **the backlog's check**, twice over. In the pipeline's own tests: a radial mask (+1 stop),
  a linear gradient (−1 stop and bluer) and a brushed mask (more saturation) each change the
  pixels deep inside them, both show where two overlap, and a pixel outside all three is
  byte for byte the unmasked develop; a photo whose history has three steps with different
  masks and a snapshot with a fourth comes back from a database file with every one of them
  (the test rewrites the stored ids to ones the process has never seen, so they can only
  resolve from the file); and the full-size 16-bit develop and `export::render` at
  4800 × 3200 put each mask where the preview shows it, as shot and cropped, straightened
  and bent by a lens correction and a perspective transform (a mask moved by 5% of the frame
  fails the same test). In the headless app test the three are drawn with real drags on the
  loupe, then checked on the loupe's pixels, through ⌘Z and ⇧⌘Z, in the catalog file, and in
  a full-size export compared with the loupe at the same four places
- the mask maths (`imaging/masks.rs`, 19): add, subtract, intersect and both inverts; a
  radial's angle and feather; a linear gradient's direction; circles staying circles on a
  3:2 photo; a dab's soft edge; flow building up to the density and no further; erase; a
  stroke painted in two halves equal to one painted whole; auto mask not spilling over an
  edge; the handle of an empty set, of equal sets and of a set let go; JSON, also malformed
- the pipeline (8): masks that are off or empty change no byte; a mask over everything does
  what the slider of the same name does; local Temp warms a RAW and a JPEG alike; the
  overlay; tiles agree with the preview to one level; the GPU leaves a masked photo alone
- storage (3): twenty strokes over twenty history steps are stored once (33 KB)
- the tool (`masking.rs`, `masks_panel.rs`, 5): the handles of each gradient and what
  dragging each does; where a new component goes; the list's rows
- the rest of the app test: ⇧W; a gradient's handle dragged (one history step) and a press
  off the handles changing nothing; a brush subtracting from a radial mask; the eraser, and
  auto mask giving every dab a colour; O tinting the brushed part; Invert, Duplicate, the
  list's eye and Delete (a component, then the mask with its last one); a virtual copy
  taking the masks and then owning them; Esc dropping a waiting gradient, then the tool
- masks staying out of the comparison with a file's XMP (a digest stored before there were
  masks still matches), and surviving a read of the file's settings
- mkit `layer-panel` (11 new): a group's eye and Space on it, `lockable(false)`, the detail

What was built:
- **The model and the maths** (`imaging/masks.rs`, by a subagent, its tests re-run here).
  `Settings` stays a plain copyable value: it gained one field, a handle to an interned set
  of masks whose id is a hash of its content, so equal masks compare equal and history,
  snapshots, virtual copies and background jobs carry them without change. Positions are
  fractions of the photo before any geometry, so a mask stays on what it was drawn on.
- **The pipeline:** each pixel is developed once, with its own parameters. Exposure, temp
  and tint multiply into the light (two overlapping −1 stop masks make −2); contrast,
  highlights, shadows, whites, blacks, texture, clarity, dehaze and saturation add to the
  photo's own by the mask's weight. Local sharpness and noise act on the fine detail band
  Texture uses. A photo without masks runs the loop it ran before, byte for byte.
- **The brush:** a component's strokes are drawn once into a 1024-pixel coverage map and
  read from it, so the cost per pixel doesn't grow with the strokes; while a stroke is
  being painted only its new dabs are added.
- **Storage:** `photos.masks` (schema 10) holds each stroke once and each set of masks the
  row's settings, history and snapshots refer to; the settings name their set by id.
- **The tool** (`masking.rs`, `masks_panel.rs`): the panel (mkit LayerPanel, SegmentedControl,
  PrecisionSlider, Checkbox, Button), the pointer on the photo through the viewport's
  pointer events (so the wheel still zooms), handles and the brush's outline in the
  viewport's overlay layer, and the overlay tint baked into the develop.
- Copy and Sync settings have a **Masks** group. Presets don't hold masks.
- **mkit** (K16, spec first, by a subagent): `LayerNode::with_visibility` for groups,
  `LayerPanel::lockable`, `LayerNode::with_detail`; spec, tests, conformance, book chapter
  and the generated mirror updated; all 36 screenshot baselines still match.

Measured (debug build with the crate optimised, 1800 × 1200, a busy machine): a develop
without masks 18–21 ms; with a radial, a linear and a brushed mask 33–45 ms; with twenty
strokes of a hundred dabs 66–80 ms the first time and 37–54 ms after.

Checked in the app (a scratch catalog, two generated photos, the window parked off-screen):
- The panel as it opens; a radial gradient drawn with a real drag, with its red overlay,
  its outline, the inner line where the feather begins and its three handles; "Mask 1" and
  "Radial gradient · Add" in the list; the history step.
- A brush stroke painted with a real drag as a second mask, its overlay, the brush's
  sliders, and the row in the catalog file.

Not checked:
- **Real photos.** Everything ran on synthetic scenes: a real face, a real sky, and above
  all **auto mask**, whose colour thresholds are a guess that no photograph has tried.
- In the running app: the local sliders, the handles, the linear gradient, subtract and
  intersect, the eye and the list's drag to reorder (all driven in the headless test, the
  reorder only through the function behind it), and the brush's outline under a real
  pointer.
- Zoomed-in painting: tiles agree with the preview in a test, but nothing painted at 1:1.
- A release build's timings, and whether the no-mask develop is any slower than before
  (the output is identical; interleaved timings differed by 1–4%, within the noise).

Not done, and where it differs from Lightroom:
- **Not on the GPU:** any photo with masks takes the CPU path.
- **Local sharpness and noise are not the Detail panel's:** one radius, no Detail or
  Masking sliders, no colour noise reduction.
- A hard-edged brush is soft by about a pixel and a half of the 1024-pixel map, which is
  several pixels of a full-size export.
- No colour or luminance range masks and nothing that finds a subject or a sky (L27); no
  Amount slider, no Hue, no local curve; masks can't be renamed; a component can't be
  moved to another mask; the brush has one set of settings, not Lightroom's A and B.
- A component's eye in the list does nothing: only a whole mask can be switched off (K16).
- Masks are not written to XMP sidecars and don't come from Lightroom's.
- `gradient-editor` was not used: it edits colour stops, not gradients on a photo. The
  tool strip's buttons are still IconButtons (K6).

Original spec:

- **Problem:** Masking is disabled. Local adjustments are central to modern Lightroom editing.
- **Deliver:** A Masks panel listing masks and their components, with Add, Subtract and
  Intersect. Brush (size, feather, flow, density, auto mask, erase), Linear gradient and
  Radial gradient, each with its own set of local sliders (exposure, contrast, highlights,
  shadows, whites, blacks, temp, tint, texture, clarity, dehaze, saturation, sharpness,
  noise, and so on). Include an overlay colour and opacity, show/hide (O), and duplicate and
  invert.
- **Done when:** A radial mask on a face, a linear sky gradient and a brushed edit combine,
  survive history and restart, and export correctly at full resolution.
- **mkit:** `layer-panel` (mask list), `gradient-editor` (where it fits), `viewport` overlays
  and handles (**K5**), **K6**.
- **Touchpoints:** `develop.rs` (`Mask` tool), `imaging/develop.rs` (local adjustment stage).

### [ ] L27 — AI masks: subject, sky, background, people, objects

**Progress 2026-10-06: built, but not done.** Everything in "Deliver" is in the app and
`cargo test` passes (391 tests). The item stays open on its own check: **Select Sky needed no
brushing on 16 of 23 landscapes (70%), under the 15 of 20 (75%) asked for**, on weak evidence
(below), and the parts of a person have never seen a real face. No model was downloaded:
closing the sky check properly needs a sky segmentation model and a set of real landscapes,
and both are downloads that are the owner's to approve.

What was built:
- **Select** in the Masks panel: Subject, Sky, Background, Object (a box dragged on the
  photo) and People (whole, face, skin, hair, eyes, lips). Each makes a mask component like
  any other (add, subtract, intersect, invert, its own sliders), there at once and filled
  in when the search, in the background, comes back.
- **The detectors** (`imaging/detect.rs`, by a subagent, its 22 tests re-run here):
  - Subject, Background, Object and People use the models macOS ships in Vision
    (`VNGenerateForegroundInstanceMaskRequest`, `VNGeneratePersonSegmentationRequest`,
    `VNDetectFaceLandmarksRequest`), called at run time through `objc2`, on the photo's own
    pixels. There is nothing to license and nothing leaves the Mac.
  - Face, eyes and lips are Vision's landmarks filled in; **skin and hair are colour rules**
    built on the face that was found, not models.
  - **Sky is a classical detector written here** (colour, smoothness and height, a skyline
    found column by column, snapped to edges), because macOS has no public sky model.
  - Object falls back to a colour cut inside the box when Vision sees nothing there.
- **Range** components (`imaging/masks.rs`, by a subagent): luminance, colour (clicked on
  the photo; distance in Oklab) and depth, the last from the depth map a file carries
  (`depth_in`, for Portrait-mode photos).
- **Kept and reused:** maps are stored once in the catalog (schema 11: `mask_maps` as PNG,
  2–22 KB each, and `detections` by photo and thing). A thing is found once for a photo's
  file as it stands; a mask pasted or synced to another photo finds its thing again there,
  and so does a file another app has saved over (L25). "Find again" asks afresh.
- The first search in a process waits for macOS to load a model, so the Masks panel asks
  for one in the background as it opens.

The checks, as far as this machine allows:
- **Sky on landscapes: 16 of 23 need no brushing, 6 a small fix, 1 wrong.** The only real
  landscapes available offline are macOS's desktop-picture thumbnails: 356 px, one house
  style, twelve of them light and dark versions of the same six scenes, none with trees or
  buildings against the sky. Judged by eye by the subagent; I looked at the first sheet and
  agree with its verdicts. On the one real 1800 px outdoor photo here (bare branches
  against a white sky) it is wrong. It also takes pale walls and smooth water at the top of
  a frame for sky: of the photos with no sky, about half were given some.
- **Under 2 s:** warm, every kind takes 40–250 ms on an M1 Max at 1800 px (debug build).
  The very first Vision call on a Mac that has not cached its models took 3.8 s once.
- **Reused across sessions:** a database test empties memory and resolves the map and the
  finding from the file; in the app, a catalog holding a found subject and a found sky was
  inspected after quitting (two maps, two findings).
- In the headless app test (stand-in detectors that know where things are): the sky found
  once and its map reused, its sliders changing only the sky, the subject intersected with
  a luminance range, a colour picked by a click and picked again, an object by a dragged
  box, "no people" said once and not searched for again until Find again, undo and the
  catalog holding the maps, and the same masks on another photo found for that photo.

Checked in the app (a scratch catalog; a RAW sample and two system landscapes):
- The panel's Select and Range rows. Select Subject on the RAW: "looking…", then the bag
  tinted and "Found for this photo". Select Sky on a landscape: the sky down to the
  ridgeline, at once.

Not checked:
- **People and their parts on a real person.** No permitted image contains one; the tests
  use a drawn face (which Vision does accept).
- Object, People, the range sliders and Depth in the running app; a real file with a depth
  map (the reader is tested on files written through ImageIO).
- Colour range tolerance and the sky detector on real photos beyond the above.
- A Mac without these Vision classes (it should answer "can't look for this", by
  construction only).

Not done:
- **The sky check.** A learned sky model would be the way; see above.
- "Objects (brush…)": only the box, not brushing over an object.
- An export of a photo whose found mask has not been found yet (pasted to a photo never
  opened since) leaves that mask out; nothing warns.
- Maps are never removed from a catalog once stored.

Original spec:

- **Problem:** Lightroom's selection masks remove most manual brushing.
- **Deliver:** Select Subject, Select Sky, Background, Objects (brush or box around an object)
  and People with face, skin, hair, eyes and lips parts. Run models locally (Core ML or ONNX)
  and cache masks per photo version. Add Range masks for colour, luminance and depth, and
  update masks when the photo changes.
- **Done when:** Select Sky on 20 landscape samples produces masks that need no brushing on
  at least 15. Masks compute in under 2 s on Apple Silicon and are reused across sessions.
- **mkit:** none beyond L26.
- **Touchpoints:** new `imaging/masks` module; licence review for models.

### [ ] L28 — GPU develop pipeline

**Progress 2026-10-05: two of the three checks hold; the export one does not.** `cargo test`
passes (255 tests). Measured on an M1 Max (not an M1), with real RAW files of 16 to 26 MP
(none of 45 MP was to hand).

The three checks:
- **GPU and CPU within 1/255 on the test set: yes.** Four photos (three 8-bit scenes and one
  RAW-like, linear with light past white) under 27 settings, each stage alone and then
  together: 104 million channel values compared at 8 bits, 3,086 differ, none by more than
  one level; at 16 bits none by more than 257 of 65535. The test also fails if more than
  0.2% of a photo's values differ, which is what a slightly wrong constant looks like (a
  Whites strength of 0.21 for 0.2 passed the one-level bound and is caught by this one).
- **A Basic slider at 60 fps at Fit: probably, not shown on an M1.** In a release build, a
  drag on a Basic slider of a 20 MP RAW delivered 21 changes in 0.37 s and every one was
  developed and handed to the window, each in about 6 ms (5 ms for the photo on the GPU, the
  rest the filmstrip thumbnail). With the GPU off the same drag took 19 to 25 ms a develop
  and fell behind the pointer. The Fit view is the 1800 px preview whatever the original's
  size. Not measured: frames actually reaching the screen (the test window was in the
  background), a plain M1, and a debug build keeps up only to about 24 a second.
- **Full-size export 5× faster than the CPU path: no.** Developing an export on the GPU is
  slower than on the CPU, and the export as a whole is 1.5× to 3× faster than it was, for
  reasons that have nothing to do with the GPU. See "What the timings said".

What was built:
- **The GPU pipeline** (`imaging/gpu.rs`, `gpu/core.wgsl`, `gpu/geometry.wgsl`; wgpu 29 on
  Metal): `gpu::develop` and `gpu::develop16` give what `imaging::develop` and `develop16`
  give. The first pass is the per-pixel pipeline in float (white balance and calibration,
  lens vignetting, defringe, the detail maps, tone, presence, the tone curve, mixer and B&W
  mix, vibrance and saturation, the grade, the profile's table, the vignette in its three
  styles); the second is the geometry (crop, straighten, transform, change of radius,
  chromatic aberration) and the grain. Lookup tables are built by the code the CPU pipeline
  uses and sent as one buffer. A photo's pixels and maps are uploaded once and kept with it,
  so an edit is one dispatch and one read back.
- **The CPU pipeline is the reference** and is unchanged in what it computes. It still does
  exports, tiles, thumbnails, the Detail pane and the sharpening mask, and takes over when
  there is no GPU, when `LAIKA_GPU=off`, or for good once the GPU refuses a pass.
- **Develop's preview uses the GPU** (`app.rs`, `start_develop`), read back into the image
  the loupe already paints. The pipeline is started at launch so the first photo doesn't
  wait for the shaders (about half a second of compiling).
- **Smart previews** (`smart_preview.rs`, `imaging/proxy.rs`; built by a subagent, checked
  here): a proxy of at most 2560 px beside the catalog, an 8-bit JPEG under a curve with
  headroom for light past white, with the as-shot white and lens data in its header. When
  the original is offline `load_source` returns it, so Develop, thumbnails and export go on
  working. Built from the import sheet or the thumbnail menu; a line under the histogram
  says which is in use.
- **Preparation shared out over the cores:** brightness, the two blurs, and a RAW's 8-bit
  view were each done on one core. And an export now works out the blurs only if its
  settings use them (Texture, Clarity, Defringe).
- `LAIKA_TIMING=<file>` logs each develop's time and whether the GPU did it.

What the timings said (26 MP Fujifilm RAW, `BENCH_RAW=<file> cargo test where_the_time_goes
-- --ignored --nocapture`):
- **The per-pixel pipeline was never the slow part.** Of about 3 s to export one photo at
  default settings, the CPU develop was 0.13 s. The two blurs took 1.95 s on one core, the
  decode 0.8 s (0.4 s of it the 8-bit view, on one core), and with sharpening and noise
  reduction on, their maps another 0.9 s.
- **For one develop of a full-size photo the GPU loses:** it develops in 60 ms once the
  photo is uploaded, but uploading its pixels and maps takes 0.3 to 0.5 s. So export stays
  on the CPU, and `gpu::develop16` is kept and tested but not used by the app.
- **For edits the GPU wins:** a 1800 px preview develops in 5.5 to 6 ms whatever is in use,
  against 8.4 ms (default settings) to 26 ms (many stages) on the CPU.
- **After sharing the preparation out:** the blurs 1.95 s to 0.36 s, the decode 0.8 s to
  0.45 s. A preview's preparation went from 72 ms to 18 ms, which is felt when stepping
  between photos.
- **A whole export** (`RAW_SAMPLES=<dir> ROUNDS=2 cargo test export_three_ways -- --ignored
  --nocapture`; the eight sample RAWs twice, full-size JPEG, two at a time): at default
  settings 1.43 s a photo before and 0.48 s now (42 to 126 photos a minute, 3.0×); with
  sharpening, noise reduction, Texture and Clarity on, 1.97 s to 1.31 s (1.5×). With the
  develop on the GPU instead: 0.92 s and 1.61 s.

Smart previews, measured by the subagent (its numbers, from its tests):
- The eight sample RAWs make proxies of 0.36 to 2.4 MB (8.2 MB in all), built in 0.4 to 1 s
  each including the decode.
- Developed, a proxy is on average 0.7 to 3.6 levels a pixel from the original decoded at
  the same size, and within 0.4 of a level averaged over 8 × 8 blocks, at default settings
  and under a strong edit. The two noisiest files (Olympus, Sony) are the furthest per
  pixel; the block averages say that is noise the JPEG doesn't keep, not a shift in tone.
- In the headless app test: a JPEG imported with the checkbox ticked gets its proxy; with
  the file deleted the photo still develops, reads "Smart preview", takes an edit, asks for
  no tiles at 1:1 and exports at 2560 px; discarding the proxy leaves "Original is missing".

Checked in the app (scratch catalog, a real 20 MP RAW, the window parked off-screen):
- The preview is developed on the GPU and looks as before; the status line reads Original.
- The slider drags above, in debug and release builds, with the GPU on and off.

Not done:
- **Export on the GPU, and the 5× it was meant to bring.** Getting there would mean keeping
  the photo on the GPU from the decoder on (no upload) and doing the blurs and the detail
  maps there too. Even with all of that costing nothing, the decode and the encode leave
  about 0.55 s of the 3 s a photo took: 5× at the very best.
- **Tiles on the GPU.** Zoom's full-size tiles are still developed on the CPU (L09). A
  tile's time is its decode, blur and detail maps, not the per-pixel pass, so the GPU pass
  as built would not have made them faster.
- **Presenting a texture straight to the window.** The GPU's result is read back and painted
  as an image, as the CPU's is. GPUI's surface painting takes video frames (YCbCr), not
  RGB textures. The read back is about 1 ms of the 6.
- **Detail's sliders are not 60 fps:** sharpening and noise reduction rebuild their maps on
  the CPU (about 50 ms at preview size) each time one of their sliders moves.
- Photos over 64 MP, and lens corrections with more than two changes of radius, go to the
  CPU. Neither occurs in the app today.
- Smart previews: removing a photo doesn't remove its proxy; a proxy isn't rebuilt if the
  original changes; the Detail pane stays empty for an offline original; an export in the
  "Original" format still needs the file; no progress bar while building.

Not checked:
- The GPU refusing a pass (the fallback is written, never triggered).
- A Mac with less memory than this one's 64 GB, an M1's smaller GPU, or an Intel Mac.
- Smart previews by eye in the running app (the import checkbox, the menu items, an
  offline photo): the headless test covers them.
- Metadata in an export made from a smart preview (the encoder reads it from the original).

Original spec:

- **Problem:** The pipeline runs on CPU at 1800 px. Full-resolution zoom, masks, sharpening
  and export throughput all need a GPU path.
- **Deliver:** A wgpu compute pipeline that mirrors `imaging::develop` stage for stage, running
  in linear float. Keep a CPU reference implementation for tests, plus golden-image tests
  that compare GPU and CPU within tolerance. Add tile-based rendering for zoom (L09) and smart
  previews: a proxy that allows editing when originals are offline.
- **Done when:** Dragging any Basic slider on a 45 MP RAW updates the Fit view at 60 fps on an
  M1. Full-resolution export of 200 photos is at least 5× faster than the CPU path. GPU and
  CPU outputs match within 1/255 per channel on the test set.
- **mkit:** none; GPUI surface interop for presenting textures.
- **Touchpoints:** `imaging/develop.rs`, `app.rs` (`start_develop`, `render_image`).

### [x] L29 — Colour management

**Result: done 2026-10-11.** `cargo test` passes (423 tests). Both checks were measured
against ColorSync, the engine Preview draws with, not by looking at Preview: access to
Preview was declined when asked for. See "Not checked".

The two checks, on this Mac's built-in display (a Display P3 panel), from the window's own
pixels (`screencapture` of the window, which records what the compositor shows):
- **A P3 test image shows as ColorSync shows it.** A Display P3 chart of 24 flat patches
  (P3's primaries and secondaries, in-between colours, greys, skin tones) in Develop's
  loupe, against the same file converted for the display's profile by `sips`: every patch
  within 1 level of 255, 23 of them identical.
- **An Adobe RGB export matches the loupe.** The chart after Auto tone (exposure −0.55,
  contrast, highlights, shadows, whites, blacks, vibrance), exported as a 16-bit Adobe RGB
  TIFF through the app's export code and converted for the display by `sips`: the 13
  patches Adobe RGB can hold are within 1 level of the loupe (12 identical). The other 11
  have a channel at zero in the file: they are outside Adobe RGB and were clipped to it, as
  they must be. The same export in Display P3 is identical to the loupe in all 24, in
  ProPhoto RGB in 23 (the one is brighter than the display's blue), and in sRGB in the 9
  that sRGB holds.

What was found on the way: **macOS was colour managing the window all along, as sRGB.**
GPUI's Metal layer has no colour space, and macOS takes such a layer's pixels to be sRGB and
converts them for the display. So before this item sRGB photos were shown correctly on a P3
screen (not oversaturated, as the item supposed), and nothing outside sRGB could be shown at
all. The window's layer is now told its pixels are in the display's own space.

What was built:
- **Colour spaces** (`imaging/space.rs`): a `Target` is where finished pixels go: sRGB, or a
  space given by its primaries and tone curves, read from an ICC profile (an export's
  space by the profile macOS embeds for it, the display's own, the space proofing starts
  from). One pixel costs a matrix and three table readings.
- **The pipeline keeps colours outside sRGB** (`imaging/develop.rs` and the stage modules;
  by a subagent, its tests re-run here). Its values follow the sRGB curve but are no longer
  held to 0..1: a colour outside sRGB has a channel below 0 or above 1, and each stage
  carries that through (the tone curve and the profile's table work on the part in range
  and carry the rest across; brightness is measured on the part in range, so tone and
  black & white behave as they did). Nothing is clipped until the pixel is written into
  its target. For a photo inside sRGB going to sRGB the result is the same bytes as
  before, on the CPU and the GPU (checked on the test set: 128 and 216 developments).
- **The GPU pipeline does the same** (`imaging/gpu.rs`, `gpu/core.wgsl`): the target's
  matrix and curves are sent with the tables. The parity test now runs a fifth photo with
  most of its pixels outside sRGB, into sRGB, Display P3, Adobe RGB and a Rec. 2020 space:
  517 million values at 8 bits, none more than one level apart.
- **Files keep what they hold** (`imaging/macos.rs`, `decode.rs`, `tiles.rs`, `raw.rs`; by
  a subagent, its tests re-run here): a file that is wider than sRGB or deeper than 8 bits
  is also read as unclamped linear light (Display P3, Adobe RGB, ProPhoto, 16-bit files);
  RAW no longer has its negative channels cut off; zoom tiles follow. An untagged file is
  sRGB. Thumbnail-size decodes stay 8-bit.
- **The display** (`display.rs`): the profile of the display the window is on is read
  (again when the window changes display, and every two seconds in case it is changed in
  System Settings), the window's layer is given that display's colour space, and Develop's
  loupe, its tiles, Before and Library's large previews are developed straight into it.
  Thumbnails, the Navigator, hover and profile previews and the 1:1 Detail pane are
  developed for sRGB and converted when they become images. A change of display makes all
  of them again.
- **Export and Edit In** develop straight into the output space (`export.rs`), so a
  Display P3 or ProPhoto file holds the photo's colours outside sRGB instead of sRGB's
  re-labelled. ProPhoto RGB joins sRGB, Display P3 and Adobe RGB. A watermark's colours
  are converted to the space before it is laid on.
- **Soft proofing** (`imaging/proof.rs`, `soft_proof.rs`) starts from the photo's colours
  and ends in the display's profile. The proof is the pipeline's last step: its table is
  read from the pipeline's own values, before anything is rounded, and goes through the
  destination to the display. The table runs over extended sRGB from −0.75 to 1.25 (which
  holds Display P3 and Adobe RGB) with sRGB's own edges on its nodes, holds linear light,
  and has the display's curve applied after it is read. The gamut warning is a second
  develop that asks the same table what the destination can't hold. This lifts two of
  L24's limits: colours a photo has outside sRGB are there to be marked, and something can
  be out of gamut for Display P3 or Adobe RGB. A destination that is only primaries and
  tone curves is proofed without a table, exactly.
  - Three earlier versions were thrown away, each caught by the headless test: proofing
    8-bit pixels developed into a Rec. 2020 space (rounding moved saturated colours by up
    to 18 levels against "a proof against sRGB is the photo"), a table gridded over Rec.
    2020 (sRGB's edge cut across its cells: 17 levels), and a table for every destination
    (Display P3's own red proofed against Display P3 came out (255, 7, 4)).

New tests:
- colour spaces (`space.rs`, 4): sRGB's own profile changes nothing; sRGB red is (234, 51,
  35) in Display P3 as ColorSync has it; greys stay grey and the ends stay the ends in every
  space; the decode mirrors below zero; images convert as pixels do; this Mac's display has
  a profile that can be read
- the pipeline (subagent, 11 in `develop.rs` and the stage modules): P3's red comes through
  as (255, 0, 0) in P3 and clamps to sRGB's red; each of 28 settings alone leaves a wide
  colour wide; saturation can leave sRGB by the slider, a mask and the mixer; a photo
  inside sRGB is the same picture in any space
- decoding (subagent, 16): P3 red decodes to (1.225, −0.042, −0.020) in linear sRGB; Adobe
  RGB green has a negative red; a 16-bit ProPhoto TIFF keeps a colour outside P3 and 1024
  steps of a ramp; plain 8-bit sRGB files are as before; all eight orientations; a tile
  agrees with the whole decode; a smart preview of a wide file loads
- export (`export.rs`, 1): a P3 file's own red and sRGB's red come out as (255, 0, 0) and
  (234, 51, 35) in a Display P3 export, as one red in sRGB, as (239, 0, 0) and (219, 0, 0)
  in Adobe RGB, and inside the cube in ProPhoto, each file naming its profile
- soft proofing (`soft_proof.rs`, 1 new and 1 reworked): a proof against sRGB is the photo
  to within a level with Saturation and Vibrance at +100, and marks nothing sRGB holds; the
  printer's warning, histogram, clipping and paper white hold as in L24, now through the
  pipeline
- the headless app test: a P3 file in Develop is one red on an sRGB display and two on a
  Display P3 one; thumbnails are dropped and made again for the new display; an exposure
  edit keeps P3's red on the display's red axis; a green between the two gamuts is inside
  a Display P3 proof and outside an sRGB one; the proof's table is made again when the
  display changes

Checked in the app (scratch catalog, the window in the background): the two checks above,
with the GPU on. Before the layer was given the display's space, the same capture showed
P3 green as (117, 251, 76), which is sRGB's green: that is how the sRGB conversion was
found.

Not checked:
- **Preview itself.** The comparison is with `sips` converting the same files for the
  display's profile, which is the conversion Preview makes. Nobody has looked at the two
  windows side by side.
- Any display but this one: an sRGB or Adobe RGB monitor, a calibrated profile, a display
  whose profile is built on tables (it is treated as sRGB; never met), and the window
  being dragged from one display to another (the code path ran only in the headless test,
  with a display set by hand).
- A real camera's Display P3 HEIC and a real wide-gamut RAW by eye. The RAW samples now
  keep negative channels in 0 to 10% of their pixels (88% in the Nikon's, nearly all of
  them tiny); their renders were compared by test, not looked at.
- Zoomed in on a wide photo (the tiles take the same path, measured only at Fit), the
  Before view, Library's Loupe, Compare and Survey, and soft proofing in the running app.
- The cost on the CPU when the machine is quiet. With other work running (load about 60), a
  1800 px develop took 12 ms into sRGB and 28 ms into Display P3 at default settings, 21
  and 43 ms with a few sliders. The GPU, which does the loupe, takes about 6 ms for either.
  Tiles, photos with masks, Library's large previews and exports are the CPU's.

Not done, and where it differs from the item:
- **The working space is extended sRGB, not ProPhoto.** It has no gamut limit, which is
  what the item wanted from ProPhoto, and photos inside sRGB render exactly as before. But
  the stages after white balance and exposure still work on curve-encoded values, as they
  always did: the pipeline was not made linear throughout.
- **The interface's own colours are not converted.** On a wide-gamut display they are now
  the display's colours rather than sRGB's: greys are unchanged, the label swatches and
  histogram channels a little stronger.
- The histogram, clipping marks and values under the pointer are of the display's space
  (or the proof's), not of a fixed space as Lightroom's are.
- Thumbnails, the Navigator, the Detail pane, smart previews and the camera-matching
  profile stay within sRGB.
- **A printer's proof is read from a table with an edge and a grid.** The table reaches a
  little past Display P3 and Adobe RGB; a colour pushed further is read at the edge, and a
  saturated colour just inside the printer's gamut is read between nodes, as it was before
  this item. A destination that is only primaries and tone curves (sRGB, Display P3, Adobe
  RGB, a display) has no table: its proof is worked out exactly for each colour.
- **While soft proofing, the loupe is developed on the CPU** (the GPU pipeline has no
  proof table), and with the gamut warning on it is developed twice.
- No monitor gamut warning (L24), and no choice of rendering intent for the display or an
  export: both are relative colorimetric, clipping what doesn't fit.
- No HDR: light past the display's white is clipped as before.

Original spec:

- **Problem:** The pipeline works in display sRGB, and images are shown without regard to the
  display profile.
- **Deliver:** A wide-gamut linear working space (ProPhoto RGB primaries or equivalent).
  Display-profile-aware presentation, so a Display P3 screen shows P3 photos correctly, and
  correct handling of embedded profiles on import. Make the output colour space an export
  setting (L12) and the basis for soft proofing (L24).
- **Done when:** A P3 test image shows identically to Preview on a P3 display. An Adobe RGB
  export viewed in Preview matches the loupe.
- **mkit:** none.
- **Touchpoints:** `imaging/develop.rs` (WB and exposure already run linear; extend to the
  whole pipeline).

### [ ] L30 — Healing, cloning and red eye

V29 delivered spot and brush Heal and Clone, Visualize Spots, and red-eye and pet-eye
correction on macOS and Linux. V37 tracks content-aware removal. Windows is deferred.

- **Problem:** Spot removal and red eye are disabled.
- **Deliver:**
  - Heal and Clone with a brush or spot, size, feather and opacity, auto-sourced or
    draggable source, Visualize Spots (/) to find dust, and content-aware remove.
  - Red eye and pet eye correction with pupil size and darken.
- **Done when:** Visualize Spots reveals sensor dust on a sky test image, and healing 30 spots
  stays interactive.
- **mkit:** `viewport` overlays (**K5**), `segmented-control`, `precision-slider`.
- **Touchpoints:** `develop.rs` (tool strip), `imaging/` (retouch stage).

### [ ] L31 — Virtualized grid for large catalogs

**Progress 2026-10-01:** the grid is a GPUI `uniform_list`. Thumbnails load on demand through 4
workers, are cached on disk, and are capped at 400 in memory. Requests for photos that scrolled
away are dropped. Tested with 8,812 photos. Still open: the filmstrip is a 40-frame window rather
than a virtual list, and there's no 50,000-photo benchmark (L52).

- **Problem:** The grid builds an element per photo and keeps a 360 px thumbnail plus its
  blur caches (about 1.6 MB) per photo in memory. That will not survive 50 000 photos.
- **Deliver:** A virtualized 2D grid that renders only visible rows, a disk thumbnail cache
  (keyed by file hash and settings version) with an in-memory LRU, and blur caches only for
  photos being developed. Background thumbnail rendering prioritizes visible rows.
- **Done when:** A 50 000-photo catalog opens in under 3 s, scrolls at display refresh, and stays
  under 1.5 GB of memory.
- **mkit:** **K4** — a virtual grid built on the `virtual-list` approach.
- **Touchpoints:** `library.rs` (`render_grid`), `app.rs` (`Thumb`, `build_thumbs`).

### [x] L32 — Library filter bar

**Result: done 2026-10-05.** `cargo test` passes (262 tests); mkit's VirtualList passes its
own 17. New ones:
- **the backlog's check** (`filter.rs`, and for real in the headless app test): on the
  sample shoot, "four stars or more, picked, the 24–70, ƒ/8 or wider" lets through exactly
  the photos a by-hand count gives, with a photo failing each criterion left out. In the
  app test it is built with clicks (Attribute, the fourth star, Picked, Metadata, the lens,
  ƒ/2.8, Shift-click ƒ/8), saved under a typed name, found again in the file beside the
  catalog, and after None brought back with two clicks: the preset menu, then its name
- a mode only asks while it is on, and None forgets nothing
- attributes: ≥, = and ≤ on the rating, two flags ticked is either, labels by the catalog's
  own names and "no label", edited and unedited split the catalog, masters and copies
- text: each rule on each field (parts of words, whole words, any, none, starts, ends)
- columns: values with counts, apertures and ISO in number order, a photo counted under
  each of its keywords, a column narrowing only the ones to its right, a chosen value
  that nothing has any more still listed at zero
- stored filters round-trip, a catalog's old five-way filter name is still read, presets
  are saved, found and removed, and a built-in preset's name can't be taken
- the app test also covers: each source keeping its own filter when unlocked and the
  filter travelling when locked; ⌘L off and back; ⌘F putting the focus in the search field
  (typing "aurora" there, for real, narrows to the aurora photos); the lock button
- mkit (`registry/virtual-list`, 12 new): a row's trailing detail, and extended selection
  (a click selects one row and a second click clears it, ⌘ toggles, Shift takes the range
  from the anchor in either direction, the same in a controlled list, Shift+arrows)

What was built:
- **The filter** (`filter.rs`): `LibraryFilter` holds the three modes and whether each is
  on. `visible_photos` asks it in place of the old five choices and the search text.
  Metadata columns cascade: each lists the values among the photos the modes and the
  columns before it let through. Ten column kinds: date, camera, lens, aperture, ISO, focal
  length, keyword, location, file type, label.
- **The bar** (`filter_bar.rs`, in the Library's top toolbar and the rows under it):
  mkit ToggleButtons for Text, Attribute and Metadata, None, the count ("11 of 20"), the
  preset menu and the lock. Text: field, rule and the search field. Attribute: flag
  buttons, a ≥ = ≤ select with five stars, label dots and "no label", Edited / Unedited,
  Masters / Copies. Metadata: up to six columns, each a kind select over an mkit
  VirtualList of values and counts, with × to remove one and + to add.
- **Presets** (`filter-presets.json` beside the other presets): seven built-in ones and
  the person's own; Save and Delete are in the menu, which reads "Custom filter" when the
  filter is no preset. Saved presets and the two commands are listed first, because the
  menu scrolls after eight rows.
- **The lock** and per-source filters, ⌘F and ⌘L. The filter and the lock are stored with
  the catalog's view state; the old control's stored names are read as attribute filters.
- **mkit** (spec first, by a subagent, re-run here): `ListItem::detail` (trailing muted
  text, the label giving way with an ellipsis) and `VirtualList::extended_selection`
  (desktop list selection), with Shift+Up/Down. Spec, tests, book chapter and the generated
  mirror are updated; the 18 screenshot baselines still match.

Checked in the app (a scratch catalog with the sample shoot, the window parked off-screen):
- With all three modes on, the bar lays out as intended: the Text row, the Attribute row,
  four columns with counts and the chosen rows marked, "11 of 20", and the grid showing
  those eleven.
- Pressing Metadata and Text off (real presses, through accessibility) removed their rows
  and left Attribute filtering: "12 of 20".

Not checked:
- Clicking in the columns, the stars and the preset menu in the running app: those are
  real clicks in the headless test only.
- A large catalog. The columns' values and counts are worked out again on every frame
  while Metadata is on; on the sample shoot that is nothing, on 50,000 photos it would be
  felt (L31, L52).

Not done, and where it differs from Lightroom:
- **Location** is the photo's GPS position to a tenth of a degree, not a place name: the
  catalog has no city or country fields yet (L37, L38).
- **Date** lists days in one flat list, not year, month and day as a tree.
- A range of values is the values listed at the time. "ƒ/8 or wider" saved while the
  Attribute mode was hiding the ƒ/4 photos doesn't include ƒ/4: choose the values with the
  other modes off if the preset is meant for other shoots. (Lightroom's columns work the
  same way.) There is no "wider than" rule as such.
- The modes are three independent switches rather than Lightroom's click and Shift-click.
- No `\` to hide the bar (it is Before / after here), no column sort order choice, no
  renaming a preset (save it again under the new name and delete the old).
- `multi-select`, `data-table` and `toggle-group` from the item's mkit line aren't used:
  the modes need three independent toggles (`toggle-group` holds one value), and a column
  of values with counts is a list, which is what `virtual-list` now does.

Original spec:

- **Problem:** The filter has four fixed choices plus search. Lightroom's filter bar is how
  people find photos.
- **Deliver:** The filter bar's Text, Attribute and Metadata modes. Attribute covers flag,
  rating with ≥ = ≤, colour label, edited/unedited, and virtual copies. Metadata gives
  configurable columns (date, camera, lens, keyword, location, file type) with counts. Add
  saved filter presets and a filter lock across sources.
- **Done when:** "4+ stars, picked, shot with the 24–70 at f/8 or wider" is a two-click
  filter that can be saved.
- **mkit:** `multi-select`, `data-table` or `virtual-list` (metadata columns), `toggle-group`,
  `search-field`.
- **Touchpoints:** `app.rs` (`Filter`, `visible_photos`), `library.rs`.

### [x] L33 — Collections, collection sets and smart collections

**Result: done 2026-10-05.** `cargo test` passes (278 tests). New ones:
- **the backlog's checks.** A smart collection "edit date is in the last 7 days and rating
  is at least 3" (`smart.rs`): a photo comes in when its rating reaches 3, goes out when it
  drops, and ages out a week later with nothing done to it. In the headless app test the
  same collection is built in the editor with real clicks and typing, and a photo given 3
  stars and a Develop edit appears in it with nothing else done. **One drag** from a
  selected thumbnail to a collection's row puts the whole selection in (over fifty photos
  in the test), and a photo that isn't selected goes alone
- rules: each kind of field compared its own way (numbers read out of "ƒ/8" and "ISO 100",
  choices, each keyword on its own, truths, dates as a span back from now or a day on the
  calendar); rules stored and read back, the old 'five-stars' value still read, a rule this
  build doesn't know dropped
- the catalog: collections made, renamed (names unique beside each other), nested in sets
  (never into themselves), moved back to the top and deleted with what is in them; a set
  showing what its collections hold; the target going when its collection does; a Develop
  edit stamping the photo and a rating not
- the database: sets, rules, the target and edit dates round-trip (schema 8), and a
  collection whose set has gone is found at the top
- the editor's own logic (10 tests): rows to rules, what changing a field or an operator
  does to a value, when it can be saved
- the app test's Collections section: the + menu and the name dialog for a collection and
  a set; nothing dropped on a set or a smart collection goes in; the target set from the
  row's menu, B adding to it and taking out again, and B back on the Quick collection once
  it is cleared; a row dragged into a set and onto the title to come out; folding; rename;
  ⌘N making one inside the set that is showing; delete asking first and taking the set's
  contents with it
- mkit `context-menu`: a click on a row doesn't reach what is under the menu (fails
  without the fix)

What was built:
- **Rules** (`smart.rs`): `Smart { match_all, rules }` over nineteen fields. Nothing is
  stored about membership: the catalog asks the rules each time a collection is shown or
  counted, with the time now, so it follows the photos and the clock.
- **The catalog** (`catalog.rs`, `db.rs` schema 8): a collection has a parent and may be a
  set; `smart` holds rules; a photo has `edited_at`, stamped by every Develop step
  (history records and undo); the target collection is kept with the catalog.
- **The panel** (`collections.rs`): rows for sets (chevron, folder), smart collections
  (their rules as a tooltip) and plain ones, indented under their sets, with counts. The
  + menu and ⌘N, the row's right-click menu, name and confirm dialogs, drag photos onto a
  collection, drag a collection into a set or onto the title, the target and B.
- **The editor** (`smart_editor.rs`, by a subagent, re-run here): name, all / any, rule
  rows on mkit `form-layout` (field, comparison, a value control that fits), Add rule and
  remove, a live "9 of 20 photos match" and the rules in words, Cancel and Create / Save.
- **Two bugs found on the way and fixed:** after choosing from any context menu the
  keyboard went nowhere until the next click (the app dropped the menu before it could
  hand the focus back); and a click on a menu row also clicked what was under it (K14, in
  mkit). Enter now also answers the yes-or-no dialogs.

Checked in the app (a scratch catalog with the sample shoot, the window parked off-screen;
real presses and drags delivered in the background):
- The + menu, "Create collection set…", typing a name and Return: the set appears with its
  chevron, and the press on the menu did not select the photo behind it.
- A photo dragged from the grid onto Portfolio: 5 photos became 6.
- Portfolio dragged onto the set: it sits indented under it and the set counts 6.
- "Create smart collection…": the editor as intended, "9 of 20 photos match"; Create made
  it and showed its nine photos.

Not checked:
- Dragging a large selection in the running app (the fifty-photo drag is the headless
  test's), the target and B by hand, rename and delete by hand.
- Smart collections on a large catalog: every count in the panel asks every photo on each
  frame (L52).

Not done, and where it differs from Lightroom:
- **Dates are typed** (YYYY-MM-DD), not picked from a calendar: mkit's `date-picker`
  can't be clicked inside a dialog (K13).
- **The panel's rows are the app's own, not mkit's `tree`** (K12): a tree row can't carry a
  count, an icon, a right-click or a drop.
- A smart collection's rules are flat: all of them or any of them, with no nested groups
  ("any of these, and all of those").
- No rule on collection membership, on develop settings (a preset, a crop) or on GPS;
  "edit date" is the last Develop change, not a change of metadata.
- Collections can't be reordered by hand: sets come first, then names in order.
- Imported albums (the Apple Photos group) can be renamed and deleted like any other, and
  a later import of the same library brings them back.
- Photos already in the catalog before this got no edit date until they are next edited.

Original spec:

- **Problem:** Collections are seeded, can't be created, and "Five stars" is a hard-coded rule.
- **Deliver:** Create, rename and delete collections, and nest them in collection sets. Drag
  photos onto collections and set a target collection (B adds to the target). Add a smart
  collection editor with match-all and match-any rule rows over any metadata, edited state and
  dates.
- **Done when:** A smart collection "edited in the last 7 days and rated 3+" updates live, and
  drag-adding 50 photos to a collection is one gesture.
- **mkit:** `tree`, `dialog`, `form-layout` (rule rows), `select`, `date-picker`,
  `context-menu`.
- **Touchpoints:** `catalog.rs` (`COLLECTIONS`, `members`, `in_source`), `library.rs`.

### [x] L34 — Folders panel and file management

**Result: done 2026-10-05.** `cargo test` passes (284 tests); mkit's Tree passes its own 15.
New ones:
- **the backlog's checks** (`folders.rs`, on real folders in the temp directory). A folder
  moved and renamed with the file system (as Finder does) is found missing with its three
  photos, a virtual copy and its subfolder; Locate points every one at the same file under
  the new place and nothing is missing afterwards. Renaming a folder renames it on disk and
  in the catalog; a name already taken, an empty name or a path is refused and changes
  nothing. Both again in the headless app test, where Rename is the row's right-click menu
  and a typed name
- the tree from where the photos are: folders at the top when nothing above them is in the
  catalog, a folder without photos shown between two that have, a parent or an empty folder
  shown when asked, counts with and without what is under a folder, disks by mount point
  (an unplugged one listed as offline), free space as text
- a folder source following "show photos in subfolders", and not taking a neighbour whose
  name merely starts the same
- move and create on disk (not into itself, not onto an existing name, not for a folder
  that isn't there); one photo located bringing its missing neighbours; Synchronize finding
  new files and gone ones under the folder asked about, and only photo files
- the app test's Folders section: the tree row's click showing the folder with its
  subfolder's photo; the row's menu; Create from the menu (on disk, listed while empty);
  missing after a file-system move (the Missing source, the ? on a thumbnail, a menu that
  offers only Locate); Locate at the wrong place changing nothing; Locate reconnecting all
  three and the view following; Show parent folder and hiding it; Move into another
  folder; Synchronize asking first, then removing the photo whose file went and opening
  the import sheet with the new file; a single photo located from its own menu
- mkit `tree` (9 new): the detail, `set_roots` keeping expansion and the active row,
  `set_active` without an event, a right-click and Shift+F10 asking for a menu without
  activating the row

What was built:
- **The model** (`folders.rs`): the tree is derived from the photos' file paths each time,
  so there is no folder table to drift. `Source::Folder` is now a full path for folders on
  disk (and still a name for photos with no directory). `find_missing`, `relocate_folder`,
  `relocate_photo`, `rename_on_disk`, `move_on_disk`, `create_on_disk`, `sync_scan`.
  The catalog keeps the folders to show without photos, the subfolders setting, and (not
  stored) the photos last found missing.
- **The panel** (`folders_panel.rs`): an mkit Tree of disks and folders with counts,
  "missing" and free space as each row's detail; the row's menu; the name and confirm
  dialogs; the folder pickers for Locate and Move; the disk looked at in the background.
- **Photos:** a ? on missing thumbnails, "Missing photos" under Catalog, and "Show in
  Finder" / "Locate missing photo…" in a thumbnail's menu. Smart previews follow a folder
  that is renamed, moved or located.
- **mkit** (K12, spec first, by a subagent, re-run here): `TreeNode::detail`,
  `Tree::set_roots`, `set_active`, `expanded()`, and `ContextRequested` on a right-click or
  Shift+F10. Spec, tests, book chapter and the generated mirror are updated; the 18
  screenshot baselines still match.

Checked in the app (a scratch catalog; five generated JPEGs imported from a scratch folder
tree; the window parked off-screen):
- The tree: "Macintosh HD · 62 GB free" with Iceland (3, with a chevron for its subfolder)
  and Norway (2). A real click on Norway showed its photos.
- With Norway moved on disk and the app started again: "missing · 2" on its row, "Missing
  photos 2" under Catalog, and a ? on both thumbnails.

Not checked:
- **Locate and Move in the running app.** They open the system's folder picker, which the
  background check can't drive; the headless test calls what the picker hands its answer to.
- A right-click on a tree row in the running app (simulated in the headless test), and
  Show in Finder.
- An external or network disk: offline is tested by path only, and free space only for the
  startup disk.
- A large catalog: the tree is rebuilt from every photo's path on each frame, and the look
  at the disk asks about every file (once per folder when the folder is gone).

Not done, and where it differs from Lightroom:
- **Photos can't be dragged between folders**, and folders can't be dragged in the tree:
  Move is a menu item and a folder picker. (mkit's tree takes no drops, K12.)
- **Moving to another disk is refused**, not done as a copy and delete: move it in Finder
  and use Locate.
- No "Remove folder from catalog", no "Save metadata" or "Export folder as catalog" in the
  menu, and Synchronize doesn't scan for metadata changes (XMP checking is its own
  command, L05).
- Folder rows have no folder icon and no question-mark icon: the tree shows text, so a
  missing folder says "missing" (K12).
- A catalog saved before this that was showing a folder opens on All photographs once:
  folder sources were names and are now paths.
- Photos inside an Apple Photos library are listed by album name, not by where the
  library keeps their files.

Original spec:

- **Problem:** Folders are a flat list derived from photos. Lightroom manages the files
  themselves.
- **Deliver:** A hierarchical folder tree with volumes and free space, show subfolders, and
  missing-folder and missing-file detection with Locate. Rename, move and create folders on
  disk from the panel, Synchronize Folder to pick up new files, and Show in Finder.
- **Done when:** Moving a folder in Finder and choosing Locate reconnects every photo, and
  renaming a folder in the panel renames it on disk and in the catalog.
- **mkit:** `tree`, `context-menu`, `dialog`.
- **Touchpoints:** `catalog.rs` (`folders`, `Origin`), `library.rs` (Folders section).

### [x] L35 — Stacks and auto-stacking

Completed for macOS and Linux under V30 in [Backlog V2](backlogv2.md).

- **Problem:** Bursts and brackets clutter the grid.
- **Deliver:** Group into Stack (⌘G), expand and collapse (S), set the top of the stack, and a
  stack count badge. Auto-Stack by Capture Time with a time threshold. Stack edits from L25
  with their originals.
- **Done when:** Auto-stacking a 600-frame sports shoot at 2 s reduces the grid to its bursts,
  and every stack expands in place.
- **mkit:** `badge`, `stepper` (threshold).
- **Touchpoints:** `catalog.rs`, `library.rs`.

### [x] L36 — Keyword list, hierarchy and suggestions

Completed for macOS and Linux under V31 in [Backlog V2](backlogv2.md).

- **Problem:** Keywords are free text per photo with no shared list.
- **Deliver:** A Keyword List panel with hierarchy, counts, and synonyms. Keyword sets and
  suggestions from recent and co-occurring keywords. Painter-style application to many photos,
  and export and import as Lightroom's keyword text format.
- **Done when:** Typing "lak" suggests "lake" from the list. Renaming a keyword updates every
  photo. Hierarchical keywords export as `Places|Iceland|Jökulsárlón`.
- **mkit:** `tree`, `tag-input` (suggestions already supported), `virtual-list`.
- **Touchpoints:** `catalog.rs` (`keywords`), `library.rs` (Keywording section).

### [x] L37 — Metadata panel, presets and batch editing

Metadata views, IPTC editing, and presets are complete for macOS and Linux under
V32 in [Backlog V2](backlogv2.md). V50 tracks capture-time edits and time-zone shifts.

- **Problem:** Metadata shows six fixed fields; only title and caption are editable.
- **Deliver:** A full metadata panel with view presets (Default, EXIF, IPTC, Location,
  Minimal). Include creator, copyright, contact and IPTC fields, metadata presets applied on
  import or later, editing across a multi-selection (with "mixed" shown), and Edit Capture
  Time with a time-zone shift.
- **Done when:** Applying a copyright preset to 300 photos writes it to every file's XMP, and
  shifting capture time by +1 h corrects a camera clock error.
- **mkit:** `property-inspector`, `select`, `date-time-field`, `text-area`.
- **Touchpoints:** `library.rs` (`render_library_right`), `catalog.rs`.

### [ ] L38 — Map module

- **Problem:** No location view. GPS is read on import (`Exif::location`, L05) but only shown as
  coordinates in the Metadata panel.
- **Deliver:** A map with photo pins and clusters, drag and drop to geotag, GPX tracklog
  import with a time offset, saved locations with privacy radius, and reverse geocoded city
  and country into IPTC.
- **Done when:** Importing a GPX file geotags a day's shoot within a minute of offset, and
  private locations never appear in exports.
- **mkit:** none; choose a tile source and record its terms of use.
- **Touchpoints:** `app.rs` (`Module`), new `map.rs`.

### [x] L39 — People: face detection and recognition

- **Problem:** No way to find photos of a person.
- **Deliver:** On-device face detection and clustering, naming with suggestions, a People
  view, and keyword integration. Opt-in, with the index stored in the catalog only.
- **Done when:** Naming a person in 5 photos finds most of their other photos as suggestions,
  and turning the feature off deletes the index.
- **Verified:** [W22](backlogv3.md#x-w22--people-p1-l39) covers naming, matching and deleting
  each catalog’s index on macOS and Linux.
- **mkit:** grid (**K4**), `tag-input`.
- **Touchpoints:** new `faces` module; model licence review.

## P2 — Broader workflow

### [ ] L40 — Publish services

- **Problem:** Delivery is export-only.
- **Deliver:** Publish collections that track what changed since the last publish and
  republish modified photos. Start with a hard-drive publisher and an S3-compatible publisher.
  Laika's object-storage and static gallery work is the reference.
- **Done when:** Editing a published photo marks it "modified" and Publish uploads only that
  photo.
- **mkit:** `tree`, `progress`, `status-bar`.
- **Touchpoints:** `catalog.rs` (publish state), export from L12.

### [ ] L41 — Print module

- **Problem:** No print layout.
- **Deliver:** Single image, contact sheet and custom package layouts. Page setup, margins,
  cells, print sharpening, a 16-bit output option, colour management from a printer profile
  (L29), and print to JPEG.
- **Done when:** A 4×5 contact sheet of a 20-photo collection prints with captions, and
  print-to-JPEG matches the on-screen layout.
- **mkit:** `form-layout`, `select`, `scrubbable-number-field`.
- **Touchpoints:** new module.

### [ ] L42 — Slideshow and web gallery

- **Problem:** No way to present a collection.
- **Deliver:** A slideshow with templates, intro and ending slides, music, timing, and export
  as video. A static web gallery export, planned in [backlog-albums.md](backlog-albums.md)
  (A-numbers).
- **Done when:** A 50-photo slideshow plays full screen with transitions and exports to MP4,
  and a gallery export opens locally and is responsive at 375 px.
- **mkit:** `timeline` (slide timing), `form-layout`.
- **Touchpoints:** new modules.

### [ ] L43 — Book module

- **Problem:** No photo-book layout.
- **Deliver:** Page templates, auto layout, text cells, and PDF export at print resolution.
- **Done when:** A 20-page book exports as a PDF that meets a common printer's bleed and
  resolution requirements.
- **mkit:** `reorderable-list` (pages).
- **Touchpoints:** new module.

### [ ] L44 — Photo merge: HDR, panorama, HDR panorama

- **Problem:** Brackets and pans have to leave the app to be merged.
- **Deliver:** Merge to HDR (auto align, auto settings, deghost) and Panorama (spherical,
  cylindrical, perspective, with boundary warp and fill edges), output as DNG with linked
  history, and a headless merge (⇧⌃H).
- **Done when:** A 3-shot bracket merges to a DNG that edits with extended highlight range, and
  a 6-frame handheld pan stitches without visible seams.
- **mkit:** `dialog`, `progress`.
- **Touchpoints:** `imaging/` (new merge module).

### [ ] L45 — Tethered capture

- **Problem:** Studio users shoot straight into Lightroom.
- **Deliver:** A tethered session for supported Canon, Nikon and Sony bodies with live
  settings, remote shutter, auto-import to a session folder, and a develop preset applied on
  arrival.
- **Done when:** Shots appear in the loupe within 2 s of capture with the preset applied.
- **mkit:** `toolbar`, `status-bar`.
- **Touchpoints:** new `tether` module; SDK licence review.

### [ ] L46 — Enhance: AI denoise, raw details and super resolution

- **Problem:** High-ISO and low-resolution files can't be improved beyond L20's classic
  noise reduction.
- **Deliver:** Enhance (⌃⌥⌘I) producing a new DNG with denoise, raw details or 2× super
  resolution, using a local model and a progress estimate.
- **Done when:** An ISO 12 800 test image visibly improves over L20 at equal sharpness, and the
  enhanced DNG stacks with its original.
- **mkit:** `dialog`, `progress`.
- **Touchpoints:** `imaging/`; model licence review.

### [x] L47 — Video files in the catalog

Verified on macOS and Linux with a mixed-card import. Videos are searchable in Library and
play in Loupe with system FFmpeg. Loupe can save a trimmed MP4 or capture a PNG still alongside
the original. Windows is deferred.

- **Problem:** Cards contain video, and import skips it.
- **Deliver:** Import video, show the duration badge in the grid, play and trim in the loupe,
  and capture a frame as a still. Ratings, keywords and collections apply as for photos.
- **Done when:** A mixed card imports with videos playable and searchable.
- **mkit:** `timeline` (trim), `badge`.
- **Touchpoints:** `catalog.rs` (`Origin`), import from L03.

### [ ] L48 — Plug-in and scripting surface

- **Problem:** Lightroom's ecosystem depends on export and metadata plug-ins.
- **Deliver:** A documented extension interface for export destinations, metadata providers
  and catalog scripts. The process model is to be decided (WASM or out-of-process), with a
  permissions prompt.
- **Done when:** A sample export plug-in uploads to a local HTTP endpoint, and a sample
  metadata plug-in adds a custom panel field.
- **mkit:** `dialog` (permissions).
- **Touchpoints:** new crate.

## Cross-cutting

### [ ] L49 — Menu bar, context menus and the command system

- **Problem:** Commands exist only as buttons and a handful of shortcuts. There is no menu bar,
  and right-click does nothing.
- **Deliver:** A native menu bar (File, Edit, Library, Photo, Metadata, View, Window, Help) and
  context menus on grid cells, folders, collections, presets, history and keywords. Back both
  with one command registry that also feeds a command palette (⌘K) and a single dispatcher.
  Every menu item shows its shortcut.
- **Done when:** Every command reachable from a button is in a menu with its shortcut, and the
  palette can run any command.
- **mkit:** `menu-bar`, `context-menu`, `command-palette`, `key-hint`.
- **Touchpoints:** `app.rs` (`actions!`, `key_bindings`).

### [ ] L50 — Preferences and customizable shortcuts

- **Problem:** No preferences exist.
- **Deliver:** A Preferences window covering catalog location and backups, XMP writing,
  import defaults, preview quality and cache size, external editors, interface density
  (`COMPACT_DARK` against the regular shadcn theme), theme, and keyboard shortcut
  customization with conflict detection.
- **Done when:** Rebinding Pick to another key works everywhere, including menus. Switching
  density changes every mkit component without a restart.
- **mkit:** `dialog` or `sheet`, `tabs`, `form-layout`, `shortcut-editor`, `switch`.
- **Touchpoints:** `ui.rs` (`COMPACT_DARK`, `layout`), `main.rs` (theme install).

### [ ] L51 — Workspace: resizable and collapsible panels, secondary display

- **Problem:** Panel widths are fixed constants, and panels can't be hidden.
- **Deliver:** Draggable panel dividers, Tab to hide side panels, ⇧Tab to hide all, F7/F8 for
  individual panels, solo mode for the Develop panels (only one open), and a secondary display
  window (loupe or grid) that follows the selection. Persist the layout per module.
- **Done when:** Layout survives restart, and a secondary window shows the active photo at
  Fit while the main window shows the grid.
- **mkit:** `split-pane`, `accordion` (solo mode).
- **Touchpoints:** `ui.rs` (`layout::LEFT_PANEL`, `RIGHT_PANEL`), `develop.rs`, `library.rs`.

### [ ] L52 — Performance budgets and instrumentation

- **Problem:** Nothing measures responsiveness.
- **Deliver:** Budgets enforced by benchmarks in CI: slider drag to preview ≤ 16 ms at Fit,
  photo switch ≤ 150 ms to first preview, grid scroll at display refresh for 50 000 photos,
  catalog open ≤ 3 s, import throughput, and export throughput. Add an in-app frame-time
  overlay in debug builds.
- **Done when:** A regression in any budget fails CI with the offending benchmark named.
- **mkit:** none.
- **Touchpoints:** `imaging/develop.rs`, `app.rs` jobs, new `benches/`.

### [ ] L53 — Accessibility and keyboard completeness

- **Problem:** mkit components carry roles and labels, but the custom grid, filmstrip,
  histogram and navigator do not, and the tab order is unplanned.
- **Deliver:** Roles and labels for the custom views (the grid as a listbox with
  selected-state, the histogram as an image with a text summary), a defined focus order per
  module, visible focus everywhere, honouring reduced motion and increased contrast (mkit's
  `HIGH_CONTRAST` theme), and verification with mkit's harness accessibility snapshots.
- **Done when:** The full cull-edit-export path works with VoiceOver and keyboard only, and
  accessibility snapshots are committed for both modules.
- **mkit:** `mkit-harness` accessibility capture; `HIGH_CONTRAST` theme.
- **Touchpoints:** `library.rs` (`grid_cell`), `develop.rs` (`histogram_view`, filmstrip).
