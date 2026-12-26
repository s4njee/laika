# Laika backlog v3 — new features, and Settings done properly

Updated: 2026-12-21. This is the fifth backlog file. [backlog.md](backlog.md) tracks Lightroom
Classic parity (L-numbers). [backlog-ship.md](backlog-ship.md) tracks a signed, sold macOS 1.0
(S-numbers). [backlogv2.md](backlogv2.md) made the download useful on every platform
(V-numbers). [backlog-albums.md](backlog-albums.md) covers the Album module (A-numbers).

This one is about what Laika can do next. It has two halves:

- **Epic A — Settings.** The Preferences window from V20 holds about twenty choices. This epic
  turns it into a complete, searchable, resettable Settings system that every later feature can
  add to without new plumbing.
- **Epics B–H — Features.** New capabilities in finding, developing, output, capture, the
  workspace, automation and video.

Items here are W-numbers. Where one continues an open L, V or A item it names it, and that
item's "Deliver" still applies; this file adds what has changed since and what the feature needs
from Settings.

Grounded in the working tree on `laika-v2` on 2026-12-21, including uncommitted work, and not in
a usability study. Claims marked "confirm" were not checked against a running build.

## Product goal

1. **Settings that answer "can I change that?"** Every behaviour a photographer reasonably wants
   to change has a setting. It can be found by searching, it says what it does, it can be reset,
   and it can be carried to another machine.
2. **Finish the picture in Laika.** Remove an object, clean up a high-ISO file, merge a bracket,
   add a caption, and get the result out by copy, drag, print or publish without another app.
3. **Find photos by what is in them.** People and similar pictures, next to the time and place
   views that already exist.
4. **Work beyond one window.** A second display, a tethered camera, a watched folder, and a
   command line that runs the same exports unattended.

## What exists today

### Settings

Preferences opens with ⌘, / Ctrl+, (`src/preferences.rs`) and has seven tabs.

| Tab | What it holds |
| --- | --- |
| General | Catalog at launch; backup schedule, folder and count; Back up now; automatic update checks |
| Files | Write XMP on save or automatically; stack RAW and JPEG on import; default external editor |
| Appearance | Theme (System, Light, Dark, Editing); UI scale, 90–150% in seven steps |
| Performance | GPU on or off with the adapter named; thumbnail disk cache and purge; map tile cache; suggested place names; thumbnails in memory; smart preview usage (read only) |
| Import | Destination; file naming and custom prefix; suspected duplicates |
| Display | System, sRGB or a chosen ICC profile (`src/display/preferences.rs`) |
| Privacy | The automatic update switch again, and nothing else |

How it is built:

- **Storage.** One `preferences.json` in the app data folder, written under a file lock
  (`prefs.rs` `modify_json`). `Prefs::from_json` and `to_json` list every field by hand. A value
  that is malformed or out of range becomes the default without a message. Keys the build does
  not know are kept on save. There is no version field.
- **Controls.** Almost every setting is a row of buttons over a fixed set of values: the cache
  limit is Off, 1, 3, 5 or 10 GB; memory thumbnails are 100, 200, 400 or 800. The only text field
  is the import prefix. There are no sliders, number fields or switches.
- **No search, no reset, no export.** A setting can only be found by opening its tab. Nothing
  restores a default or shows what was changed.
- **Scattered state.** The catalog's `meta` table holds `ui` (layout, view, filter, sort,
  timeline day start, white-balance picker size), `import_options`, `xmp` and backup timing.
  Colour label names are per catalog (`culling.rs` `rename_label`). Export presets sit in their
  own file beside the preferences (`export.rs` `Presets`). Map tile consent is granted in the
  Map view (`tiles_net.rs`), not under Privacy.
- **Hidden switches.** `LAIKA_GPU`, `LAIKA_DISPLAY`, `LAIKA_EDITOR`, `LAIKA_CATALOG`,
  `LAIKA_LENSFUN`, `LAIKA_LOG_DIR`, `LAIKA_TIMING` and `LAIKA_TRACE_TILES` change behaviour from
  the environment and appear nowhere in the interface.
- **Shortcuts are fixed.** `src/shortcuts/catalog.rs` is a static registry. It generates the
  menus, the shortcut sheet and the table in the user guide, and a test checks that bindings are
  unique per focus context. Nothing can be rebound (L50 is open).
- **Platforms.** Preferences was verified on macOS and Linux; Windows is deferred. In the
  browser build `Prefs::modify` is compiled out and changes live in memory only.

### Features

- **Library:** Grid, Gallery, Timeline, Map, Loupe, Compare and Survey; stacks; a keyword list;
  a metadata panel with presets; smart collections; Synchronize Folder; Lightroom catalog import.
- **Develop:** the full panel stack with masks (brush, gradients, Sky, Object; Subject and
  People through Vision on macOS), heal, clone and red eye, soft proofing, reference view, split
  before and after, and a Quick strip.
- **Output:** export to JPEG, PNG, TIFF, WebP, AVIF or the original, with presets and
  watermarks; Edit In another app; Album export to a static page.
- **Video:** clips import, play and trim in Loupe through system FFmpeg.

What is absent, checked by searching `src/`: any face index, any merge of several frames, any
slideshow or print layout, any tethering or folder watching, any creative LUT import, any Point
Colour control (the name appears only in the list of Lightroom preset fields Laika recognises),
any clipboard use outside tests, any translated strings, and any second window (`main.rs` opens
one). The command line accepts files to open, `--verbose`, and maintenance flags for the
generated docs and test fixtures.

## Decisions to record first

### DW1 — "Settings" or "Preferences"?

**Recommendation: rename the window to Settings on every platform.** macOS has said "Settings…"
since version 13, and Windows and GNOME use the same word. The photo's edits keep the name
"Develop settings" and are never called just "settings" in the interface, so **Copy Develop
Settings…** and **Settings…** cannot be confused. The file stays `preferences.json` so existing
installs keep working.

### DW2 — Where a setting lives

**Recommendation: three scopes, with one rule for each.**

- **App**: facts about this machine and this person. GPU, caches, display profile, theme,
  shortcuts, external editors. Stored in `preferences.json`.
- **Catalog**: facts about a body of work. XMP writing, backup schedule, label names, import
  defaults, develop defaults. Each has an app-level default and an optional per-catalog override
  stored in `meta`, shown in Settings with a "This catalog" marker.
- **Workspace**: where the user was looking. Layout, view, filter, sort, panel state. Stays in
  `meta` `ui`, is never shown in Settings, and is cleared by **Reset Workspace**, not by
  resetting settings.

A setting that does not clearly fit one scope is not ready to be built.

### DW3 — One home for local models

People (W22), Find Similar (W23), Remove (W26), Enhance (W27) and Subject masks off macOS (V16)
each need a machine-learning model. **Recommendation: decide the runtime, the licence review and
the delivery once.** One inference interface behind `imaging/detect.rs`'s existing boundary; each
model downloaded on first use with its size stated and DV2's consent; every model listed under
Settings → Models with its licence, size and a Delete button. Nothing in these epics sends a
photo off the machine.

**Desktop decision:** W22 uses Tract’s CPU ONNX runtime. Each model has a pinned upstream
source, size, licence and integrity check. Privacy gates downloads and each download needs
approval. Settings → Models lists installed models and can remove them. The People index stays
in its catalog, separate from the shared model files.

### DW4 — Command line before plug-ins

**Recommendation: ship the command line (W48) and Actions (W49) before designing a plug-in
interface (W50).** They reuse code the app already has and show which extension points people
ask for. L48's process-model question (WASM or out-of-process) stays open until then.

**W50 decision:** Use WebAssembly with zero host imports. The v1 contract exposes export
destinations, metadata providers, and catalog scripts. Laika owns catalog edits and JPEG delivery,
using the selection and Activity flow introduced by Actions and the headless catalog lock from W48.

### DW5 — Does Laika upload?

Publishing (W42) is the first feature that sends photos to a server the user names. It needs its
own consent under DV2, credentials stored in the platform keychain and never in
`preferences.json`, and a line in the privacy text (S31). DA2 recorded the Album decision; this
one covers every other destination.

## Milestones

| Milestone | Exit condition | Items |
| --- | --- | --- |
| 1. Settings you can trust | Every setting is declared once, found by search, reset in one click, and survives a bad value or a newer file | W01–W04, W06, W16 |
| 2. Settings complete | Each section below is filled in, documented from the registry, and can be moved to another machine | W05, W07–W15, W17–W21 |
| 3. Out of the app | Copy, drag, Save a Copy, captions, cut-outs and borders work on a single photo | W34–W39 |
| 4. Develop reach | Remove, Point Colour, LUTs, negatives and the viewing aids; then Enhance, Merge and HDR output | W26–W33 |
| 5. Find by content | People and similar photos; catalogs split and merge; folders are watched | W22–W25 |
| 6. Present and publish | Print, slideshow and publish collections | W40–W42 |
| 7. Beyond one window | Second display, cull mode, tethering, phones, command line, actions, video | W43–W53 |

Milestone 1 comes first because every feature after it adds settings. Built on today's
hand-written `Prefs`, each would add a field, two JSON lines, a button row and a test; built on
W01 each adds one declaration.

---

## Epic A — Settings

### [x] W01 — One registry for every setting (P0)

