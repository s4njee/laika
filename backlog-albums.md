# Laika backlog — Albums

Updated: 2026-12-20. This is the fourth backlog. [backlog.md](backlog.md) tracks Lightroom Classic
parity (L-numbers), [backlog-ship.md](backlog-ship.md) a sold macOS 1.0 (S-numbers) and
[backlogv2.md](backlogv2.md) the cross-platform download (V-numbers). This one covers a single
feature: a **WYSIWYG album builder** that writes a static web album, one `index.html` and a
folder of images, that the photographer can open locally, send or upload anywhere.

Items here are A-numbers. This backlog delivers the web-gallery half of **L42** ("A static web
gallery export"). L42 points to a `photogallery.md` that is not in this tree, so this file takes
its place. The slideshow half of L42 stays in backlog.md.

**Design reference:** [Photo gallery WYSIWYG app](https://claude.ai/artifact/XhuQvykZcJpXVkcioh3HPT)
(Claude Design canvas, views `1a`–`1d` and alternates `2a`/`2b`, with a handoff README). It shows
a stand-alone web app called "Aperture" with its own tokens. It is a **reference for structure and
interaction, not a spec for chrome.** The section [Adapting the design to Laika](#adapting-the-design-to-laika)
says what is kept, what changes to match Laika's theme, and what is dropped.

Grounded in the source on `laika-v2` at v0.2.0. Claims marked "confirm" were not checked against
a running build.

## Product goal

A photographer picks 20–300 photos in the Library, switches to **Album**, and arranges them on
a page that looks exactly like what visitors will see. They set captions, a title and a look,
press **Export Album…**, and get a folder they can double-click to open in any browser, with no
server, no network, and no Laika needed to view it.

1. **What you see is what you get.** The canvas is drawn from the same layout numbers the HTML
   uses. A photo that is two columns wide and cropped to its focal point on the canvas is two
   columns wide and cropped the same way in Safari, Firefox and Chrome.
2. **The output is plain.** `index.html` + `images/`. Inline CSS, a few kilobytes of inline
   script for the lightbox, no external requests, works from `file://`.
3. **The encoding is the user's choice.** Format, quality, sizes, responsive variants, metadata,
   naming and watermark, using the export pipeline Laika already has, with a live size estimate.
4. **It is a Laika module, not a separate app.** Same header, panels, filmstrip, shortcuts,
   undo, appearance (dark, light, editing) and UI scale as Library and Develop.

## What exists today that Albums builds on

| Area | In the tree | What Albums needs from it |
| --- | --- | --- |
| Modules | `Module::{Library, Develop}` in `app.rs:52`; per-module layout persisted in `workspace.rs` | A third module, `Album`, with its own remembered panel layout |
| Collections | Manual, smart and set collections (`catalog.rs:541`), Collections panel with drag-in (`collections.rs`) | An album is backed by a manual collection, so membership, drag-in and undo already work |
| Photo metadata | `Photo.title`, `Photo.caption` (`catalog.rs:127`), `Flag::Picked` | Default captions and a "Picks" filter |
| Rendering | `export::render` develops a photo at output size with resize and output sharpening (`export.rs:750`) | Every album image goes through it, so albums show the current Develop settings |
| Encoding | JPEG, PNG, TIFF, WebP, AVIF (`imaging/encode.rs`, `encode/web.rs`); `encode_within` size cap; `estimated_size` | The encoding options in A09 are this pipeline plus responsive variants |
| Export plumbing | `ExportSettings`, presets, naming tokens (`file_stem`), metadata scope, strip location/personal, watermark, `Progress` with cancel, `Report` | Reused, not copied. Album encoding is an `ExportSettings` plus album-only fields |
| Background work | One activity list with progress and cancel (V24, `activity.rs`) | Album export shows up there |
| Undo | Session undo for catalog transactions (V22, `undo.rs`) | Every album edit is one undo step |
| Offline originals | Smart previews (`smart_preview.rs`) | An album can export from a smart preview, with a warning when that caps the size |
| Fonts | IBM Plex Sans Regular/Medium/SemiBold and Plex Mono Regular, OFL (`assets/fonts`) | The same families in the output. The design's 300 (Light) weight is not bundled |
| Browser edition | `host::FILES` is false in the web build | Album export must stay behind that switch (see "Not in this backlog") |

Nothing in the tree writes HTML, lays out a grid of photos with spans, or stores a page layout.

## Adapting the design to Laika

The reference is a 1440 × 900 web app with its own chrome, fixed-width panels, a violet accent
and a draft/publish workflow. Laika is a desktop app whose chrome comes from mkit's theme
(`ui.rs` `COMPACT_DARK` and the light and editing variants from V23). The rule is:
**the chrome follows Laika and the page follows the album.** Everything around the page uses
Laika's tokens. The page in the middle of the canvas is a preview of the exported HTML and uses
the album's theme.

### Chrome: design token → Laika

| Design | Value in the design | In Laika |
| --- | --- | --- |
| `surface/app`, `surface/chrome` | `#17191C`, `#1B1E21` | `palette().background`, `palette().surface` (follows dark, light and editing appearance) |
| `surface/canvas` (around the page) | `#0F1113` | `ui::PHOTO_SURROUND`, the same neutral surround as Develop's loupe |
| `ink/primary`, `secondary`, `tertiary` | `#F2EFE6` at 1, .55–.72, .4–.5 | `text`, `text_muted`, `disabled`. Laika's neutrals are grey, not the design's warm cream |
| `line/hairline`, `line/control` | cream at .1–.22 | `border`, and mkit's control borders |
| `accent` | `#080147` | **Not used in chrome.** The README flags it as nearly invisible on the dark chrome. Primary buttons use mkit's `accent` / `accent_text` (light fill, dark text in dark mode), like Export in the export dialog |
| Selection outline + corner handles | 2px `#080147`, 3px offset | Laika's selection treatment: a 2px `text` border, as the filmstrip uses for the active photo (`filmstrip.rs:341`). Handles are `text` fill with a `background` ring so they read on any photo |
| Snap guides | 1px `rgba(8,1,71,.5)` | 1px `text` at 50% |
| Drop target | accent tint fill, 1.5px dashed accent | `muted` fill, 1.5px dashed `text_muted` |
| Size badge `2 × 1 · 640 × 320` | accent fill, Mono 10px | `elevated` fill, `text`, `ui::MONO` at `typography.caption` |
| `accent/on-dark-text` (`SNAP ON`, draft chip) | `#9B93E8` | `text_muted` for state labels. Laika does not colour state text |

### Chrome: layout

| Design | In Laika |
| --- | --- |
| 58px top bar with wordmark "Aperture", album name, status chip, breakpoint switch, Preview, Publish | Laika's header (`layout::HEADER` 44) with the module switcher. A 38px module toolbar (`layout::TOOLBAR`) carries the album name, the Desktop / Tablet / Phone switch, zoom, **Preview in Browser** and the primary **Export Album…** button. No wordmark |
| Left tray 248px: Library thumbnails with All / Unplaced / Picks chips and an import drop zone | **The filmstrip is the tray.** Its bar gets an All / Unplaced / Picks switch and the "14 of 48 placed" count. Dragging from the filmstrip to the canvas places a photo, as dragging to a collection does in Library. The left panel (`LEFT_PANEL` 236, resizable per V21) holds **Albums** (the list) and **Layouts** (A14) |
| Right inspector 300px with Photo / Layout / Page tabs | The right panel (`RIGHT_PANEL` 276, resizable) with collapsible sections in Develop's style (`DisclosureTrigger`, solo mode and header menu from V21): **Photo**, **Layout**, **Page**, **Theme**, **Output**. Photo is shown and expanded when a photo is selected |
| Status bar 34px with "Row 1 · cell 1" and "Hold ⇧ to keep ratio · ⌘Z undo" | The filmstrip bar shows placement counts. Shortcut hints come from the command registry in the platform's own words (V11), as tooltips and in the shortcut sheet (V19), not as a status line |
| Layout picker as a 1020px modal (`1b`) | The **Layouts** section in the left panel, a two-column grid of the same miniature diagrams. Applying one is a single undoable step with a toast, so it needs no Cancel / Apply modal. Lightroom's Web module keeps its Template Browser in the left panel too |
| Theme & typography as its own screen (`1c`) | Not a separate screen: the canvas is always the live preview, and the **Theme** section in the right panel holds type pairing, title size, palette and behaviour |
| "Draft · saved 2m ago" chip | Dropped. The catalog saves within 400 ms, so there is no draft. The toolbar shows "Exported 3 Dec to ~/Sites/hokkaido" or "Not exported", and a dot when the album changed since the last export |
| "Publish" to `mirakawa.photo/…` | **Export Album…** to a folder. No hosting or upload (DA2) |
| Published gallery in a fake browser frame (`1d`) | **Preview in Browser** exports to a temporary folder and opens it in the system browser. The canvas is already the in-app preview |
| Import drop zone "JPEG, HEIC, RAW · up to 60 MB" | Dropping files on the canvas runs Laika's normal import (V03's drop flow) and adds the new photos to the album. No size limit |
| Type sizes 12.5px, 10px, 8px and so on | Chrome uses mkit's typography tokens (`caption` 11, `body` 13, `heading_small` 14, …), scaled with V23's UI scale. The design's sizes apply only inside the page |
| Hover states "to define in implementation" | mkit's own hover and focus states for every control. Canvas photos show a 1px `text_muted` outline on hover |

### The page (what gets exported)

The page's own look is a theme the user picks, so the design's page tokens become **built-in
album themes** rather than chrome. They follow the README's values, with its own contrast fix
applied:

| Theme | Page / canvas / ink | Accent | Notes |
| --- | --- | --- | --- |
| **Studio** (default, from `1a`–`1d`) | `#121517` / `#0F1113` / `#F2EFE6` | `#9B93E8` for eyebrow text, `#5B4BC9` for fills | The design's `#080147` fails contrast as text and as a fill edge on `#121517`. It remains available as a custom palette swatch, and the contrast check (A15) warns if the user picks it for text |
| **Paper** (from `2b`) | `#FFFDF8` / `#EDE7DB` / `#22262B` | `#080147` | Readable here: dark accent on light paper |
| **Laika** | Laika's dark neutrals | none | For people who want the album to look like the app |

Type stays IBM Plex Sans and Mono, which Laika already ships. Pairings are limited to fonts Laika
bundles, because the canvas draws text with GPUI and must use the same font files the HTML
embeds. The design's "Light display" pairing needs **IBM Plex Sans Light (300)**, so A15 adds that
weight. Instrument Serif in `2a` is not adopted.

The published header's nav (Galleries / About / Prints) assumes a hosted site. An album has an
optional **site name** and **back link** (text + URL) in the Page section, and no other nav.

### Kept from the design as specified

Grid-based placement with whole-cell spans; corner-handle resize that quantizes to columns and
rows; the live size badge; snap guides at column boundaries; the Span button group (1×1, 2×1,
2×2, Full); crop & focal point with a rule-of-thirds overlay and Fill / Fit / Reset; caption and
alt text per photo; "Open full size on click"; the eight layout templates; the type pairing,
title size, palette and behaviour controls; the published page's structure (eyebrow, title, lede,
meta line, captioned grid); a breakpoint switch that previews without changing the stored layout;
and the published page going 3 → 2 → 1 columns.

## Decisions to record first

### DA1 — Name: "Album"

**Recommendation: "Album" everywhere** (module, menu, file names). Laika already has a Library
view called **Gallery** (`gallery.rs`, `LibraryView::Gallery`), so the design's "Gallery
Builder" would put two different things under one word.

### DA2 — Export only, or publish too?

**Recommendation: export to a folder only.** DV2 keeps Laika off the network unless a switch in
Preferences › Privacy says otherwise, and the request is for an HTML file and a folder of
images. Upload targets (SFTP, S3, Netlify, GitHub Pages) belong with publish services in L40 and
can take an exported album folder as their input later.

### DA3 — Fonts in the output

The output is meant to be one HTML file and an images folder. **Recommendation: embed Latin-subset
WOFF2 files for the chosen pairing as `data:` URIs in the inline CSS** (subsetted once at build
time and shipped in `assets/fonts/web/`), with **System fonts** as an encoding option for the
smallest file. Confirm the subset sizes before committing. Ship the OFL licence text as a CSS
comment in the HTML, and list the web subsets in `THIRD-PARTY-NOTICES.md`.

### DA4 — Who computes the layout: Rust or the browser?

**Recommendation: Rust computes every cell's column, row and span for each breakpoint, and the
HTML states them** (`grid-column` / `grid-row` per figure in three media-query blocks). CSS
grid's auto-placement is then never relied on, so the canvas and the browser cannot disagree on
where a photo goes. Row height is derived from the column width with container query units, so
it scales with the window without script. This is the single most important choice for "WYSIWYG"
being true.

### DA5 — Captions: album-only or written to the photo?

**Recommendation: an album caption defaults to the photo's catalog caption (else its title) and,
once edited, belongs to the album.** A "Save to photo" item in the field's menu writes it back
as one undo step. The same photo can then carry different captions in two albums without
surprising Library users.

## Milestones

| Milestone | Exit condition | Items |
| --- | --- | --- |
| 1. Lay out an album | Make an album from a Library selection, place, move and resize photos on a canvas, set captions and alt text, quit, reopen and find it as you left it | A01–A06 |
| 2. Export it | Export writes `index.html` + `images/` that open from `file://` in three browsers and match the canvas at desktop, tablet and phone widths, with the chosen encoding | A07–A11 |
| 3. Make it yours | Eight layouts, three themes, type, palette and behaviour settings, all live on the canvas and in the output | A12–A15 |
| 4. Finish | Lightbox, accessibility floor for editor and output, empty and error states, docs | A16–A20 |

---

## Epic A — The album and its canvas

### [ ] A01 — An album in the catalog (P0)

**Progress 2026-12-20:** The model, storage, undo and commands are in (`src/album/mod.rs`,
`Catalog::create_album`, `duplicate_album`, `reconcile_albums`). Two choices differ from the
plan below. Albums are stored as one JSON value under the `albums` key of the `meta` table, like
stacks, saved places and the keyword book, so no migration was needed. A cell stores its order
and span but not a column and row, because A03 works out positions. **New Album from
Selection…** is in the Library menu and command registry, **Create album…** is in the
collections + menu, and an album's menu offers **Duplicate album**. Rename and Delete are the
collection's own. Album rows show the Gallery glyph under an **Albums** heading, and the Album
module has its own **New Album…** action. The smart-collection decision is still open.

- **Problem:** Nothing stores a page layout or per-album photo settings.
- **Deliver:**
  - An `Album` record backed by a manual `Collection`, so membership uses the existing
    collection code and an album appears in the Collections panel under an **Albums** group
    with its own icon (Lightroom's "saved web gallery" is the same idea).
  - Album fields: name, template id, columns, gutter, row ratio, page text (eyebrow, title,
    lede, meta line, site name, back link), theme, encoding, last export folder and time, and a
    changed-since-export flag.
  - Per-photo cell fields: order, `col`, `row`, `span_x`, `span_y`, placed or unplaced, caption
    override, alt text, focal point (normalized x, y), Fill or Fit, open full size.
  - A new catalog migration (`db/sqlite.rs` `MIGRATIONS`, never editing a released one) with
    `albums` and `album_cells` tables, and the in-memory `db/memory.rs` equivalent.
  - **New Album** from the Library selection, a collection's context menu, and the Album
    module's Albums section. Rename, duplicate, delete (the photos stay in the catalog).
  - Removing a photo from the catalog removes its cell. Virtual copies are separate photos.
- **Done when:** An album made from 48 selected photos survives quit and relaunch with its
  order, spans, captions and focal points, and deleting it is one ⌘Z / Ctrl+Z away from
  coming back.
- **Touchpoints:** new `src/album/mod.rs`, `src/catalog.rs`, `src/db.rs`, `src/db/sqlite.rs`,
  `src/db/memory.rs`, `src/collections.rs`, `src/undo.rs`.

### [x] A02 — The Album module (P0)

Album opens from the header, View menu, or **⌘3 / Ctrl+3**. Its filmstrip filters album members
by All, Unplaced, or Picks and shows the placement count. The canvas uses the album layout
engine and the Studio page theme. Browser preview and export controls are staged for A07.

Verified on the MacBook Pro and Ubuntu at 1100 × 700. The workspace reopens the most recently
used album with both resized panels restored and the filmstrip still hidden.

- **Problem:** Laika has two modules. The album builder needs a place with Library's
  filmstrip, Develop's panel conventions and its own centre.
- **Deliver:**
  - `Module::Album` in the header's module switcher, with a command and the platform shortcut
    in the command registry (V11, V19) and the View menu (V18).
  - The layout in [Chrome: layout](#chrome-layout): toolbar, left panel (Albums, Layouts),
    canvas, right panel (Photo, Layout, Page, Theme, Output), filmstrip as the photo tray with
    an All / Unplaced / Picks switch and a "14 of 48 placed" count.
  - Panels resize, hide (Tab, Shift+Tab, F5–F8) and remember their layout per module, as V21
    does for Library and Develop (`workspace.rs`).
  - Entering Album with no album selected opens the most recent one, or the empty state (A18).
  - Light, dark and editing appearance and UI scale apply to the chrome. The page keeps the
    album's theme.
- **Done when:** Album opens from the header, menu and shortcut, is usable in an 1100 × 700
  window with the filmstrip hidden, and restores its panel widths after a restart.
- **Touchpoints:** `src/app.rs` (`Module`), `src/workspace.rs`, `src/menus.rs`,
  `src/shortcuts.rs`, `src/filmstrip.rs`, new `src/album/module.rs`.

### [ ] A03 — One layout engine for canvas and HTML (P0)

**Progress 2026-12-20:** `album::layout` is in, with unit tests for every column count,
clamping, reflow, the three breakpoints, rectangles and 200 random albums. Photos are packed
in album order into the first place they fit (**Dense**, the default, so the page has no holes),
or always after the previous photo (**Ordered**). A photo narrowed for Tablet or Phone keeps
roughly its shape: 2 × 2 becomes 1 × 1 on a phone, not a 1 × 2 strip. The HTML check in
"Done when" waits for A07.

- **Problem:** WYSIWYG holds only if the canvas and the browser place photos from the same
  numbers (DA4).
- **Deliver:**
  - A pure function in `album::layout`: given the album's grid (columns, gutter, row ratio), its
    cells and a breakpoint, return each placed photo's column, row, spans and its rectangle at
    a given content width. No GPUI, no I/O.
  - Desktop uses the stored cells. Tablet uses `min(columns, 2)` and phone uses 1 column, with
    spans clamped and the photos reflowed in album order. The stored layout never changes when
    the breakpoint switch does.
  - Changing a span pushes later photos down and fills gaps in order. The rules are the same
    every time, so an edit followed by undo restores the exact layout.
  - The HTML writer (A07) and the canvas (A04) both call it. Nothing else computes positions.
- **Done when:** Unit tests cover spans at every column count, clamping, reflow after a span
  change, and the three breakpoints. A test exports an album and checks that the `grid-column`
  and `grid-row` values in the HTML equal the function's output for every photo at every
  breakpoint.
- **Touchpoints:** new `src/album/layout.rs`.

### [ ] A04 — The WYSIWYG canvas (P0)

The canvas is implemented on macOS and Linux. It uses the shared album grid at 1200, 768, and
390 CSS px with Fit, 50%, and 100% zoom. The Studio page style sets the type, colours, corners,
and caption spacing. Visible photos use developed thumbnails or larger cached previews, with
focal-point Fill and centred Fit. The viewport limits image requests on both scroll axes.

The 200-photo CPU-side scroll benchmark stayed within the 16.67 ms frame budget throughout
both cold and cached passes. The slowest measured frame was 0.77 ms on the M1 Max and 4.72 ms on
Ubuntu. Native photo dimensions at 100% matched the Chromium CSS reference at all three widths.
The screenshot comparison against a real exported album remains open for A07.

- **Problem:** The point of the module is to see the album as visitors will.
- **Deliver:**
  - The page drawn on `PHOTO_SURROUND` at the selected breakpoint width (desktop 1200, tablet
    768, phone 390 CSS px; confirm against the output's media queries), scaled to fit with a
    zoom control (Fit, 50%, 100%) in the toolbar.
  - Page background, text, fonts, gutter, corner radius and caption style from the album's
    theme, at the same sizes the CSS uses, so the page matches the export at 100%.
  - Photos drawn with their current Develop settings from the thumbnail and preview caches,
    cropped to the cell with the focal point (Fill) or letterboxed (Fit), as `object-fit` and
    `object-position` do in the browser.
  - Smooth scrolling for long albums. Only visible cells request previews.
- **Done when:** A 200-photo album scrolls without dropped frames on the M1 Max (confirm on a
  Linux machine), and screenshots of the canvas at 100% and of the exported page in Chrome at the
  same width match within 2px on every photo edge.
- **Touchpoints:** new `src/album/canvas.rs`, `src/thumbs.rs`, `src/smart_preview.rs`.

### [x] A05 — Place, move and resize (P0)

The canvas previews placement and moves using the shared layout engine. Corner handles snap
to whole spans and show desktop pixel dimensions, with Shift using the photo’s aspect ratio.
Delete takes photos off the page, and Remove from Album removes their album membership.

Verified on macOS and Ubuntu with pointer events for a two-photo drop, a move, a resize, and
Shift-resize and Escape. Each edit undoes in one step. Arrow navigation, Alt/Option resizing,
and the two removal commands were also verified.

- **Problem:** The design's core interactions, adapted to Laika's input conventions.
- **Deliver:**
  - **Place:** drag one or more photos from the filmstrip onto the canvas. The nearest valid cell
    shows as a drop target. Dropped photos take the template's default span. Photos that are
    added to the album but not placed are listed under **Unplaced**.
  - **Move:** drag a placed photo to another cell. The others reflow (A03).
  - **Resize:** drag a corner handle. Spans snap to whole columns and rows, the size badge shows
    `2 × 1 · 640 × 320` live (pixel size at the desktop breakpoint), and guides show at column
    boundaries. Shift keeps the photo's own aspect ratio.
  - **Select:** a click selects a photo on the canvas or in the filmstrip, and the selection
    follows Laika's selection rules (`selection.rs`). The Photo section opens.
  - **Keyboard:** arrows move the selection between photos. Alt+arrows (⌥ on macOS) change the
    span. Delete takes the photo off the page back to Unplaced. It does not remove it from the
    album or the catalog; "Remove from Album" is a separate command.
  - Every place, move, resize and removal is one undo step (V22).
- **Done when:** A headless app test places, resizes and moves a photo with real pointer events
  and checks the stored cells, and one undo restores each step.
- **Touchpoints:** `src/album/canvas.rs`, `src/filmstrip.rs`, `src/collections.rs`
  (`DraggedPhotos`), `src/undo.rs`, `src/app_tests.rs`.

### [x] A06 — The Photo section (P0)

The Photo inspector shows file details and applies span, crop, caption, alt text, and full-size
click settings to the selection. Mixed values are labeled. The canvas previews focal dragging
live and accepts a double-click to set the focal point. A07 writes the saved coordinates as CSS
`object-position`, and A16 uses the full-size click setting.

Verified on macOS and Ubuntu with pointer and keyboard events, one-step batch undo, and a
catalog reopen after saving. Windows remains deferred.

- **Problem:** Per-photo settings from the design's inspector.
- **Deliver:**
  - File row: thumbnail, file name, pixel size and file size (Mono, `caption` size).
  - **Span:** 1×1, 2×1, 2×2, Full as an mkit toggle group.
  - **Crop & focal point:** a preview with rule-of-thirds lines and a draggable round focal
    handle. Fill, Fit, Reset. Stored normalized and written as `object-position`. Double-click
    on the canvas photo also sets the focal point.
  - **Caption:** defaults per DA5, with "Save to photo" in its menu. **Alt text:** empty by
    default with the design's placeholder, "Describe this photo for screen readers…".
  - **Open full size on click:** a switch, on by default.
  - With several photos selected, the section edits them all, and mixed values show as mixed.
- **Done when:** Each control changes the canvas at once, survives a restart, and is one undo
  step for the whole selection.
- **Touchpoints:** new `src/album/inspector.rs`.

---

## Epic B — Output

### [ ] A07 — Export Album: `index.html` + `images/` (P0)

Implemented on macOS and Linux. Export and Preview in Browser share the Studio HTML and
image pipeline. The initial export was verified with a 1280 px long-edge limit and AVIF
plus JPEG fallback. The selected A08 settings now control encoding. Embedded Latin WOFF2
fonts total 44,824 bytes before base64. Export remembers the parent folder per album.
Cancellation and image failures preserve the previous export. A16 adds navigation to the
inline full-size viewer.

The 48-photo file-based export passed in Chrome and Firefox at desktop, tablet, and phone
widths. All photos loaded, the JPEG fallback worked, and the caption containing markup
rendered literally. Browser checks recorded no console errors or external requests. Safari
verification remains pending.

- **Problem:** The deliverable.
- **Deliver:**
  - **Export Album…** asks for a parent folder (remembered per album) and writes:
    ```
    <album-slug>/
      index.html
      images/
        001-1280.avif
        001-1280.jpg
        …
    ```
    CSS, the lightbox script (A16) and fonts (DA3) are inline in `index.html`. Nothing else is
    written and no request leaves the page. It works from `file://`.
  - Semantic HTML: `<header>` with eyebrow, title, lede and meta; `<main>` with one `<figure>`
    per photo holding `<img alt>` (or `<picture>`, A09) and `<figcaption>`; `width` and `height`
    on every image so nothing shifts while loading; `loading="lazy"` below the first screen;
    `<meta name="viewport">`; `lang` from the system locale.
  - Every piece of user text is HTML-escaped. A caption with `<script>` shows as text.
  - Layout from A03 at three breakpoints; theme from A15 as CSS custom properties.
  - **Preview in Browser** writes the same output to a temporary folder and opens it with the
    system's default browser (`linux_open.rs`, `open` on macOS). The temporary folder is reused,
    not one per click.
  - Runs in the activity list (V24) with progress and cancel. Cancelling leaves no half-written
    `index.html`: it is written last, through a temporary file and a rename.
- **Done when:** A 48-photo album exports, and the folder opens from `file://` in Safari, Firefox
  and Chrome with no console errors and no network requests (checked in each browser's network
  panel), and a caption containing `</figcaption><script>` renders as literal text.
- **Touchpoints:** new `src/album/html.rs`, new `src/album/export.rs`, `src/export.rs`,
  `src/activity.rs`, `src/linux_open.rs`.

### [x] A08 — Encoding options (P0)

The Output panel saves encoding choices with each album and stores named presets alongside
photo export presets. Original copies require unfiltered metadata settings. If an original
is offline or contains a private location, the full-size link uses a rendered JPEG.
The exporter writes the selected additional widths. A09 exposes them to browsers.

All four built-in presets exported and passed file readback with 48 photos each on macOS
and Ubuntu. The tests checked dimensions, format, ICC profiles where supported, copyright,
and GPS removal. JPEG 82, WebP 80, and AVIF 60 were visually checked on the bundled sample
photos.

- **Problem:** The user asked for different encoding options. The **Output** section of the right
  panel holds them, and they are saved with the album and as named presets.
- **Deliver:** These options. Each maps onto an existing `ExportSettings` field unless marked
  *new*:

  | Option | Choices | Default | Reuses |
  | --- | --- | --- | --- |
  | Format | JPEG, WebP, AVIF, **Modern + JPEG fallback** (*new*: AVIF, then WebP, then JPEG in `<picture>`) | Modern + JPEG fallback | `FileType`, `encode/web.rs` |
  | Quality | 1–100 per format | JPEG 82, WebP 80, AVIF 60 (confirm by eye on the sample photos) | `ExportSettings::quality` |
  | Long edge | 1024, 1600, 2048, 2560, 3840, original, custom | 2048 | `Resize` |
  | Responsive sizes | *new*: extra widths for `srcset` (A09) | 640, 1280, and the long edge | `output::resize` |
  | Size cap per image | KB, JPEG only today | off | `size_limit_kb`, `encode_within` |
  | Colour space | sRGB, Display P3 (JPEG and WebP only, with ICC) | sRGB | `ColorSpace` |
  | Output sharpening | Screen: low, standard, high, or off | Screen, standard | `SharpenFor`, `SharpenAmount` |
  | Metadata | All, all except camera, copyright only, none (*new*) | Copyright only | `MetadataScope` |
  | Remove location | on or off | **on** | `strip_location` |
  | Remove personal info | on or off | on | `strip_personal` |
  | File names | Sequence (`001`), title, original name, custom (the existing tokens) | Sequence, so original names and dates don't leak | `file_stem` |
  | Watermark | none, text, image, with size, opacity and corner | none | `Watermark` |
  | Full-size images | *new*: for "Open full size on click": same as the long edge, a larger JPEG, or the original file copied | Same as the long edge | `FileType::Original` |
  | Fonts | *new*: embedded (DA3) or system fonts | Embedded | — |

  - Built-in encoding presets: **Balanced** (the defaults), **Small and fast** (WebP 75, 1600,
    one size, system fonts), **Maximum compatibility** (JPEG 85, 2048, 1280 and 640), **Archive**
    (JPEG 92, original size plus 2048, all metadata except location). Saving a user preset uses
    the existing export presets store (`export::Presets`) with an album tag.
  - Options that don't apply are disabled with a reason ("AVIF is always sRGB"), as the export
    dialog already does.
- **Done when:** Each preset exports the 48-photo test album; the files have the formats, sizes,
  colour profile and metadata the preset says (checked with a test reading them back, as
  `web_formats_round_trip_with_quality_and_metadata` does); location is absent by default.
- **Touchpoints:** `src/export.rs`, `src/imaging/encode.rs`, `src/imaging/encode/web.rs`,
  `src/export_dialog.rs` (shared controls), new `src/album/output.rs`.

### [ ] A09 — Responsive images (P1)

Implemented on macOS and Linux. The exporter develops each photo once and makes smaller
variants from the largest gallery rendition. Each format carries actual encoded widths in
`srcset` and a `sizes` rule from the same breakpoint layout as the canvas.

Chrome at 1× requested the 640px image for a one-column cell at 390px and the 1280px image for
a two-column cell at 1200px. Firefox ESR 115 picked WebP with AVIF disabled. Apple WebKit on the
MacBook Pro picked AVIF. Safari application verification remains pending with A07.

- **Problem:** A phone shouldn't download a 2048px image for a 390px column.
- **Deliver:** For each photo and each width in "Responsive sizes" up to the long edge (never
  enlarging), one file per format. `srcset` with width descriptors, and `sizes` computed from
  the photo's span at each breakpoint (A03), so the browser picks the right file. With "Modern +
  JPEG fallback", a `<picture>` with AVIF and WebP `<source>`s and a JPEG `<img>`. Each photo is
  developed once at the largest size and downscaled for the rest.
- **Done when:** In Chrome's network panel at 390px width, a 1×1 photo loads its 640 variant, and
  at 1200px a 2×1 photo loads its 1280 variant; Safari picks AVIF and an old Firefox profile with
  AVIF disabled picks WebP.
- **Touchpoints:** `src/album/output.rs`, `src/album/html.rs`, `src/imaging/output.rs`.

### [x] A10 — Re-export only what changed (P1)

Verified on macOS and Linux. A 200-photo caption edit replaced only `index.html` in 56 ms
on macOS and 17 ms on Linux. A Develop edit rebuilt the three variants for one photo and
reused the other 199 photos. The `notes.txt` fixture and a user-replaced image survived.
The toolbar's **Re-export** reused the last folder without prompting. Earlier exports keep
their existing images when Laika creates the first manifest.

- **Problem:** Changing one caption shouldn't re-encode 300 photos.
- **Deliver:** A manifest (`images/.laika-album.json`) lists each file Laika wrote with a hash
  of its inputs: Develop settings, crop, size, format, quality and encoding options. Re-export
  rewrites `index.html`, re-encodes only photos whose hash changed, and deletes only files the
  manifest says Laika wrote. Files the user put in the folder are never touched. A **Re-export**
  command reuses the last folder without asking.
- **Done when:** After a caption edit, re-export of a 200-photo album writes one file
  (`index.html`) and finishes in under two seconds; after a Develop edit to one photo, it
  re-encodes only that photo's variants; a stray `notes.txt` in `images/` survives.
- **Touchpoints:** `src/album/export.rs`, `src/album/export/manifest.rs`.

### [x] A11 — Size estimate and export report (P1)

Verified on macOS and Linux with the 48-photo test album. Across all four built-in presets,
the largest size estimate error was 8.06% on macOS and 9.58% on Linux. The estimate includes
the images, page, and manifest. Activity counts the files written during the run and reports
the total published size. The export test covers a smart-preview fallback and a skipped photo
with its failure reason, and the UI test verifies the report's folder button.

- **Problem:** Encoding choices are guesses without a number beside them.
- **Deliver:** The Output section shows the estimated total size of the export and the
  per-photo average, updated in the background as options change (`export::estimated_size` on a
  sample of photos, as V42 does for one photo). After export, a report in the activity list:
  files written, total size, photos taken from smart previews (A19), photos skipped and why, and
  a **Show in Folder** button.
- **Done when:** On the test album, the estimate is within 15% of the real export for each built-in
  preset.
- **Touchpoints:** `src/album/output.rs`, `src/activity.rs`.

---

## Epic C — Layouts and themes

### [x] A12 — Layout templates (P0 for Mixed spans, P1 for the rest)

All eight templates are available in Layouts, with columns, gutter, and row ratio in the
right-hand Layout section. Masonry and Filmstrip use the same responsive rectangles in the
canvas and the export. On the 48-photo test album, Chrome and Firefox matched the canvas
within one CSS pixel at 390, 768, and 1200 px. Both browsers scrolled the Filmstrip without
moving its heading. The macOS and Linux UI tests verified that applying each template
preserves photo order and details and that one undo restores the previous spans.

- **Problem:** The design's eight templates (`1b`), as a left-panel section.
- **Deliver:**
  - **Mixed spans** (3 columns, variable spans; default), **Square grid** (3 columns, 1:1),
    **Editorial rows** (alternating 2+1 and 1+2), **Single column** (centred, captions below),
    **Contact sheet** (4 columns, tight gutter, file names as captions), **Masonry pairs**
    (2 columns, each photo's own ratio), **Hero + grid** (first photo full width, then 3
    columns), **Filmstrip** (rows that scroll sideways).
  - Each is a set of grid values and a placement rule over the album's order, run through A03.
    Masonry pairs and Filmstrip need ratio-aware rows: confirm A03's model covers them before
    building, or give them their own layout function with the same tests.
  - Cards show a miniature diagram in the current theme's page colours, the name and a
    one-line description. The current one is marked.
  - Applying keeps order, captions, alt text and focal points, resets span overrides, and is one
    undo step with a toast: "Applied Square grid. Undo". The design's note becomes the section's
    caption: "Switching layouts keeps your captions and photo order."
  - The **Layout** section in the right panel exposes columns (2–6), gutter and row ratio for
    fine-tuning.
- **Done when:** Each template applied to the test album exports HTML that matches its canvas at
  all three breakpoints (A04's check), and undo restores the previous spans exactly.
- **Touchpoints:** new `src/album/templates.rs`, `src/album/layout.rs`.

### [x] A13 — Theme: type, palette and behaviour (P1)

Verified on macOS and Linux. Studio, Paper, Laika, and saved themes share their settings
between the canvas and export. Studio reports 1.04:1 for `#080147`, and **Fix** raises it to
at least 4.5:1 by adjusting lightness. Sampling placed photos proposes a palette for review.
Chrome and Firefox verified the exported palettes, Plex Sans Light and Mono, title sizes,
caption visibility, rounded corners, and hover zoom. All 51 active Album tests passed
on both platforms.

- **Problem:** The design's theme screen (`1c`), in the right panel.
- **Deliver:**
  - **Theme:** Studio, Paper, Laika (see [The page](#the-page-what-gets-exported)), plus saved
    user themes.
  - **Type pairing:** Plex Sans display (tight, all weights), Plex Sans + Mono (technical
    captions), Light display (airy, needs Plex Sans Light added to `assets/fonts` and the
    notices). Each row shows an "Aa" specimen in the pairing.
  - **Title size:** a slider with a px readout. The design's 54 px readout against a 48 px
    render is a mismatch in the mock; here the canvas renders the number shown.
  - **Palette:** page, surround, ink and accent swatches with an mkit colour picker, and
    **Sample from photos**, which proposes a palette from the album's placed photos.
  - **Contrast check:** ink on page and accent text on page must reach 4.5:1; below that the
    swatch shows a warning with the ratio and a "Fix" that nudges lightness.
  - **Behaviour:** Show captions, Hover zoom, Rounded corners (0–16 px).
- **Done when:** Each control changes the canvas and the export identically, and choosing
  `#080147` as accent text on Studio shows the contrast warning.
- **Touchpoints:** new `src/album/theme.rs`, `assets/fonts`, `THIRD-PARTY-NOTICES.md`.

### [x] A14 — Page text on the canvas (P1)

Verified on macOS and Linux. The canvas editor uses the current page typography, and both
editing surfaces group each field-editing session into one undo step. The canvas expands
meta tokens from placed photos, and the exported page uses the photos it publishes.
Chrome and Firefox verified the expanded count, public place names, local capture date
range, and back link. All 53 active Album tests passed on both platforms.

- **Problem:** Title, eyebrow, lede and meta line are part of the page, so they should be edited
  where they appear.
- **Deliver:** Click the title, eyebrow, lede or meta line on the canvas to edit it in place
  with an mkit text field styled as the page text. The **Page** section holds the same fields,
  plus site name and back link. The meta line can use tokens: `{count} photographs`,
  `{places}` (from Places, V53+), `{dates}` (from capture times).
- **Done when:** Editing the title on the canvas and in the Page section are the same undo step
  kind, and tokens expand in both the canvas and the export.
- **Touchpoints:** `src/album/canvas.rs`, `src/album/page_editor.rs`, `src/album/page.rs`, `src/album/html.rs`.

### [x] A15 — Breakpoint preview (P1)

Verified on macOS and Linux. Tablet and Phone previews preserve the Desktop arrangement
and disable placement edits. At 375 CSS px, Chrome and Firefox rendered all eight templates
in one column in album order, with no horizontal scrolling and photo positions matching the
Phone preview. Filmstrip scrolls sideways on Tablet and Desktop and stacks on Phone.
All 55 active Album tests passed on both platforms.

- **Problem:** The published album must work from 3 columns down to 1.
- **Deliver:** The Desktop / Tablet / Phone switch in the toolbar redraws the canvas at that
  width using A03's derived layout, without changing stored cells. While previewing Tablet or
  Phone, placement edits are disabled with a note ("Arrange on Desktop. Tablet and Phone follow
  its order").
- **Done when:** The exported page in a 375px-wide browser shows one column in album order with
  no horizontal scrolling (L42's "responsive at 375 px"), matching the Phone preview.
- **Touchpoints:** `src/album/canvas.rs`, `src/album/layout.rs`.

---

## Epic D — Finish

### [ ] A16 — Lightbox in the output (P1)

Implemented. Chrome and Firefox verified keyboard navigation, focus restoration, numbered
links, swipe navigation, and reduced motion on a local export. All 47 enabled full-size links
opened directly with JavaScript disabled. The macOS WebKit check and all 55 active Album tests
on macOS and Linux passed. Safari application verification is pending.

- **Problem:** "Open full size on click" needs a viewer that works from `file://` with no
  library.
- **Deliver:** A few kilobytes of inline vanilla JS. Click or Enter opens the full-size image
  with its caption; arrows and swipe move between photos; Escape closes and returns focus to
  the figure; the URL hash (`#7`) opens a given photo. Under `prefers-reduced-motion` there are
  no transitions. Without JavaScript, each figure is a plain link to its full-size file.
- **Done when:** The lightbox works with the keyboard alone in Safari, Firefox and Chrome, from
  `file://`, and with JavaScript disabled every photo still opens.
- **Touchpoints:** `src/album/html.rs` (inline asset in `assets/album/`).

### [x] A17 — Accessibility floor (P1; V28)

Verified keyboard-only placement, reordering, resizing, focal-point editing, alt text,
layout selection, and export on macOS and Linux. Ctrl+Tab and Ctrl+Shift+Tab move between
Album controls. Review filters the filmstrip to placed photos missing descriptions.
Export Anyway uses a numbered fallback for those photos. Decorative photos export with empty
alt text. All 56 active Album tests passed on both platforms. Axe-core found zero violations
across 20 gallery and lightbox checks at 375 and 1200 CSS px.

- **Deliver:**
  - Output: alt text on every image, or `alt=""` when the user marks a photo decorative;
    landmarks; visible focus; theme contrast from A13; captions as `<figcaption>`.
  - Export warns, without blocking, when placed photos have no alt text: "12 photos have no
    alt text. Export anyway / Review". **Review** filters the filmstrip to them.
  - Editor: every canvas action has a keyboard path (A05), handles and the focal point have
    accessible names, and the Layouts cards are buttons.
- **Done when:** The exported test album has no errors in an axe-core run, and the whole album
  can be built without a pointer.
- **Touchpoints:** `src/album/html.rs`, `src/album/canvas.rs`.

### [x] A18 — Empty, loading and error states (P1)

Headless tests on macOS and Linux verified Album creation from Selection and Picks, the
empty-page drop target, the Unplaced message, and the spinner before the preview appears.
Activity reports name the unwritable destination, a simulated full disk, and a photo that
failed to develop. The readable photo still exported. All 58 active Album tests passed on
both platforms.

The README lists these as not designed. Each uses Laika's existing empty-state and inline-alert
patterns (`catalogs.rs` `render_empty_catalog`, toasts):

- **No albums:** "Make an album from photos you've picked", with **New Album from Selection**
  (disabled with a reason when nothing is selected) and **New Album from Picks**.
- **Empty page:** the page shows its title block and one large drop target, "Drag photos here
  from the filmstrip".
- **Unplaced with nothing left:** "Every photo is on the page."
- **Preview loading:** cells show the theme's page colour with a spinner, never a blank gap.
- **Export errors:** an unwritable folder, a full disk or a photo that fails to develop is named
  in the report. The other photos still export.
- **Done when:** Each state appears in a headless app test with its text.
- **Touchpoints:** `src/album/module.rs`, `src/album/export.rs`, `src/app_tests.rs`.

### [x] A19 — Offline and missing originals (P1)

The Album canvas shows Library's missing-file badge. After ejecting a disposable APFS
archive on the MacBook Pro, the export and re-export used two smart previews with 2560 px
and 1800 px long-edge limits. Activity listed both photos and named the skipped photo with
no preview. Reconnecting an original makes re-export use it again. The Linux test moved
the archive directory off its catalogued path. All 59 active Album tests passed on both
platforms.

- **Problem:** Albums are often made from archives on a drive that isn't plugged in.
- **Deliver:** A photo whose original is offline exports from its smart preview if it has one,
  at most the preview's size, and the report says so. Without either, it is skipped and named.
  The canvas marks such photos with the same badge Library uses for missing files.
- **Done when:** With the archive drive ejected, the test album exports from smart previews,
  and the report lists the capped photos.
- **Touchpoints:** `src/album/export.rs`, `src/smart_preview.rs`.

### [x] A20 — Docs and help (P2)

The user-guide chapter, Album help topic, and release notes are in place. The same topic
opens from the Album toolbar and the help site. The walkthrough created an album from a
Library selection and exported it on macOS and Linux. The help topic and the exported album
passed Chrome and Firefox checks over local HTTP at desktop and phone widths. The Netlify
and Cloudflare Pages upload steps were checked against the providers' documentation.
All 60 active Album tests passed on both platforms.

- **Deliver:** A user-guide chapter (`docs/user-guide.md`) and a help topic (`docs/help/`,
  `site/help/`) covering making an album, layouts, themes, the encoding options and what each
  preset is for, and how to upload the folder to common static hosts. Release notes entry.
- **Done when:** A reader can go from Library selection to an uploaded album using only the
  help page.

### [x] A21 — Story albums and sharing (P2)

- [x] Full-width headings and paragraphs between photo rows.
- [x] Independent Tablet and Phone grid and photo span overrides.
- [x] Single-file HTML export with images embedded as `data:` URIs.
- [x] Sections on one album page with a linked table of contents.
- [x] Open Graph title, description and first available photo for hosted exports with a published URL.
- [x] Saved album templates combining layout, theme and encoding.

Verified on macOS and Linux, with exported HTML checked in Chrome and Firefox. Windows remains
deferred.

---

## Not in this backlog

- **Hosting and upload.** DA2. Publish services stay in L40.
- **Slideshow and video export.** The other half of L42 stays in backlog.md.
- **Print and book layouts.** L41 and L43.
- **The browser edition.** `host::FILES` is false there, so Export Album is not offered. The
  module should keep compiling behind `host.rs` switches, as other new views do. A later item
  could hand back a `.zip` through `HANDS_BACK_FILES`.
- **Windows.** Follows the same deferral as backlogv2.md. Nothing here is platform-specific
  beyond opening the browser and the WebP/AVIF availability already gated by
  `FileType::offered`.

## Order of work

A01 → A03 → A02 → A04 → A05 → A06 makes milestone 1. A03 comes before the canvas because both
the canvas and the HTML read it, and its tests are the WYSIWYG guarantee. A07 and A08 can start
as soon as A03 lands, in parallel with A04–A06, by someone who doesn't touch the canvas.
Mixed spans (A12) is the only template milestone 1 needs. A09–A11 and the rest of A12 follow
export. A13 needs the Plex Sans Light font added and its notice updated before the Light display
pairing ships.