- **Problem:** A setting is spread over a `Prefs` field, a line in `from_json`, a line in
  `to_json`, a `Default` entry and a hand-built row in `preferences.rs`. Nothing can list all
  settings, so nothing can search, reset, document or validate them.
- **Deliver:** A `settings` module where each setting is declared once: a stable id
  (`performance.thumbnail_cache_mb`), type, default, range or choices, scope (DW2), section,
  label, one-sentence help, search keywords, the platforms it applies to (`host.rs`), and
  whether it applies live or after a restart. Typed accessors replace direct field access.
  Loading validates against the declaration, keeps the last good value, and reports each
  rejected value once in Activity instead of silently using the default. A `version` field with
  ordered migrations; the first migration reads today's flat keys. Keys from a newer build are
  kept untouched, as now.
- **Done when:** Adding a setting is one declaration plus the code that reads it. A test
  round-trips every declared setting, a test loads every earlier `preferences.json` shape, and
  no code outside the module reads the JSON document.
- **Touchpoints:** `src/prefs.rs`, `src/preferences.rs`, new `src/settings/`.
- **Implemented:** The registry covers existing preferences and update settings. Version 1
  imports the flat document and the earlier update-preferences file. A separate recovery file
  preserves last valid values and prevents repeated Activity reports for the same invalid value.
  The migration and recovery tests passed on macOS and Linux. The browser build compiled.

### [x] W02 — The Settings window (P0; DW1)

- **Problem:** Seven tabs of button rows. Continuous values are squeezed into four or five
  presets, and the window is a dialog over the app (confirm whether it blocks the main window).
- **Deliver:** A window with a section list on the left, a search field above it, and rows
  rendered from the registry: switch, select, slider with a number field, path picker with
  Reveal, text field, and a list editor for things like external editors. Each row shows its
  help text, a dot when it differs from the default, and "applies after restart" where true. The
  window is non-modal, remembers its size and last section, and can be opened at a given setting
  from anywhere in the app (`open_preferences_tab` extended to a setting id). Fully operable by
  keyboard, with roles and labels for V28.
- **Done when:** The thumbnail cache can be set to 7 GB, every current setting is reachable, and
  the "Open Settings" links in notices land on the right row.
- **Depends:** W01.
- **Touchpoints:** `src/preferences.rs`, `src/ui.rs`, `src/menus.rs`.
- **Implemented:** The macOS and Linux window is named Settings. Its registry-backed sections
  and search open in a separate window that remembers its size and last section. Verified
  keyboard entry of a 7 GB thumbnail cache, continued use of the main window, saved external
  editor management, and links to the Display and automatic update settings on both platforms.

### [x] W03 — App defaults and per-catalog overrides (P0; DW2)

- **Problem:** XMP writing and backup schedule moved from the catalog to the app in V20, import
  options are split between both, and label names live only in the catalog. A user with a client
  catalog and a family catalog cannot give them different rules.
- **Deliver:** For each catalog-scoped setting, an app default and an optional override stored
  in the catalog's `meta` under one `settings` key. A **This Catalog** section lists the
  overrides with "Use app default" on each. The resolved value and where it came from are shown
  on the row. Overrides travel with the catalog file and are included in its backups.
- **Done when:** Two catalogs write XMP differently on the same machine, and deleting an
  override returns that catalog to the app default without a restart.
- **Depends:** W01.
- **Touchpoints:** `src/db/sqlite.rs` (`meta`), `src/catalogs.rs`, `src/xmp_sync.rs`,
  `src/save.rs`.
- **Implemented:** The macOS and Linux Settings window shows effective values and their sources
  under **This Catalog**. Overrides are stored together under `meta["settings"]` and travel
  with backups. Verified different XMP writes in two catalogs, immediate inheritance after
  clearing an override, backup recovery, and migration of effective legacy settings on both
  platforms.

### [x] W04 — Search, reset and safe mode (P0)

- **Problem:** A setting is found by guessing its tab, and a bad combination (a broken ICC
  profile, a GPU that crashes) can only be undone by deleting `preferences.json` by hand.
- **Deliver:** Search over labels, help text and keywords with the match highlighted and its
  section named. **Reset** on each row, each section, and everything, with a confirmation that
  lists what will change. A **Changed** filter showing only non-default settings. **Safe mode**:
  holding Shift at launch, or `--safe-mode`, starts with defaults, the GPU off and no catalog
  opened, without overwriting the saved file, and offers to reset the settings it skipped. Three
  failed launches in a row offer safe mode on the next one (V02's launch reporting).
- **Done when:** Searching "cache" lists every cache setting, and an install with a display
  profile that crashes the preview can be recovered without a terminal.
- **Depends:** W01, W02.
- **Touchpoints:** `src/preferences.rs`, `src/startup.rs`, `src/main.rs`.
- **Implemented** on macOS and Linux. Settings highlights search matches, shows their sections,
  filters to changed settings, and previews row, section, and app resets before applying them.
  Safe Mode opens an empty workspace with CPU development and sRGB. The Linux X11 desktop
  check verified Shift and `--safe-mode`, the offer after three interrupted starts, and resetting
  an invalid saved display profile through the recovery interface.

### [x] W05 — Export, import and move settings (P1)

- **Problem:** Setting up a second machine means repeating every choice and copying preset
  files by hand.
- **Deliver:** **Export Settings…** writes one `.laikasettings` archive holding app settings,
  shortcuts (W06), export presets, develop presets, metadata presets, keyword sets and external
  editor presets, each optional. **Import Settings…** shows what would change, row by row,
  before applying, and skips machine-specific values (paths that do not exist, GPU adapter,
  display profile) with a note. Settings shows where the files live with a Reveal button.
  Credentials (W42) are never exported.
- **Done when:** A Linux install imports a Mac's archive and ends up with the same presets and
  shortcuts, with the skipped rows listed.
- **Depends:** W01.
- **Touchpoints:** `src/prefs.rs`, `src/presets.rs`, `src/export.rs`, `src/photo_metadata.rs`.
- **Implemented** on macOS and Linux. Settings exports selected groups to one `.laikasettings`
  archive, previews changes and skipped values before importing, and reveals the files through
  **Settings Files…**. The archive carries shortcut sets, including custom sets from W06.
  Verified a Mac-produced archive on Linux, including preset migration,
  platform-specific bindings, unavailable paths, and preservation of existing local presets.

### [x] W06 — Keyboard shortcut editor (P0; L50)

- **Problem:** Every binding is fixed in `shortcuts/catalog.rs`. A left-handed user, a
  non-US keyboard, or someone arriving from another editor cannot change one.
- **Deliver:** A **Keyboard** section listing every command by menu group with its binding,
  searchable by command name and by pressing a key ("what does ⌘E do?"). Record a new binding by
  pressing it; conflicts are checked within the command's focus context using the rule the
  existing uniqueness test applies, and the conflicting command is named with "Reassign" or
  "Cancel". Several bindings per command, as the registry already allows. Named sets: **Laika**
  and **Lightroom-style**, plus user sets that can be duplicated, exported and imported. Menus,
  the shortcut sheet, tooltips and key hints all read the active set. Reset per command and for
  the whole set.
- **Done when:** Rebinding Pick to another key works in the grid, the menu shows it, the
  shortcut sheet shows it, and the old key does nothing.
- **Depends:** W01, W02.
- **Touchpoints:** `src/shortcuts.rs`, `src/shortcuts/catalog.rs`, `src/menus.rs`,
  `src/command_tools.rs`.
- **Implemented** on macOS and Linux. Settings → Keyboard supports text and key search,
  multiple bindings, focus-context conflict review, per-command and set resets, and built-in
  and portable custom sets. Verified that rebinding Pick updates Grid, the menus and the
  shortcut sheet immediately, and that Linux imports a custom set exported on macOS.

### [x] W07 — General: startup, confirmations, language and region (P1)

- **Problem:** Launch behaviour is one choice (which catalog). Dates and distances follow no
  stated rule, the interface is English only, and a dismissed "Don't ask again" cannot be
  brought back.
- **Deliver:**
  - **Startup:** catalog at launch (exists); return to the last view or always open the grid;
    show the Welcome screen; reopen the photo that was in Develop.
  - **Confirmations:** a list of every "Don't show again" notice with its state, and **Reset
    All Warnings**.
  - **Region:** date order, 12- or 24-hour time, first day of the week (Timeline calendar),
    distance and altitude units (Map, metadata), each defaulting to the system's.
  - **Language:** a string table and a language select defaulting to the system's. English
    (UK) and English (US) ship first, which settles "colour" against "color" in the interface.
    Other languages follow once strings are out of the source.
- **Done when:** Timeline headers, metadata dates and export `{date}` tokens all follow the
  chosen date settings, and switching language relabels the app without a restart.
- **Touchpoints:** `src/dates.rs`, `src/timeline/`, `src/map.rs`, `src/photo_metadata.rs`; a
  new strings module.
- **Implemented** on macOS and Linux. General settings control workspace restoration, Welcome,
  the last Develop photo, dismissed notices, language, and regional formats. UK and US English
  update live. Verified that Timeline, metadata, and export filenames use the selected date order
  and that Compare and Survey restore their photo selections.

### [x] W08 — Appearance: accent, density, surrounds and what cells show (P1)

- **Problem:** Appearance is a theme and a scale. What the grid cell, filmstrip and Loupe
  overlay display is fixed, and the photo surround cannot be changed for print judgement.
- **Deliver:**
  - **Interface:** theme and scale (exist; scale becomes continuous); density, compact or
    regular (L50); accent colour; text size independent of scale; reduce motion and increase
    contrast following the system or forced (V28, L53).
  - **Photo surround:** black, dark grey, mid grey, light grey or white, separately for Library
    Loupe, Develop and soft proofing.
  - **Grid cells:** compact or expanded; which badges and lines appear (file name, rating,
    label, flag, dimensions, stack count, edited and keyword badges); tint the cell with the
    label colour.
  - **Loupe information:** two overlays whose lines are chosen from the metadata fields, cycled
    with I as now.
  - **Filmstrip:** ratings, badges and stack counts on or off.
- **Done when:** A user sets a white surround for proofing only, and removes every badge from
  the grid, and both survive a restart.
- **Touchpoints:** `src/ui.rs`, `src/library.rs`, `src/filmstrip.rs`, `src/review.rs`,
  `src/soft_proof.rs`.
- **Implemented** on macOS and Linux. Appearance settings cover fractional interface scale,
  independent text size, density, accent, accessibility overrides, separate photo surrounds,
  Grid and Filmstrip display options, and two configurable Loupe overlays. Verified that a white
  proofing surround and a badge-free Grid survive reopening the app's saved preferences.

### [x] W09 — Library and culling behaviour (P1)

- **Problem:** How culling keys behave is decided in code (`culling.rs` `auto_advance`; confirm
  when it applies), and defaults such as sort order and thumbnail size are remembered per
  catalog but cannot be set for new ones.
- **Deliver:** Advance to the next photo after a flag, rating or label: always, never, or with
  Caps Lock. Whether a rating key pressed twice clears the rating. What Return and double-click
  open (Loupe or Develop). Whether actions apply to the whole selection or the active photo in
  Loupe. Default sort, thumbnail size and Library view for new catalogs. Stack behaviour:
  collapse on import, and whether flags and ratings apply to the whole stack. Timeline day
  boundary (midnight or 4 a.m., today a workspace toggle). Delete: ask every time, or only for
  more than N photos. Colour label names and sets as a catalog setting (W03), with a
  Lightroom-compatible set and a Bridge-compatible set.
- **Done when:** A reviewer who never wants auto-advance turns it off once, for every catalog.
- **Touchpoints:** `src/culling.rs`, `src/library.rs`, `src/stacks.rs`, `src/timeline.rs`.
- **Implemented** on macOS and Linux. Library settings cover culling and opening behavior,
  defaults for new catalogs, stack handling, the Timeline day boundary, delete confirmation,
  and Lightroom and Bridge label sets. Verified that **Never** prevents auto-advance with
  Caps Lock on across catalogs. Deletion at or below the threshold is undoable and keeps originals.

### [x] W10 — Develop defaults and behaviour (P0)

- **Problem:** A newly imported RAW gets one built-in starting point. On Linux and Windows it
  "may open with a darker, flatter look" (release notes), and the cure is choosing a profile on
  every photo. Lightroom users expect to set a default once per camera.
- **Deliver:**
  - **Defaults for new photos:** a global default (profile, lens corrections on, sharpening
    and noise reduction amounts, or any saved preset), overridable per camera model and
    optionally per ISO range. Applied on import and by **Reset**, shown in History as "Default
    settings". **Set Default from This Photo** in Develop.
  - **On import:** apply Auto Tone, apply lens corrections when the lens is recognised
    (`imaging/lensfun.rs`).
  - **Sliders:** scroll wheel adjusts the hovered slider (off by default, since it also scrolls
    the panel); fine-drag modifier; double-click resets.
  - **Viewing:** default zoom steps for click and Space; clipping indicator colours; default
    mask overlay colour and opacity; default crop guide; default before and after layout.
  - **History:** the number of steps kept per photo.
- **Done when:** RAW files from a chosen camera open with the chosen profile on every platform,
  and Reset returns to that default.
- **Depends:** W03.
- **Touchpoints:** `src/develop.rs`, `src/imaging/develop.rs`, `src/imaging/profile.rs`,
  `src/importer.rs`, `src/presets.rs`, `src/history.rs`.
- **Implemented** on macOS and Linux. Develop settings support global and catalog recipes,
  camera and ISO overrides, saved and captured presets, optional import adjustments, slider
  and viewing controls, and history retention. Verified on both platforms that a Nikon D70s
  RAW opens with the chosen ISO-specific profile and Reset restores the recipe. Windows deferred.

### [x] W11 — Import and file handling (P1)

- **Problem:** Preferences sets three import defaults; the rest are whatever the last import
  used.
- **Deliver:** Default mode (Add, Copy or Move). Destination and a dated-subfolder pattern
  built from tokens. A file-name template editor shared with export (`export.rs` tokens) in
  place of the three fixed naming choices. Develop preset, metadata preset and keywords applied
  on import. Build smart previews on import. Stack RAW with JPEG (exists) and which one is on
  top. Ignore rules: file patterns, minimum size, hidden folders. Include video. Open the import
  dialog when a card is detected (V07), and eject the card afterwards. Second copy to another
  drive (W45). For each, "use the last import" stays available.
- **Done when:** A card inserted with the dialog setting on opens import with every option
  already as the user wants, and Start is the only click.
- **Depends:** W01, W03.
- **Touchpoints:** `src/importer.rs`, `src/ingest.rs`, `src/import_sources.rs`.
- **Implemented** on macOS and Linux. Import options can each use a saved default or the last
  import. Verified one-click imports after simulated card arrivals, shared filename templates,
  and checksum verification and rollback across two mounted volumes. Physical card ejection
  remains unverified. Windows deferred.

### [x] W12 — Metadata and XMP (P1)

- **Problem:** The one XMP choice is when to write. What is written, and where, is fixed, and
  "Suggested place names" is filed under Performance.
- **Deliver:** Write XMP automatically or on save (exists). What goes in: develop settings,
  ratings and labels, keywords, location. Where it goes per file type: sidecar for RAW; sidecar
  or embedded for JPEG, TIFF, PNG and DNG. Keyword writing: hierarchy separator, include parent
  keywords, export synonyms. Whether capture-time corrections (V50) are written to originals.
  Read external changes automatically or ask (conflicts shown as now). Default creator and
  copyright applied on import. Suggested place names, Ask or Accept, moved here. Default
  location handling for exports (strip, or keep outside private places, V60).
- **Done when:** A catalog set to embed in JPEG and write sidecars for RAW does so, and
  Lightroom reads both.
- **Depends:** W03.
- **Touchpoints:** `src/xmp_sync.rs`, `src/imaging/xmp.rs`, `src/imaging/portable_xmp.rs`,
  `src/metadata.rs`, `src/keywords.rs`, `src/places.rs`.
- **Implemented** on macOS and Linux. Each catalog can choose XMP fields and storage,
  keyword output, capture-time writes, automatic reads, import credits, and export location
  defaults. ExifTool read the embedded JPEG metadata and the Nikon RAW sidecar on both
  platforms. A camera DNG round-tripped with its original metadata intact. Direct Lightroom
  Classic validation remains pending. Windows deferred.

### [x] W13 — Export and external editors (P1)

- **Problem:** Preferences holds one external editor path; how photos are handed over is
  whatever was used last (`edit_options`). Export has presets but no stated default.
- **Deliver:** A list of external editors, each with a name, application, file type, bit depth,
  colour space, resolution, file-name suffix and "stack with original", shown in **Edit In** as
  a submenu and assignable to shortcuts (W06). Default export preset, default folder, and the
  default after-export action. A default watermark. The preset used by Save a Copy (W35) and by
  copy to clipboard (W34). The default Album encoding preset.
- **Done when:** Two editors with different hand-off formats appear in Edit In and keep their
  own settings.
- **Touchpoints:** `src/edit_in.rs`, `src/external.rs`, `src/export.rs`, `src/export_dialog.rs`.
- **Implemented and verified** on macOS and Linux. The Edit In submenu and keyboard
  shortcuts use each editor’s own file settings, suffix, and stacking choice. The tests
  exercised a 16-bit Display P3 TIFF and an 8-bit sRGB JPEG. Settings stores export and
  new Album encoding defaults, plus the presets for the W34 clipboard and W35 Save a Copy
  commands. Image watermarks work on both platforms. Text watermarks use macOS support.
  Windows deferred.

### [x] W14 — Performance and storage (P1; S18)

- **Problem:** Cache limits are four fixed sizes, caches cannot be moved off a small system
  disk, and there is no single view of what Laika is using.
- **Deliver:** A **Storage** overview with one bar per store (thumbnails, smart previews, map
  tiles, video proxies, models from DW3, logs, backups), each with its size, limit, location,
  Reveal, Purge and Move. Limits as free values. Standard preview size, automatic from the
  display or chosen. GPU on or off (exists) and which adapter when there are several. Worker
  threads: automatic, or leave N cores free. Pause background work on battery. Smart previews:
  build on import, and discard after a number of days unused.
- **Done when:** Moving the thumbnail cache to another drive keeps the thumbnails, and the
  overview's totals match the disk within 1%.
- **Touchpoints:** `src/thumbs.rs`, `src/smart_preview.rs`, `src/tiles_net.rs`,
  `src/imaging/gpu.rs`, `src/app_paths.rs`, `src/preferences.rs`.
- **Implemented and verified** on macOS and Linux. Storage shows allocated disk usage,
  limits, and locations with Reveal, Purge, and Move. Moves through Settings preserve the
  thumbnail files and persist the destination. Cross-filesystem tests measured usage within
  1% of `du`. Performance settings cover display-sized or fixed previews, GPU selection at
  restart, CPU worker sizing, battery pausing, and smart preview retention. The video proxy
  and model rows manage their storage directories for future producers. Windows deferred.

### [ ] W15 — Colour and display (P1; V14)

- **Problem:** One display profile choice covers every monitor, and proofing and hand-off
  colour defaults are per-use.
- **Deliver:** A profile choice per connected display, listed by name, with the active profile
  and why (system, chosen, fallback). Default rendering intent and black-point compensation for
  soft proofing. Default proof profile. Default colour space for export and for Edit In.
  Gamut-warning and clipping colours. HDR preview on capable displays (W32). Windows follows
  V14's deferred work.
- **Done when:** A laptop with an external wide-gamut monitor shows the right profile on each
  when the window moves between them.
- **Touchpoints:** `src/display.rs`, `src/display/`, `src/soft_proof.rs`, `src/imaging/space.rs`.
- [x] **Implementation and automated verification** on macOS and Linux X11. Settings lists
  connected monitors with their active profile and its source. It saves per-display ICC and
  HDR choices, soft-proof defaults, Export and Edit In colour defaults, and warning colours.
  A live window move between two virtual X11 outputs switched the preview between Display P3
  and sRGB within one 8-bit code value. Wayland uses compositor-managed colour. HDR rendering
  belongs to W32. Windows deferred.
- [ ] **Physical two-display verification.** The connected MacBook reported only its built-in
  HDR-capable display. The window-move check on a physical external wide-gamut display is pending.

### [x] W16 — Privacy and network (P0; DV2)

- **Problem:** V20 promised "every network switch in one place". The Privacy tab holds the
  update switch alone, while map tile consent is granted in the Map view. Later features add
  model downloads (DW3) and uploads (DW5).
- **Deliver:** One section listing every reason Laika contacts a server: update checks, map
  tiles and their source, model downloads, publish destinations. Each has its switch, off by
  default; what is sent; the host; and when it was last used. A master **Work offline** switch
  that overrides them all and shows in the status line. Clear downloaded data per row. What
  Save Diagnostics includes, with a preview before saving. A test that fails if a network call
  is made by code not registered here.
- **Done when:** With Work offline on, a packet capture of a full session shows no outbound
  requests, and every feature that wanted the network says so in place.
- **Verified:** Startup, a manual update check, detailed map zoom, and quit produced zero
  outbound Laika packets with Work offline on in Linux and on the MacBook Pro. Model
  downloads and publish destinations appear in Privacy and await their feature implementations.
- **Depends:** W01.
- **Touchpoints:** `src/updates.rs`, `src/tiles_net.rs`, `src/diagnostics.rs`,
  `src/preferences.rs`.

### [x] W17 — Updates (P2; S11, V06)

- **Problem:** Updates are a daily check and a Check Now button, on macOS and Linux.
- **Deliver:** Channel: stable or nightly (the repository already publishes a `nightly` tag).
  Notify only, or download and offer to install where the package allows it. Skip this version.
  Release notes shown in the app. The last check and its result.
- **Done when:** A nightly user is offered nightlies and a stable user is not.
- **Verified:** A MacBook Pro build reporting 0.1.0 received stable 0.2.0 on Stable and the
  rolling nightly on Nightly. Laika downloaded the nightly disk image and verified its size
  and SHA-256. The release check result, notes, and per-build skip are covered on macOS and Linux.
- **Touchpoints:** `src/updates.rs`, `src/prefs.rs` (`updates`).

### [x] W18 — Backups (P1; S16)

- **Problem:** Backups have a schedule, a folder and a count. Nothing verifies one, includes
  settings and presets, or says when the backup drive has been missing for a month.
- **Deliver:** Verify each backup after writing (SQLite integrity check) and show the result.
  Compress backups. Include the settings archive (W05) with each. Keep by count (exists) or by
  age. A notice when the scheduled backup has failed or its folder has been unavailable for
  longer than the schedule. **Restore from Backup…** listing backups with date, size and photo
  count, opening the chosen one as a copy and never over the live catalog.
- **Done when:** A catalog restored from the list opens with its edits, and a corrupted backup
  is reported the day it is made.
- **Verified on macOS and Linux:** Restoring through the backup list opened a copy with the
  saved edit and preserved the newer edit in the live catalog. Tests rejected a corrupted new
  backup during verification and covered retention, overdue folders, and the settings archive.
- **Touchpoints:** `src/save.rs`, `src/catalogs.rs`, `src/db/sqlite.rs`.

### [x] W19 — Advanced, experiments and diagnostics (P2; S14)

- **Problem:** Eight environment variables change behaviour and are documented nowhere a user
  would look. Unfinished features have no way to ship switched off.
- **Deliver:** An **Advanced** section: log level and Open Log Folder; frame-timing and tile
  tracing switches (today `LAIKA_TIMING`, `LAIKA_TRACE_TILES`); Lensfun data location; Open
  Settings File; Reset All Warnings (W07). An **Experiments** list where features from this
  backlog can ship off by default with a one-line description. Environment variables keep
  working, take precedence, and the row says when one is overriding it.
- **Done when:** Every `LAIKA_*` runtime switch has a row, and a row overridden from the
  environment says so.
- **Verified on macOS and Linux:** The Advanced rows identified all eight environment
  overrides, including precedence over the saved log folder and default editor. A Linux
  desktop run wrote frame timings and tile traces using the saved switches and respected
  the Error log level. Experiments use default-off settings entries as features are registered.
- **Touchpoints:** `src/diagnostics.rs`, `src/performance.rs`, `src/imaging/gpu.rs`,
  `src/display.rs`.

### [x] W20 — Settings in help, the palette and the docs (P1)

- **Problem:** The user guide has no page on preferences, and the command palette cannot change
  a setting.
- **Deliver:** A settings reference generated from the registry into `docs/help/settings.md`,
  checked in CI the way the shortcut table is (`update_shortcut_guide`). A **?** on each section
  opening its help. Every boolean and choice setting offered in the command palette ("Turn Off
  GPU Acceleration", "Theme: Light"). Notices that mention a setting link straight to it.
- **Done when:** The reference lists every setting with its default, and CI fails when a setting
  is added without help text.
- **Verified on macOS and Linux:** The generated reference matches all 182 registry entries.
  Tests exercised section Help, notice links to the exact row, and palette changes including map
  consent. The built Help site opens directly to a Settings section.
- **Depends:** W01, W02.
- **Touchpoints:** `src/command_tools.rs`, `src/develop_help.rs`, `docs/help/`, `site/help/`.

### [ ] W21 — Settings on Windows and in the browser (P2)

- **Problem:** Preferences was never verified on Windows, update settings are compiled for
  macOS and Linux only, and the browser build forgets every change on reload.
- **Deliver:** Windows: the window, native key equivalents and file pickers verified, with
  platform rows hidden by the registry's platform field instead of `cfg` in the view. Browser:
  settings stored in the origin's storage, with the rows that need files or a GPU choice
  hidden through `host.rs`.
- **Done when:** A setting changed in the browser build survives a reload, and the Windows
  build passes the same settings tests as Linux.
- **Depends:** W01; V17 for Windows CI.

---

## Epic B — Find and organise

### [x] W22 — People (P1; L39)

- **Problem:** Photos of a person can only be found by keywords typed by hand. Vision already
  finds faces for People masks on macOS (`imaging/detect.rs`), but nothing is indexed.
- **Deliver:** As L39: on-device face detection and grouping, naming with suggestions, a
  **People** view beside Timeline and Map, a person filter in the filter bar and smart
  collections, and names written as keywords under a "People" parent when the user asks. The
  index is stored in the catalog and deleted when the feature is turned off.
- **Settings:** People on or off per catalog (off by default); scan on import or on demand;
  write names to XMP; Delete People Data.
- **Done when:** Naming a person in five photos surfaces most of their other photos as
  suggestions on the test set, on macOS and Linux.
- **Verified on macOS and Linux:** After confirming five photos each for three people in the
  Labeled Faces in the Wild sample, People suggested all 36 held-out photos with no false matches
  in the sample. Desktop tests also covered naming, the Person filter, writing a People keyword
  to XMP, and deleting the index when the catalog opts out.
- **Depends:** DW3.
- **Touchpoints:** new `src/people.rs`, `src/imaging/detect.rs`, `src/filter.rs`, `src/smart.rs`.

### [x] W23 — Find similar photos (P2)

- **Problem:** V52 folds bursts and exact duplicates in the Timeline. Nothing answers "show me
  other pictures like this one" or finds the same scene shot on different days.
- **Deliver:** **Find Similar** on any photo, returning a ranked set as a temporary source that
  can be saved as a collection. A local image-embedding index built in the background. Near
  duplicates across folders offered for stacking, with the sharper frame suggested on top.
- **Settings:** build the index on import, on demand, or never; index size shown in Storage
  (W14).
- **Done when:** On a 50 000-photo catalog the result appears in under a second after the index
  is built.
- **Verified on macOS and Linux:** The first ranked Library draw took 133 ms on the MacBook Pro
  and 741 ms on Ubuntu with a prebuilt 50 000-photo index. The real-model test ranked a softened
  copy ahead of an unrelated image and suggested the sharper frame as the stack cover. The
  Library test saved the result to a collection and verified stacking and undo. The indexed
  search joins the [catalog performance checks](docs/catalog-performance.md).
- **Depends:** DW3, V27's budgets.

### [x] W24 — Split and merge catalogs (P1)

- **Problem:** A trip edited on a laptop cannot be brought into the main catalog, and a client's
  job cannot be handed over as its own catalog. Laika imports Lightroom catalogs
  (`src/lightroom.rs`) but not its own.
- **Deliver:** **Export as Catalog…** for a selection, folder or collection, with options to
  include originals and smart previews. **Import from Catalog…** with a preview of new, changed
  and unchanged photos, and a choice per conflict of replacing settings, keeping both as a
  virtual copy, or skipping. Collections, keywords, stacks, places and history come across.
- **Done when:** A shoot edited in an exported catalog on a second machine merges back with
  every edit, and no photo is duplicated.
- **Verified on macOS and Linux:** Exported a shoot on Ubuntu, edited it on the MacBook Pro,
  then merged it back on Ubuntu. Develop settings, mask coverage, history, snapshots,
  collection changes, keywords, and places survived. Re-import kept the same photo count.
  The File menu, conflict choices, portable originals, and offline smart previews passed on
  both platforms. Windows remains deferred.
- **Touchpoints:** `src/catalogs.rs`, `src/db/sqlite.rs`, `src/copies.rs`, `src/importer.rs`.

### [x] W25 — Watched folders (P1)

- **Problem:** Synchronize Folder (`folders_panel.rs`) runs when asked. A folder fed by a phone
  sync, a scanner or a tethering utility has to be synchronized by hand each time.
- **Deliver:** Mark a folder as watched. New files are added in the background through the
  normal import path with the folder's chosen develop and metadata presets, appear under
  Previous Import, and are reported in Activity. Moves and deletions outside Laika are noticed
  and offered for review, never applied silently.
- **Settings:** the watched-folder list with per-folder presets; pause all watching; include
  subfolders.
- **Done when:** A file dropped into a watched folder appears in the grid within five seconds
  without a click, on macOS and Linux.
- **Verified on macOS and Linux:** A dropped photo reached Grid in 1.62 s on the MacBook Pro
  and 1.57 s on Ubuntu. Both app tests applied the configured presets, showed the new
  photo in Previous Import and the batch in Activity, and exercised pause, subfolders,
  relinking, and explicit removal after review. Windows remains deferred.
- **Touchpoints:** `src/folders.rs`, `src/folders_panel.rs`, `src/ingest.rs`, `src/activity.rs`.

---

## Epic C — Develop

### [ ] W26 — Remove: paint over an object and it goes (P1; V37)

As V37. Its patch-based fill ships first and needs no model. A model-based fill follows under
DW3 as an option on the same tool, so a stroke made with one can be re-rendered with the other.

- **Settings:** fill method default; show the source overlay.
- **Depends:** V29 (done).
- **Patch-based pass:** Develop has a Remove brush with saved strokes, visibility and deletion,
  and a source overlay. Blend patch adapts the donor colours to the boundary and Copy patch
  preserves them.
- **Verified on macOS:** Headless tests covered painting, changing the fill, hiding, deleting,
  undo, and reopening the catalog. Synthetic sky and grass repairs passed preview, zoom-tile,
  and 16-bit export checks. Tests used a temporary build with compatibility shims for missing
  mkit APIs and placeholders for unrelated sample assets.
- **Remaining:** Verify the patch-based pass on Linux and add the local-model option under DW3.

### [ ] W27 — Enhance: denoise, RAW detail and super resolution (P2; L46)

As L46. The result is a new linear DNG or TIFF stacked with its original, so the settings model
is untouched.

- **Settings:** output format and location; stack with original; run on GPU or CPU.
- **Depends:** DW3.
- **CPU pass:** Photo → Enhance offers 2× Super Resolution and Denoise through Tract.
  Each model uses DW3's download consent and integrity checks. Activity reports progress
  and handles cancellation. Enhance writes a separate 16-bit linear TIFF and adds it to
  the catalog, with an output-folder preference and optional stacking.
- **Verified on macOS:** The pinned super-resolution model passed a tile-boundary test.
  A headless app test wrote a 42 × 30 TIFF from a 21 × 15 source and reopened it in the
  original's stack. The pinned denoiser reduced error on a synthetic noisy patch at its
  original dimensions. The TIFF test checked 16-bit values and the embedded linear ICC
  profile. The settings registry, generated settings guide, and network-consent checks
  passed. Tests used the same temporary compatibility build as W26.
- **Remaining:** RAW Details needs RAW sensor data before demosaicing. Verify improvement
  over L20 on the ISO 12 800 fixture and verify on Linux. Linear DNG and a GPU backend
  still need implementation and interoperability checks.

### [x] W28 — Merge to HDR and panorama (P2; L44)

As L44. Auto-stacking by capture time (L35) proposes brackets; **Photo → Merge** works on the
selection and runs in Activity.

- **Settings:** default alignment, deghost amount and projection; stack the result with its
  sources.
- **Implemented:** Photo → Merge offers HDR, Panorama, and HDR Panorama. A selected capture-time
  stack supplies the HDR bracket. HDR Panorama combines two or more bracket stacks. Jobs run in
  Activity and save a separate linear DNG with source IDs and names in Develop history. Panoramas
  support perspective, cylindrical, and spherical projections, with boundary warp, colour-based
  edge fill, or an automatic crop. Alignment can use overlaps across a break in capture order.
  Blending favours the interior of each frame to reduce ghosting. Control–Shift–H starts HDR with
  the current defaults.
- **Verification:** The macOS compatibility build covered synthetic bracket recovery, deghosting,
  a six-frame stitch, edge treatment, and the headless catalog workflow. Apple’s RAW reader also
  opened the full-size DNG. The Laika reader preserved values above diffuse white for Develop.
  The settings reference and generated shortcut table matched their registries.
- **Handheld check:** Six frames from the Hugin library sample and six from the OpenCV boat
  sequence stitched in all three projections. The boat sequence showed a continuous shoreline
  and horizon in the cylindrical preview. Moving pedestrians still showed some ghosting in the
  library sample. [Hugin handheld sample](https://hugin.sourceforge.io/tutorials/multi-row/en.shtml)
  · [OpenCV boat sequence](https://github.com/opencv/opencv_extra/tree/4.x/testdata/stitching)
- **Platform checks:** The headless macOS and Linux catalog workflows completed the Merge
  activity, stacked the result with the six library sources, recorded their provenance, and
  reopened the linear DNG in all three projections. HDR also passed on both platforms.

### [ ] W29 — Point Colour (P1)

- **Problem:** The Colour Mixer changes eight fixed hue bands. A specific colour, such as one
  skin tone or one shade of foliage, cannot be picked and changed on its own. Lightroom presets
  that carry Point Colour are recognised by name only (`presets.rs`).
- **Deliver:** A picker that samples a colour from the photo and gives hue, saturation and
  luminance shifts with a range for each, several swatches per photo, usable globally and inside
  a mask. Read and written as Lightroom's Point Colour fields in XMP.
- **Done when:** A red jacket changes hue without the skin beside it moving, and a Lightroom
  preset with Point Colour renders within tolerance of Lightroom's output.
- **Implemented:** The picker in Colour Mixer and Masks samples the develop pipeline before
  grading and display conversion. Each photo and mask can hold eight swatches, with independent
  hue, saturation and luminance shifts and ranges. Develop history and the catalog retain
  swatches. Global swatches travel with Colour Mixer settings and use Lightroom's
  `crs:PointColors` and `crs:ColorVariance` in presets and photo XMP.
- **Verification:** Six Point Colour tests passed in the macOS compatibility build. The
  jacket test changed the red while preserving adjacent skin and the red outside the mask.
  The tests also exercised the headless picker, 16-bit masked output, global CPU and GPU
  agreement, and XMP preset and sidecar round-trips.
- **Reference comparison:** The Point Colour stage averaged 0.10–1.07 ΔE00 across 14
  single-feature Camera Raw 18.7 chart cases when both used Camera Raw's unedited patch RGB
  as the input. The largest 95th-percentile error was 4.23 ΔE00.
  [Camera Raw reference renders](https://github.com/pch/rawmakase/blob/964abf4751e6d51d6618a08d450059ecd656c3d6/tests/corpus/camera-raw/synthetic-d65.json)
- **Remaining:** Lightroom mask XMP exchange and an end-to-end Lightroom render comparison.
  Local swatches are stored in Laika's masks. Linux verification is pending.
- **Touchpoints:** `src/point_colour_panel.rs`, `src/imaging/point_colour.rs`,
  `src/imaging/gpu/core.wgsl`, `src/presets.rs`, `src/metadata.rs`.

### [x] W30 — Creative LUTs as profiles (P1)

- **Problem:** Looks distributed as `.cube` files cannot be used. The profile browser offers
  camera and built-in profiles only.
- **Deliver:** Import `.cube` (1D and 3D) into the profile browser as creative profiles with an
  Amount slider, stating the colour space each expects. Thumbnails are rendered from the active
  photo like presets. Profiles export and import with settings (W05).
- **Done when:** A 33-point LUT applies with no visible banding on a gradient test image, on
  the CPU and GPU paths alike.
- **Implemented:** The profile browser imports 1D and 3D `.cube` files, including a 1D shaper
  followed by a 3D table. The import choice sets the LUT's input and output encoding to sRGB,
  Linear sRGB, or Rec. 709 (gamma 2.4). Creative LUT tiles show that encoding and use the active
  photo for thumbnails and hover previews. They use the existing Amount control. The
  **Develop presets and profiles** group in Settings archives carries the LUT data and
  favourites along with the presets that refer to them.
- **Verification:** Five feature tests passed in the macOS compatibility build. A 33³ LUT on a
  1,600-sample gradient retained over 1,200 distinct red levels in both 16-bit render paths,
  with no adjacent red step reaching one 8-bit code value. CPU and GPU values agreed within
  three 16-bit levels. The profile browser and settings archive round-trip also passed.
  Linux verification is pending.
- **Touchpoints:** `src/imaging/profile.rs`, `src/look_panels.rs`, `src/imaging/gpu/`.

### [ ] W31 — Film negatives (P2)

- **Problem:** A scanned or camera-copied negative has to be inverted in another program
  before Laika is any use.
- **Deliver:** A **Negative** mode in the Basic panel: sample the film base, invert, and
  balance per channel, for colour and black-and-white stock, with the usual controls working on
  the positive afterwards. Sync across a roll.
- **Done when:** A roll of camera-scanned colour negatives is converted by setting one frame and
  syncing, with neutral greys on the test strip.
- **Implemented:** Basic offers Colour film and Black-and-white film. The film-base picker shows
  the uncropped scan and restores the working crop after sampling. Colour film can be calibrated
  from a neutral patch or adjusted per channel. Density is measured in linear ProPhoto RGB before the
  normal Develop controls, and **Sync film calibration** copies only the film setup to other
  selected frames.
- **Verification:** The macOS compatibility build passed the three-frame synthetic roll
  test. The greys stayed neutral after sync, and the recipient frames kept their own crops
  and exposure. The tile, 16-bit output and GPU paths also passed.
- **RAW check:** Two public camera scans converted on the CPU and GPU, with near-neutral
  sampled patches after calibration. Some highlights retained a pink cast.
  [Nikon D750 scan by Joachim Braun](https://discuss.pixls.us/t/negadoctor-color-negative/43472)
  [Canon RAW scan by Hans Petter](https://discuss.pixls.us/t/negatives-and-color-profiles/20293)
- **Remaining:** Verify one calibration across a real camera-scanned roll with a neutral
  reference strip, and run the workflow on Linux.
- **Touchpoints:** `src/imaging/develop.rs`, `src/imaging/negative.rs`, `src/negative_panel.rs`,
  `src/sync_settings.rs`.

### [ ] W32 — HDR editing and output (P2)

- **Problem:** Highlights above display white are tone-mapped away, even on a display that can
  show them and for files that carry them.
- **Deliver:** An HDR toggle in Develop that extends the histogram and the highlight range on a
  capable display, a preview of the SDR rendition, and export as AVIF or JPEG with a gain map so
  one file serves both kinds of screen.
- **Settings:** HDR preview on or off per display (W15); default SDR rendition.
- **Done when:** An exported file shows extended highlights in an HDR-capable browser and a
  normal picture elsewhere.
- **Depends:** V14 on each platform.
- **Implemented:** Develop's **HDR** toggle adds four stops above SDR white to the histogram
  and extends the Highlights adjustment. **Preview SDR** shows the tone-mapped rendition.
  On macOS the native preview follows the active display's HDR preference. JPEG and AVIF
  exports can embed a gain map alongside the sRGB rendition.
- **Verification:** Chrome on the MacBook Pro's XDR display rendered the brightest test patch
  at 3.33× SDR white in both exports. Forcing the SDR rendition in the same window measured
  0.99×. libultrahdr and libavif independently recognised the gain maps. The serial HDR suite
  and the film-negative regression tests passed on the macOS compatibility build.
- **Remaining:** Linux and Windows still need native HDR output surfaces. The extended
  histogram, SDR preview and gain-map export are independent of native display output.
  HDR and its SDR rendition use the standard Develop preview resolution when zoomed.

### [x] W33 — Focus and exposure aids (P2)

- **Deliver:** Focus peaking in Loupe and Develop; the focus point recorded by the camera where
  EXIF has it; zebra stripes at a chosen level; a waveform and RGB parade as alternative
  histogram views; a grid, thirds and custom aspect guides in Loupe.
- **Settings:** peaking colour and threshold; zebra level; default scope.
- **Done when:** A culler can tell which of two frames is sharper at Fit.
- **Implemented:** Viewing aids in Loupe, Compare and Develop provide peaking, camera focus
  markers, zebras, and grid, thirds and adjustable aspect guides. Develop can show the
  histogram, a luma waveform or RGB parade. Settings controls the peaking colour and
  threshold, zebra level and starting scope.
- **Verification:** At Fit in the headless Compare test, peaking marked over four times as
  many pixels on the sharp frame as on the soft frame. The Canon EOS JPEG, CR2 and CR3
  samples and a Nikon Z7 NEF matched the coordinates reported by ExifTool. [Canon test
  samples](https://github.com/exiftool/exiftool/tree/master/t/images) · [Nikon Z7 samples](https://rawsnap.org/cameras/nikon-z7)
- **Coverage:** Camera markers require stored coordinates in a supported format. EXIF
  subject locations use a separate marker. Peaking and zebras analyse the developed
  preview. Develop uses its SDR surface while drawing the aids. Tests ran on macOS.
- **Touchpoints:** `src/view_aids.rs`, `src/imaging/view_aids.rs`, `src/imaging/camera_focus.rs`,
  `src/review.rs`.

---

## Epic D — Output and sharing

### [ ] W34 — Clipboard and drag-out (P1; V41)

As V41. The rendition copied or dragged follows the preset named in Settings (W13).

- **Settings:** copy as: size, format and colour space; what a plain drag exports and what the
  modifier does.
- **Implemented:** Copy Photo in Loupe and Develop and Paste Photo into the catalog’s sibling
  `Clipboard` folder. Copy and rendered drag-out use the same named preset. A plain drag
  defaults to a rendered file and Option or Alt defaults to a copy of the original. Drag
  recipients can move the staged file without affecting the catalog’s source. Location
  privacy still applies to the original-file action.
- **Verification:** On macOS, the clipboard shortcuts followed the chosen preset in Loupe
  and Develop and pasted into an empty catalog. Native pasteboard tests checked both image
  representations. Drag payload tests checked dimensions, ICC profile, privacy and source
  preservation. The focused suite passed 24 tests.
- **Remaining:** GPUI supplies native grid drag-out on macOS and Wayland. X11 and Windows
  drag-out still need platform support. Verify paste into a desktop chat app on each platform.
  Linux clipboard writes use `wl-copy` on Wayland and `xclip` on X11.

### [x] W35 — Save a Copy, and export with a live size (P1; V42)

As V42.

- **Settings:** the default format and quality for Save a Copy; save beside the original or in
  a chosen folder.
- **Implemented:** Save a Copy renders the active photo using its named preset and any format
  or quality overrides. The save dialog starts beside the source or in the configured folder.
  macOS exposes format and quality in the save panel. Linux and Windows show the options
  before the system picker. Save a Copy uses ⇧⌘S or Ctrl+Shift+S, and Synchronize Develop
  Settings adds Option or Alt to its previous shortcut.
- **Export preview:** The active photo’s preview, dimensions, and byte count come from an
  in-memory encode with the current export settings.
- **Verification:** The macOS production build checked successfully and 35 focused tests
  passed. The headless tests exercised the Develop shortcut, destination defaults, original
  protection, and the preview’s dimensions and byte count. Linux and Windows desktop dialogs
  still need a runtime check.

### [x] W36 — Annotate: text, shapes and placed images (P1; V39, V15)

As V39, and V15's rasteriser is its first step, which also gives Linux and Windows their text
watermarks.

- **Settings:** default font, size and colour; the list of fonts offered (bundled, system, or
  both).
- **Implemented:** Develop’s Annotate tool supports styled text, rectangles, ellipses, lines,
  arrows, and embedded images. The layer list controls stacking and visibility. Layers stay
  editable in Develop settings, move through Copy Develop Settings, and use crop-relative
  coordinates so they remain positioned as the crop changes.
- **Output:** Laika draws annotations at the requested output resolution after resizing
  and sharpening. Text annotations and export watermarks share the Rust font rasterizer.
- **Verification:** The macOS production check and 26 focused tests passed. They cover
  adding text and a placed image in Develop, retaining the image after its source is removed,
  copying layers, cropped export, and watermark rasterization. Annotated photos use the
  standard Develop preview at high zoom. Linux and Windows watermark output still needs a
  runtime comparison.

### [x] W37 — Cut out the subject (P1; V38)

As V38. On macOS it can ship as soon as the checkerboard view and alpha export exist; elsewhere
it waits for V16 under DW3.

- **Implemented:** Photo → Remove Background uses Vision’s scaled subject matte and opens
  the editable cutout in Masks. Refine with an Add or Subtract brush. Choose transparency,
  a solid colour, or a blurred background.
- **Output:** PNG and TIFF preserve alpha at either bit depth. JPEG and other colour-only
  output flatten transparent cutouts onto white. The matte follows crop and geometry changes,
  and resampling uses premultiplied pixels to keep the edge clean at smaller export sizes.
- **Verification:** The macOS production check and 18 focused tests passed, including 8- and
  16-bit PNG and TIFF alpha round trips and a 2615 × 3269 Vision portrait export inspected at
  100% along the hairline. Cutouts use the standard Develop preview at high zoom. Linux and
  Windows subject detection still depends on V16 under DW3.

### [x] W38 — Borders, canvas and sizes for sharing (P2; V40)

As V40, with the border drawn by W36's overlay stage so one code path draws every addition.

- **Implemented:** Export offers a pixel-width border and inner mat with independent colours,
  plus 1:1, 4:5, and 9:16 canvases with solid or blurred padding. The photo fits without
  cropping. Annotations and watermarks retain their positions on the photo inside the frame.
- **Presets:** Instagram Square (1080 × 1080), Instagram Portrait (1080 × 1350), and Instagram
  Stories (1080 × 1920). Framing is saved in user presets and previous export settings.
- **Verification:** The macOS production check and 17 focused tests passed. They cover
  preview and export dimensions, preset loading, crop and annotation placement, cutout alpha,
  and HDR gain maps. A 1080 × 1920 portrait export was visually checked with a border, mat,
  and blurred padding.

### [x] W39 — JPEG XL and HEIC output (P2)

- **Problem:** Export offers JPEG, PNG, TIFF, WebP and AVIF. JPEG XL is absent, and HEIC is
  read (V13) but not written.
- **Deliver:** JPEG XL export, including lossless and 16-bit; HEIC export where the platform
  provides an encoder. Both offered through `FileType::offered`, so a platform without the
  encoder does not show them.
- **Done when:** A 16-bit JPEG XL round-trips through Laika's own decoder within tolerance.
- **Touchpoints:** `src/export.rs`, `src/imaging/encode/`, licence notices.

- **Implemented:** Desktop Export offers lossy and lossless JPEG XL at 8 or 16 bits per
  component, with ICC profiles and cutout alpha. Laika reads the files back through its
  JPEG XL decoder for preview and re-import.
- **HEIC:** Availability follows ImageIO on macOS, the libheif HEVC encoder on Linux, and
  the WIC HEIF and HEVC codecs on Windows. Windows HEIC output uses sRGB. The live preview
  estimates file size because the system HEIC encoder can vary between runs.
- **Verification:** The macOS build check and 20 focused tests passed, including a
  bit-exact 16-bit JPEG XL re-import, 16-bit cutout alpha, and Display P3 JPEG XL and HEIC
  portrait exports. The libheif encoder passed a standalone runtime check. The Windows
  WIC adapter passed cross-target type checking.

### [x] W40 — Print and contact sheets (P2; L41)

As L41, starting with the part most people need: one photo on a page with margins and a
caption, and a contact sheet, both to the system print dialog and to PDF or JPEG.

- **Settings:** default paper, margins, printer profile and intent (W15); print sharpening.
- **Implemented:** File → Print previews single-photo pages and paginated contact sheets with
  captions. The same layout supplies 300 ppi PDF and JPEG output. PDFs can retain 16-bit colour,
  and file output embeds the chosen printer ICC profile.
- **Defaults:** Paper, margins, sharpening, profile, and rendering intent can be saved for the
  catalog. New layouts use the soft-proof profile and intent until print defaults are saved.
- **System print:** macOS uses PDFKit, Linux uses the desktop print portal, and Windows uses the
  system print dialog and printer driver.
- **Verification:** The macOS production check and 24 focused tests passed. An A4 4×5 contact sheet
  put the 21st photo on page two, and the single-photo 16-bit CMYK PDF matched its 300 ppi JPEG
  layout on visual inspection. PDFKit prepared a native print operation. The Linux and Windows
  print adapters passed cross-target type checking. Two broader settings tests also failed on
  the W39 baseline.

### [x] W41 — Slideshow (P2; L42)

As the slideshow half of L42. The Album module covers the web gallery half.

- **Window → Slideshow** plays developed still photos from the current source in its filtered
  sort order. Space pauses and resumes, the arrow keys step, and Esc closes.
- Laika remembers slide duration, Cut or Fade, background colour, the caption field, and
  whether playback loops.
- The player opens a dedicated full-screen window and prefers a display other than the Library
  window. Wayland compositors without layer-shell support choose the output for a normal
  full-screen window.
- Video export follows using the FFmpeg path in `src/video.rs`. W46 tracks the general-purpose
  secondary Library and Develop window.
- Seven focused macOS tests passed, covering full-screen playback, filtered source order,
  pause and resume, missing photos, looping, display selection, documentation and print
  regressions. The Linux and Windows window placement code passed cross-target type checks.
  A physical second display was unavailable for verification.

### [x] W42 — Publish collections (P2; L40, DW5)

As L40: a collection that knows what it last published and sends only what changed, to a
folder, to S3-compatible storage, and to SFTP. Album's Re-export (A10) already tracks changes
per file; publishing an Album to a destination reuses it.

- On macOS and Linux, **File → Publish Collection or Album** sends to a folder, S3-compatible
  storage, or SFTP. A catalog records each delivered file so a retry sends only work that
  remains. Albums reuse Re-export’s renditions and publish the page after its images.
- **Settings → Privacy → Publish destinations** lists each destination and its last network
  use. Network transfers require both the global switch and approval of the exact destination.
  Work offline pauses network transfers, and login details use the platform keychain.
- A collection delivers edited sRGB JPEGs without embedded photo metadata. Previously delivered
  files stay in place when a photo leaves a collection.
- Ten focused macOS tests passed. The incremental test marked a single Develop edit as
  modified and delivered only that JPEG. The transport passed a Linux type check, and
  loopback fixtures verified signed S3 uploads and SFTP file replacement.

---

## Epic E — Capture and devices

### [x] W43 — Tethered capture (P2; L45)

On macOS and Linux, **File → Tethered Capture** watches the camera utility’s output folder
through W25. Laika applies a Develop preset as stills arrive and shows them in a dedicated Loupe.
The Loupe prefers a second display and opens in a separate window on a single display.

- The catalog remembers the session folder, filename prefix, Develop preset, and follow choice.
  A filename prefix creates numbered, verified copies in the Captures subfolder.
- Pause Following holds the current frame while imports continue. Follow Newest catches up, and
  closing the Loupe ends the session.
- Direct camera control follows the vendor SDK licence review.
- Nine focused macOS tests passed, including the session setup, numbered delivery, preset
  application, follow controls, and cleanup of uncommitted copies. The shared display placement
  code type-checked on Linux and Windows. Verification used file drops on a single display.

### [ ] W44 — Phones as import sources (P2)

- **Implemented:** Import lists USB media devices through Image Capture on macOS, Windows
  Portable Devices on Windows, and GVfs on Linux. Device import copies selected originals into
  the destination and uses the existing file filters, capture metadata, duplicate checks,
  copy verification, and second-copy option.
- **Verification:** Staging and ingest tests on macOS and Linux covered capture times, duplicate
  content and incomplete transfers. The Windows device adapter type-checked for x86-64.
- **Remaining:** Confirm discovery and end-to-end imports from an Android phone and an iPhone
  on physical hardware, including capture timestamps and re-imports.

### [x] W45 — Second copy and verified import (P1)

- **Implemented:** Copy and Move can write a second copy to a separate volume. Verification
  compares each destination with the source checksum, including XMP sidecars. Move always
  verifies. A failed second copy rolls back the corresponding primary copy and keeps the source.
- **Import report:** Lists failed files and their reasons. An import from a detected card shows
  **Safe to format** after it verifies copies of all card files off the card and records the
  import. Unverified or skipped files, failed copies, and catalog references on the card keep
  the report at **Do not format**.
- **Verification:** Simulated one-byte corruption in each destination on macOS and Linux.
  Both failures flagged the affected photo and kept its original. The catalog workflow also
  confirmed that filtered files block the format clearance. The Windows volume check type-checked.

---

## Epic F — Workspace

### [x] W46 — A second window (P1; L51)

- **Implemented:** **Window → Second Window** on macOS and Linux opens Loupe at Fit, Grid,
  Compare, or Survey over the main catalog. Lock holds the current photo in Loupe. Full screen
  keeps the main workspace and its Develop panels available.
- **Settings:** The catalog remembers the second window's display and view. General settings
  choose the default view and can open the window at launch when another display is present.
  The window closes when its display disappears.
- **Verification:** App tests covered rapid selection and flag changes, all four views, locking,
  reopening, and simulated display removal. The native X11 test opened the preview on a second
  virtual display while the main window stayed in Grid. Physical display removal remains untested.

### [x] W47 — Cull mode (P1)

- **Problem:** Culling a shoot uses the same views as everything else. The fastest path
  (full-screen photo, one key per decision, bursts taken together) has to be assembled from
  Loupe, Lights Out and shortcuts.
- **Deliver:** A full-screen mode over the current source: the photo, a thin filmstrip, and the
  flag, rating and label state. One key per decision with auto-advance (W09). Bursts and stacks
  are shown side by side so the keeper is chosen in one step. A 100% focus inset that follows
  the pointer or the camera's focus point (W33). A running count of kept, rejected and
  undecided, and a summary on exit with "Show rejects" and "Stack the rest".
- **Done when:** 500 frames are culled without leaving the keyboard, and one Undo reverses each
  decision (V22).
- **Touchpoints:** `src/review.rs`, `src/culling.rs`, `src/stacks.rs`, `src/kept.rs`.
- **Library → Cull Mode** (Shift+C) on macOS and Linux holds the starting
  filtered order while flags, ratings and labels change. It reuses the Library auto-advance
  setting and shows a thin filmstrip, running flag counts and a native-pixel focus inset (F).
  Existing stacks and two-second bursts appear side by side. Enter chooses a keeper and rejects
  the other frames in the group as one undoable operation. Esc opens the summary with
  **Show rejects** and **Stack the rest**. Catalog undo retains 512 operations.
- macOS tests verified 500 keyboard decisions and 500 individual Undos, plus burst and stack
  review, the native-pixel inset, and both summary actions. Linux passed a compile check before
  Docker stopped responding during the runtime test build.

---

## Epic G — Automation and extensibility

### [x] W48 — A command line (P1; DW4)

- **Problem:** Every export needs the window. The binary accepts files to open and a few
  maintenance flags.
- **Deliver:** `laika export` (a catalog, a collection or files, with a named export preset),
  `laika import`, `laika backup`, `laika settings get|set|list` over the registry (W01), and
  `laika catalog info`. No window is opened, the catalog lock (`db/catalog_lock.rs`) is
  respected, progress goes to standard error, and exit codes are documented.
- **Done when:** A cron job exports a smart collection nightly while the app is closed, and
  fails with a clear message while the app holds the catalog.
- **Touchpoints:** `src/main.rs`, `src/startup.rs`, `src/export.rs`, `src/ingest.rs`.
- The macOS and Linux executable accepts the five headless commands before desktop startup.
  Export resolves smart-collection membership at run time and uses the named preset. Import
  adds files in place or makes verified copies, and backup uses the verified catalog archive.
  Settings use the same registry validators and catalog overrides as the app.
- The display-free Linux executable exported a smart collection with a saved preset and
  returned exit code 1 with a clear message while a separate process held the catalog lock.
  The same run verified dated copies, smart-preview fallback, backup, settings, and catalog info.
  macOS tests also covered duplicate detection, catalog and app setting scopes, and restoring
  a verified backup.

### [x] W49 — Actions (P2; DW4)

- **Problem:** Repeated chores such as "apply this preset, add this keyword, export with this
  preset, move to this collection" are done step by step each time.
- **Deliver:** A named sequence of existing commands with their parameters, built from a list,
  run on the selection from the Photo menu, the palette or a shortcut (W06), and offered as an
  after-import and after-export step. One Action is one Undo step. Actions export and import
  with settings (W05) and run from the command line (W48).
- **Done when:** A four-step delivery routine runs on 200 photos from one shortcut and shows as
  one job in Activity.
- **Touchpoints:** `src/command_tools.rs`, `src/shortcuts/catalog.rs`, `src/undo.rs`,
  `src/activity.rs`.
- **Photo → Manage Actions** builds and orders Develop preset, keyword, export preset, and move
  steps. On macOS and Linux, run a saved Action from **Photo → Run Action**, the Command Palette,
  a shortcut, or `laika action run`. After-import and after-export Actions work in the desktop
  and catalog CLI workflows. Exports within an Action do not start another Action.
- Settings archives transfer definitions and shortcuts with App settings. Automatic triggers
  remain local. Catalog edits commit together after delivery and take one Undo step. Exported
  files remain on disk.
- macOS verified creation through the Actions dialog and ran the four-step workflow on 200
  photos from one shortcut, with one Activity job and one Undo. The display-free Linux run
  verified CLI delivery, catalog locking, and import and export triggers.

### [x] W50 — Plug-ins (P2; L48)

As L48, designed after W48 and W49 have shown which extension points are wanted. Each plug-in's
permissions are listed and revocable in Settings, and any network access is a row under W16.

- macOS and Linux use the [v1 WebAssembly interface](docs/plugins.md) for export destinations,
  metadata providers, and catalog scripts. Catalog changes from a desktop run share one Undo.
- **Settings → Privacy → Plug-in uploads** shows permissions and the last upload attempt.
  Approval pins the package and endpoint. Uploads default to off and follow **Work offline**.
- Verified approval, a persistent custom Metadata field, revocation, and Undo in a GPUI test.
  The display-free Linux CLI ran all three sample packages and delivered a JPEG to a local HTTP
  receiver. It blocked uploads when offline, disabled, or revoked and rejected HTTP redirects.

---

## Epic H — Video

### [x] W51 — Adjust and export clips (P2)

- **Problem:** L47 delivered import, playback, trim and still capture. A clip cannot have its
  exposure or white balance corrected, and Export does not include video.
- **Deliver:** A reduced Develop for clips (white balance, exposure, contrast, saturation, a
  profile or LUT from W30) previewed on the current frame; export through FFmpeg with presets
  for size and codec; clips included in a mixed export with their own preset.
- **Settings:** FFmpeg location (system, or a chosen binary); default video export preset.
- **Done when:** A corrected, trimmed clip exports with its audio and matches the preview frame
  within tolerance.
- **Touchpoints:** `src/video.rs`, `src/video_loupe.rs`, `src/export.rs`.
- **Verified:** On macOS, clip adjustments and trim survive a catalog reload and adjustments
  can be undone. A graded and trimmed H.264 clip retained its audio and matched the first
  preview frame within a mean absolute difference of 8 RGB levels. The display-free Linux CLI
  verified mixed JPEG and video delivery, H.264, HEVC and VP9, the chosen FFmpeg executable,
  and byte-for-byte Originals export. See [the video guide](docs/help/video.md).

### [x] W52 — Browsing clips (P2)

- Grid scrubs clips and collapsed motion stacks. The chosen poster frame is saved in the catalog.
- Slideshows play clip trim ranges with their video adjustments and audio, then advance.
- Import groups exported Live Photo file pairs by source folder and basename and extracts
  supported embedded Motion Photo companions. Each pair stacks with its still on top.
- Verified Grid scrubbing, poster persistence, and pause, resume and advance with a trimmed
  slideshow clip on macOS. The Linux CLI verified both import paths, persistent stack order,
  duplicate checks, and original file preservation. See [the video guide](docs/help/video.md).

### [x] W53 — FFmpeg without a terminal (P1)

- **Problem:** Video features depend on a system FFmpeg. A user without one gets less, and
  installing it means a package manager.
- **Deliver:** Detect FFmpeg at launch and say plainly in the video views when it is missing,
  with a per-platform way to get it. Decide, with a licence review (S24), whether a build can be
  bundled or downloaded on request under DV2.
- **Done when:** A fresh install either plays a clip or says in one sentence why not and what
  to do.
- **Touchpoints:** `src/video/`, `packaging/`, `THIRD-PARTY-NOTICES.md`.
- Laika checks FFmpeg, FFprobe and FFplay at launch. The video setup notices and Settings offer
  platform installation help and a recheck. Installation links respect **Work offline**.
- S24’s FFmpeg review records the decision to use user-installed builds.
  [Distribution decision](packaging/README.md#ffmpeg-distribution-decision-w53--s24)
- Verified missing, configured and installed tools, the macOS setup controls and recheck, and Linux
  video import and export. Confirmed the Apple silicon installer’s notarization and install path
  without running the installer. [Setup guide](docs/help/video.md#set-up-ffmpeg)

---

## Not in this backlog

- **Platform parity.** Windows packaging and verification, display colour on Windows, Subject
  masks off macOS, cross-platform CI, large-catalog budgets and the accessibility floor stay in
  [backlogv2.md](backlogv2.md) (V14, V16, V17, V27, V28). Items here say where they depend on
  them.
- **Selling it.** Signing, notarization, licensing, privacy policy and support stay in
  [backlog-ship.md](backlog-ship.md).
- **Album follow-ups.** Story text, multi-page albums and saved templates stay in A21.
- **Book layouts** (L43), **pixel layers and painting** (V43, DV4).
- **Sync, accounts, mobile.** Laika stays local catalogs on one machine. W05 and W24 are the
  supported ways to move work between machines.
- **Generative fill and text-to-image.** W26's model-based fill reconstructs from the photo's
  own surroundings and adds nothing that was not there.

## Order of work

W01 comes first and is mostly a move: today's `Prefs` fields become declarations and the seven
tabs render from them, with no visible change. W02 and W04 then replace the window, and W03 can
proceed beside them because it touches the catalog and not the view. W06 and W16 complete
milestone 1; W06 shares its conflict rule with the existing shortcut test and should reuse it,
not restate it.

The section items (W07–W15, W17–W19) are independent of each other once W01–W03 exist and can
be taken in any order. W10 is worth doing early: it is the one that changes what a new user's RAW
files look like.

Among features, milestone 3 (W34–W38) is the cheapest visible gain, and W36 unblocks V15 for
Linux and Windows. W26's patch-based fill, W29, W30 and W31 need no model and no network, so
they come before anything waiting on DW3. Settle DW3 before starting W22, W23 or W27, so three
features do not bring three runtimes.

W25 comes before W43, which is built on it. W41 and W43 use dedicated photo windows. W46 comes
before W47. W48 comes before W49 and W50, per DW4.
