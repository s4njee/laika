# Laika user guide

See the [project README](../README.md) to build and run Laika. Commands below assume the repository root.

## What works

- **Develop:** white balance (presets plus Temp/Tint), exposure, contrast, highlights, shadows,
  whites, blacks, texture, clarity, dehaze, vibrance, saturation, B&W and post-crop vignette.
  These run as a real per-pixel pipeline on a background thread, and edits made during a drag
  coalesce into one job. The live RGB histogram shows clipping flags. Also: Auto tone, presets,
  history (click any state to revert, ⌘Z/⌘⇧Z), copy/paste settings, Previous, Reset,
  before/after, ratings, pick flag, and a pan/zoom loupe with Navigator Fit/Fill/1:1/3:1.
  Zoomed in, the loupe shows the original at full resolution: 1:1 is one image pixel per
  device pixel, rendered in tiles from the file (the preview shows until each arrives). A
  click or Z toggles Fit and the last ratio; clicking the Navigator moves the view.
  `LAIKA_TRACE_TILES=1` logs tile timings.
- **Histogram and clipping:** in Develop the histogram is also a control. Its five regions
  (Blacks, Shadows, Exposure, Highlights, Whites) highlight under the pointer and show their
  value; drag one left or right to edit that slider (one history step per drag), double-click
  to reset it. The corner indicators light when shadows or highlights clip. Click one, or press
  J for both, to paint the clipped pixels in the photo: blue where every channel is 0, red
  where any channel is at maximum. The marks update as you edit, also when zoomed in. With the
  pointer over the photo, the line under the histogram shows the RGB values there.
- **Tone curve:** a parametric curve and point curves, as in Lightroom.
  - **Regions** has four sliders (Highlights, Lights, Darks, Shadows). Drag the curve itself to
    move the region under the pointer, or a handle under the graph to move where two regions
    meet.
  - **RGB**, **R**, **G** and **B** are point curves: click to add a point, drag it, right-click
    (or Delete with it selected) to remove it; arrow keys nudge the selected point. The ends
    can move too, for faded blacks or clipped whites. The Point curve menu sets the RGB curve
    to Linear, Medium contrast or Strong contrast.
  - The target button (⌥⇧⌘T) is the targeted adjustment tool: press on the photo and drag up
    or down to brighten or darken that tone. In Regions it moves the tone's region; in a
    point curve it adds a point for that tone.
  - The switch in the panel header turns the curve off without losing it.
  - The curves combine (regions, then RGB, then each channel) and apply after the tone
    sliders and before colour. They are kept in history, snapshots, presets and copy/sync
    (as the Tone curve group), and are read and written as Camera Raw's
    `ToneCurvePV2012` and `Parametric…` fields in XMP and in Lightroom presets.
- **Color mixer and B&W mix:** Hue, Saturation and Luminance for eight colours, Red to
  Magenta, as in Lightroom.
  - **Hue**, **Sat** and **Lum** each show the eight sliders for one of them; **All** shows the
    three sets together; **Color** shows one colour's three sliders, picked from the swatches.
    Each slider's track shows what it does (the neighbouring colours, grey to colour, dark to
    light).
  - On a black & white photo the panel is the **B&W mix**: how light each colour comes out as a
    grey. **Auto** sets it from the photo so its colours stay apart.
  - Each set has a target button: press on a colour in the photo and drag up or down. The
    colour's own band follows the pointer and its neighbours move a quarter as far.
  - Neighbouring colours overlap, so an adjustment fades from one into the next instead of
    stopping at an edge. Greys are left alone by Luminance and by the B&W mix.
  - The switch in the panel header turns the mix off without losing it. The mix is kept in
    history, snapshots, presets and copy/sync (as the Color mixer and Black & white mix
    groups), and is read and written as Camera Raw's `HueAdjustment…`,
    `SaturationAdjustment…`, `LuminanceAdjustment…` and `GrayMixer…` fields.
- **Color grading:** a tint and a brightness shift for the shadows, the midtones and the
  highlights, and one for the whole photo, as in Lightroom (and its Split Toning before).
  - **All** shows the three zone wheels side by side; **Shadows**, **Mid**, **High** and
    **Global** each show one large wheel with Hue, Saturation and Luminance sliders. On a
    wheel the angle is the hue and the distance from the centre is the saturation: drag, or
    click anywhere on it. A double-click takes the zone's colour away.
  - **Blending** sets how far the zones run into each other, **Balance** gives more of the
    photo to the shadows (negative) or the highlights (positive).
  - It works on black & white photos too (that is split toning), and the header switch turns
    it off without losing it.
  - It follows Lightroom's rendering: on a test chart under fifteen grades the two differ by
    about 1% of the scale on average (`src/grade_reference.rs` checks this on every test
    run). It is read and written as Camera Raw's `SplitToning…` and `ColorGrade…` fields.
- **Detail:** capture sharpening and noise reduction, with a 1:1 preview at the top of the
  panel.
  - **Sharpening:** Amount, Radius (in pixels of the original), Detail (how much fine
    texture is sharpened along with the edges) and Masking, which keeps sharpening off areas
    without edges: at 100 a flat sky is left exactly as it was. Hold ⌥ while moving Masking
    and the photo and the preview show the mask: white is sharpened, black isn't.
  - **Noise reduction:** Luminance, with Detail (how much fine detail is kept) and Contrast,
    and Color, with Detail and Smoothness (how large a colour blotch it reaches).
  - **The preview** shows part of the original at one image pixel per screen pixel; drag in
    it to look elsewhere. Sharpening and noise reduction work at the original's size, so at
    Fit they barely show, as when a sharpened photo is shrunk: judge them in the preview or
    with the loupe at 1:1. Exports get them at full size.
  - The header switch turns the panel's work off without losing it. The settings are kept in
    history, snapshots, presets and copy/sync (as the Detail group), and are read and
    written as Camera Raw's `Sharpness`, `SharpenRadius/Detail/EdgeMasking`,
    `LuminanceSmoothing`, `LuminanceNoiseReductionDetail/Contrast` and
    `ColorNoiseReduction/Detail/Smoothness`. The sliders have Lightroom's names and ranges;
    how strongly each one acts is Laika's own.
- **Lens corrections:** undo what the lens did to the photo.
  - **Enable profile corrections** takes the distortion and vignetting of the photo's lens out,
    from its profile. The lens is the one the photo's EXIF names, on the camera it names; the
    box under the tick picks another (type to search about 1,500 lenses). The panel says which
    lens it found and what the profile corrects for this shot. Distortion and Vignetting set
    how much of the correction to apply (100 is all of it). A corrected photo is enlarged just
    enough that no edge is left empty.
  - **Remove chromatic aberration** brings red and blue back over green towards the corners:
    from the profile when it has the measurements, and measured from the photo's own edges
    when it hasn't.
  - **Manual** Distortion and Vignetting (with its Midpoint) work on any photo.
  - **Defringe** takes the colour out of purple and green edges. Each has an amount and a
    two-ended slider for the hues it takes.
  - Some cameras (Olympus, Panasonic, Fujifilm among them) write their own lens correction
    into the RAW file and macOS applies it on decode. Those photos are left as they are, and
    the panel says so.
  - The profiles are the [Lensfun](https://lensfun.github.io/) database, bundled in the app
    (`assets/lensfun`, CC BY-SA 3.0, see the note there). The maths that applies them is
    Laika's own.
- **Transform:** correct perspective.
  - **Upright** works it out from the photo: **Level**, **Vertical** (level, and verticals
    made vertical: a building photographed looking up stands straight), **Full** (horizontals
    too) and **Auto** (whichever of those the photo clearly supports, kept moderate).
  - **Guided** takes it from you: draw two to four lines on the photo along things that
    should be vertical or horizontal. Drag an end to move a line, double-click an end to
    remove it. Press Guided again to put the tool away.
  - **Vertical, Horizontal, Rotate, Aspect, Scale, X offset** and **Y offset** work by hand,
    on top of Upright. Negative Vertical is for a camera that looked up, as in Lightroom.
  - **Constrain crop** keeps the crop on the part of the canvas the photo still covers, and
    follows as the correction changes. Without it the empty canvas shows black and can be
    cropped away by hand.
  - Each panel's header switch turns it off without losing it. Both are kept in history,
    snapshots, copy/sync (as the Lens corrections and Transform groups) and presets (not
    Upright, which belongs to one photo), and are written under Camera Raw's names in XMP.
    What Upright worked out is kept with the photo, under Laika's own XMP name:
    Lightroom reads the sliders and switches, not Laika's Upright.
  - With a lens correction or a transform on, the loupe above Fit shows the preview enlarged
    rather than the original's pixels. Exports are corrected at full size.
- **Profiles:** a photo's base look, chosen without moving a slider. The Profile row at the
  top of Basic names it; **Browse** opens the browser.
  - The browser shows the photo under every profile, in groups: **Laika** (Color, the
    default; Neutral, Portrait, Landscape, Vivid, Monochrome), **Camera matching**,
    **Artistic** (seven looks) and **B&W** (four colour filters, High contrast, Soft, Sepia,
    Selenium). Point at one to see it on the photo; click to take it.
  - **Camera** (for RAW files that carry the camera's own JPEG) is fitted to that photo: a
    tone curve and a colour matrix that bring Laika's rendering to the camera's.
  - The star on a thumbnail keeps it as a favourite; favourites are listed first.
  - **Amount** (0 to 200) fades the look in or pushes it further. A black & white profile
    leaves the Treatment alone, so the colour mixer still works under it.
  - The profiles are Laika's own, not Adobe's: a Lightroom file's profile isn't read,
    and Laika's is written under its own XMP name.
- **Effects:** the post-crop vignette and grain.
  - The vignette has an Amount, a **Midpoint** (how far in it reaches), **Roundness** (from
    the frame's own rectangle to a circle), **Feather**, and a **Style**: Paint overlay
    (mixes in black or white, as before), Color priority (dims the colours as they are) and
    Highlight priority (a change of exposure). **Highlights** lets bright areas through in
    the last two.
  - **Grain** has an Amount, a Size and a Roughness. Its size is in pixels of the original:
    at 1:1 the loupe shows the very grain the export will have, and at Fit it shows what the
    export looks like shrunk.
- **Calibration:** a tint for the shadows (green to magenta) and a Hue and Saturation for each
  of the red, green and blue primaries, with Lightroom's directions. There is one process
  version so far, and the panel says which.
  - Effects and Calibration each have a header switch, are kept in history, snapshots,
    presets and copy/sync, and are written under Camera Raw's names (`PostCropVignette…`,
    `Grain…`, `ShadowTint`, `RedHue`…). How strongly each slider acts is Laika's own.
- **On the GPU:** Develop's photo is developed by two wgpu compute passes (Metal on a Mac):
  the per-pixel pipeline, then the geometry and the grain. They follow the CPU pipeline
  stage for stage, and the tests develop a set of photos both ways and require every channel
  of every pixel to agree within one level in 255.
  - An edit on a 1800 px preview takes about 6 ms on the GPU against 8 to 26 ms on the CPU,
    depending on how many stages are in use.
  - The CPU pipeline is still there: it is the reference, it does exports, full-size tiles,
    thumbnails and the sharpening mask, and it takes over if there is no GPU or the GPU
    refuses a pass. `LAIKA_GPU=off` uses it for everything.
  - `LAIKA_TIMING=<file>` logs how long each develop took and which did it.
- **Smart previews:** a small stand-in for a photo's original (at most 2560 px, about a
  megabyte), kept in a folder beside the catalog, so a photo can still be developed and
  exported when its file is offline.
  - Build them from the import sheet ("Build smart previews") or for the selected photos
    from the thumbnail's right-click menu; Discard is there too.
  - Under Develop's histogram a line says what the photo is being edited from: Original,
    Original + smart preview, Smart preview, or Original is missing.
  - With only a smart preview, 1:1 shows the preview enlarged, and an export is at most
    2560 px; the export notice says how many photos came from smart previews.
- **Folders:** the Library's Folders panel is a tree of the disks and folders the photos'
  files are in, with photo counts and each disk's free space. A folder is at the top when
  nothing above it is in the catalog; "Show parent folder" in its menu lists the folder
  above it.
  - A folder shows its photos and those in the folders under it ("Don't show photos in
    subfolders" in the menu turns that off).
  - **Missing files and folders** are looked for when a catalog opens, after an import and
    after any change here ("Look for missing photos" does it on demand). A missing folder
    reads "missing" in the tree, missing photos wear a ?, and "Missing photos" appears
    under Catalog while there are any.
  - **Locate missing folder…** asks where the folder is now and points every photo that
    was under it at the same file there, nested folders, virtual copies and smart previews
    included. Pointed at a place none of its photos are in, it changes nothing. A single
    photo's menu has "Locate missing photo…", which also finds its missing neighbours
    beside the file you choose.
  - **Rename…**, **Move to…** and **Create folder inside…** act on disk first and on the
    catalog only if the disk agreed. A move to another disk is refused (move it in Finder,
    then Locate).
  - **Synchronize folder…** compares the folder on disk with the catalog, says what it
    found, and on OK removes the photos whose files are gone and opens the import sheet
    with the new files.
  - **Show in Finder** for a folder, a disk or a photo.
  - Photos with no folder on disk (the sample shoot, Apple Photos albums) are listed under
    the tree by name.
- **Collections:** made, renamed, nested and deleted in the Library's Collections panel.
  - The **+** in the panel's title (or ⌘N) makes a collection, a smart collection or a
    collection set. A right-click on a row renames, deletes (after asking) or moves it to
    the top level; a set's menu makes collections inside it.
  - **Sets** hold collections and show everything in them. Drag a row onto a set to put
    it in, or onto the panel's title to take it out; the chevron folds a set.
  - **Drag photos** from the grid onto a collection. A photo that is part of the selection
    takes the whole selection with it, however many photos that is.
  - **The target collection** ("Set as target collection" in a row's menu) is the one B adds
    the selected photos to and removes them from; it wears a +. Without one, B is the
    Quick collection, as before.
  - **Smart collections** hold whatever meets their rules, now: nothing is stored about
    which photos are in. The editor has a name, "all" or "any", and rule rows over rating,
    flag, label, has adjustments, edit date, capture date, any text, file name, title,
    caption, keywords, camera, lens, aperture, ISO, focal length, file type, folder and
    virtual copy. Dates take "in the last N days" or a day written YYYY-MM-DD. It says
    how many photos match as you build. Double-click a smart collection to edit it.
- **Library filter bar:** Text, Attribute and Metadata above the photos, each switched on
  or off on its own; None switches all three off and keeps what was set in them. ⌘L does
  the same and brings them back; ⌘F is the Text mode with the search field ready.
  - **Text** searches any field (file name, title, caption, keywords, label, camera, lens)
    or one of them, by a rule: contains all, contains, contains words, doesn't contain,
    starts with, ends with.
  - **Attribute:** flags (any of picked, unflagged, rejected), rating (≥, = or ≤ a number
    of stars), colour labels and "no label", edited or unedited, masters or virtual copies.
  - **Metadata:** up to six columns, each listing the values of one thing (date, camera,
    lens, aperture, ISO, focal length, keyword, location, file type, label) with how many
    photos have each. A click chooses a value, ⌘-click adds or removes one, Shift-click
    takes a range (ƒ/2.8 to ƒ/8 is "ƒ/8 or wider"). A column lists what the modes and the
    columns to its left let through, so the columns narrow from left to right.
  - **Presets:** the menu at the right has Lightroom's (Filters off, Flagged, Rated,
    Unrated, Rejected, Edited, Default columns) and yours. "Save current filter as
    preset…" keeps the whole filter under a name; choosing it later is two clicks.
  - **The lock:** unlocked, each source keeps its own filter and a source not seen before
    starts with nothing on; locked, the filter stays as you move between sources. The
    filter and the lock are kept with the catalog.
- **White balance picker (W):** the pipette beside the White balance menu, or W from anywhere.
  - Over the photo, a small loupe beside the pointer shows the pixels there, the block being
    sampled (3 × 3 or 5 × 5 of the pixels on show, chosen in the bar under the photo), its
    colour, and the Temp and Tint a click would set. The Navigator shows the whole photo as
    it would become.
  - A click sets them as one history step: whatever was clicked comes out grey. It reads the
    photo's own light through the crop, straighten and lens corrections, and allows for
    Calibration. A spot that is clipped or nearly black is refused with a note.
  - **Auto dismiss** (on to begin with) puts the tool away after a click. Esc, W or Done put
    it away without touching the photo. The wheel and trackpad still zoom and scroll.
  - **Auto white balance** (⇧⌘U, or Auto in the White balance menu) reads the light from the
    whole photo: it looks for the photo's greys, starting from how it was shot. Like a
    camera's automatic setting, it pulls a photo that is one colour all over (a sunset)
    towards grey. Afterwards the menu reads Custom.
- **Reference view (⇧R):** splits Develop's loupe in two, a reference photo beside the one
  being developed, for matching a set to a hero frame.
  - Drag a photo from the filmstrip onto the reference's half, or right-click a thumbnail
    and choose "Set as reference photo". It stays while you move through other photos, and
    comes back with the catalog. "Clear reference photo" unpins it.
  - The divider drags (or takes the arrow keys when focused). The button beside the
    Reference button puts the reference above the photo instead of beside it.
  - The reference shows as it is developed, fitted to its half. Sliders, tools, ratings and
    shortcuts all still act on the active photo.
- **Soft proofing (S):** shows the photo as an output profile would print it.
  - The Soft proofing panel appears under the histogram: the **profile** (every output
    profile in the Mac's ColorSync folders and under /Library/Printers, or a file through
    "Other…"), the **intent** (perceptual or relative, both with black point
    compensation), and **Simulate paper & ink**, which shows the paper's own white and the
    ink's weaker black instead of the display's.
  - The photo sits on the paper's white while it is proofed, and the histogram and the
    values under the pointer are the proof's.
  - **Show out-of-gamut colours (⇧S)** paints red every pixel the destination can't
    reproduce. Nothing is ever marked for a grey profile: it holds no colour at all, and the
    proof shows that.
  - **Create proof copy** makes a virtual copy tagged with the profile, intent and
    simulation, named after the profile and badged "Proof" in the filmstrip. A proof copy is
    always proofed against its own tag, so the edits that suit one paper stay with that
    copy. Other photos are proofed against whatever was chosen last.
  - The proof starts from the photo's own colours, those outside sRGB included, and ends
    in the display's profile. So a colour between sRGB and Display P3 is marked for an sRGB
    destination and not for a Display P3 one, and a print colour the display can show is
    shown. Export is not changed by any of this. A printer's proof is read from a table
    that reaches a little past Display P3 and Adobe RGB; a colour pushed further out is
    proofed at that edge. While proofing, the loupe is developed on the CPU.
- **Colour management:** a photo keeps the colours its file has, the window shows them for
  the display it is on, and an export writes them into the colour space asked for.
  - **Files.** A file's embedded profile is honoured. One that holds more than 8-bit sRGB
    can (Display P3 from a phone, Adobe RGB or ProPhoto from another editor, any 16-bit
    file) is read without clipping to sRGB, and camera RAW keeps the colours the sensor
    saw outside it. A file with no profile is taken to be sRGB.
  - **Editing.** The pipeline's values are not held to sRGB's range: a colour outside it
    simply has a channel below 0 or above 1, so nothing is clipped until the pixel is
    written out. Saturation can push a colour past sRGB on a display that can show it.
  - **The display.** Develop's loupe, its full-size tiles, Before and Library's large
    previews are developed straight into the profile of the display the window is on, so a
    Display P3 screen shows a Display P3 photo as Preview does. Thumbnails, the Navigator
    and the small previews hold sRGB's colours, shown correctly for the display. Moving
    the window to another display, or changing a display's profile in System Settings,
    redraws everything for it.
  - **Export and Edit In** develop straight into the output colour space: sRGB, Display
    P3, Adobe RGB (1998) or ProPhoto RGB, with its profile embedded. What the space can't
    hold is clipped to it; what it can is the colour the loupe shows.
  - The histogram, the clipping marks and the values under the pointer are those of what
    the loupe shows: the display's, or the proof's while soft proofing.
  - Smart previews and the camera-matching profile stay within sRGB. A display whose
    profile is built on tables instead of primaries and tone curves is treated as sRGB, and
    `LAIKA_DISPLAY=srgb` does that for any display. The interface's own colours are
    not converted, so on a wide-gamut display its accents are a little stronger.
- **Masking (⇧W):** local adjustments, made where a mask says. The Masking tool under the
  histogram opens the Masks panel.
  - A **mask** is one or more components: a **brush**, a **linear gradient** or a **radial
    gradient**. The switch above the three shape buttons says where a new one goes: a mask
    of its own (New), or the selected mask, to **add** to it, **subtract** from it or
    **intersect** with it. A component's way of joining can be changed afterwards, and the
    order of a mask's components (drag them in the list) decides how they combine.
  - **Gradients** are drawn by dragging on the photo: a linear one from where the effect is
    full to where it ends, a radial one from its centre outwards. Their handles move and
    reshape them (the radial's first radius handle also turns it), and a radial gradient
    has a Feather slider.
  - **The brush** has Size, Feather, Flow and Density, **Erase**, and **Auto mask**, which
    keeps the paint to pixels like the one under the brush's centre, so it doesn't spill
    across an edge. Its outline follows the pointer. The wheel and trackpad still zoom.
  - Each mask has its own **sliders**: exposure, contrast, highlights, shadows, whites,
    blacks, temp, tint, texture, clarity, dehaze, saturation, sharpness and noise. Where
    masks overlap their adjustments add up. Local sharpness and noise are simpler than
    the Detail panel's: they work on the fine detail Texture uses.
  - **O** (or Show overlay) tints the photo where the selected mask applies, in red,
    green, blue or white and at the opacity you set.
  - The list's eye switches a mask off without deleting it; **Invert**, **Duplicate** and
    **Delete** act on the selected row (a mask, or one of its components).
  - Masks are part of the photo's settings: every change is a history step, and they
    follow the photo through undo, snapshots, virtual copies, Copy and Sync settings (the
    Masks group), the catalog and export at full size. They are laid on the photo itself,
    so they stay on what they were drawn on through crop, straighten, lens corrections and
    Transform.
  - **Select** finds something in the photo and makes a component of where it is:
    **Subject**, **Sky**, **Background**, **Object** (drag a box around the thing) and
    **People**, whole or by part (face, skin, hair, eyes, lips). The search runs in the
    background; the component is in the list at once and says "looking…" until its map
    arrives. A found component adds, subtracts and intersects like any other.
    - Subject, Background, Object and People use the models macOS ships in its Vision
      framework; nothing is downloaded and no photo leaves the Mac. Sky is found by
      Laika's own detector, which is not a learned model: it needed no touching up
      on about seven landscapes in ten, and it can take a pale wall or smooth water at
      the top of a frame for sky. Skin and hair are worked out from the colours of the
      face that was found, not by a model, and have not been tried on real portraits.
    - What is found is kept with the catalog and found only once for each photo. Pasting
      or syncing such a mask to another photo finds the thing again there, and so does a
      file that another app has saved over. **Find again** asks afresh.
  - **Range** components select by the photo's own values: **Luminance** (from, to and how
    smoothly it falls off), **Colour** (click the colour on the photo, then set the
    tolerance; click again to pick another) and **Depth**, for photos whose file carries a
    depth map (Portrait-mode photos from a phone).
  - A masked photo is developed on the CPU, not the GPU.
- **Edit in another app (⌘E):** hands the selected photos to Photoshop, Pixelmator Pro,
  Affinity Photo or any other editor, and takes their saves back. Also "Edit in…" in the
  header and in a thumbnail's menu.
  - The dialog offers the editors found in the Applications folders (and "Other…" for any
    application or command), and what to hand over: **a copy with Laika
    adjustments** (a TIFF beside the original, `name-Edit.tif`, 16 or 8 bits, in sRGB,
    Display P3, Adobe RGB or ProPhoto RGB), **a copy of the file**, or **the original file**. A RAW, a
    sample or a photo in the Photos library can only go out the first way. The editor and
    the choices are remembered.
  - A copy becomes a photo of its own in the catalog at once, with the original's capture
    time (so it sorts beside it), rating, flag, label, keywords, title, caption and
    collections, and no adjustments: they are in its pixels.
  - Every file handed over is watched. When the editor saves, the thumbnail, the loupe,
    the zoom tiles and the photo's size are read again, with no import. A save is taken
    once the file has stopped changing, a few seconds after it is written. The watch list
    is kept with the catalog, so a save made while Laika was closed is picked up
    when it next opens.
  - `LAIKA_EDITOR=/path/to/app-or-command` adds an editor to the list, for scripts.
- **Virtual copies:** ⌘' (or right-click a thumbnail) makes another version of a photo over the
  same file, starting from its current settings, metadata, history and snapshots. The versions
  are then independent: develop one black & white and one colour, rate them apart, export both
  as two files. A copy carries a badge with its name in the grid and filmstrip and sits beside
  its master. Copies live in the catalog only: the file's XMP belongs to the master, and
  removing a copy never touches the file (a file can only go to the Trash when every version
  of it is being deleted). Set Copy as Master, in the right-click menu or the Metadata panel,
  swaps the two roles.
- **Presets:** the Presets panel lists presets in groups you can open and close: the six
  built-in ones, your own, and Favourites.
  - **+** or ⌘⇧N saves the current settings as a preset. You choose which setting groups it
    holds (white balance, tone, tone curve, presence, treatment, vignette, colour mixer, B&W mix,
    colour grading, detail, lens corrections, transform, grain, calibration, profile) and
    which group it goes in.
    Applying a preset changes only what it holds; the crop is never touched.
  - Click a preset to apply it as one undoable step; hover to see it in the Navigator. While
    it's the photo's latest step, **Amount** (0–200) turns its effect down or up.
  - Right-click a preset for favourites, rename, update with the current settings, move to
    another group, export for Lightroom, or delete. Right-click one of your groups to rename
    or delete it.
  - Lightroom `.xmp` presets import with the import button, by dropping them on the window,
    or by opening them with Laika. Their Basic settings, white balance, treatment,
    tone curve, colour mixer, B&W mix, colour grading, sharpening, noise reduction, lens
    corrections, the Transform sliders, the vignette, grain and calibration apply; anything
    else (a profile, Upright…) is named in a notice and left out. Exported presets open in Lightroom.
  - Presets are shared by every catalog (`develop-presets.json` beside the preferences).
- **History and snapshots:** every edit to a photo is kept in the catalog, with no limit, and
  comes back after a restart. Hover a history step to see it in the Navigator without
  changing the photo; click to go back to it. The ✕ clears the history and keeps the photo
  as it is. Snapshots are named copies of the settings: **+** or ⌘N saves the current ones,
  a click applies one as an undoable step, and hovering previews it. Right-click a snapshot
  to rename it, update it with the current settings or delete it. Right-click a history
  step to make a snapshot from it or to clear the steps above it.
- **Copy, paste and sync:** Copy Settings asks which groups (white balance, tone, presence,
  treatment, vignette, crop) to copy; Sync Settings copies them from the active photo to the
  rest of the selection. White balance travels as Kelvin between RAW files. Auto Sync applies
  every edit to all selected photos as you make it. Match Total Exposures evens out brightness
  using each photo's shutter, aperture and ISO.
- **Crop and straighten (R):** drag the crop's edges and corners, ⌘-drag along a horizon to
  straighten, or use Auto. Choose an aspect (or a custom ratio) and lock it; O cycles the
  guides, X turns the crop on its side, Enter keeps it and Esc cancels. A straightened crop
  always stays clear of empty corners. Crops show in thumbnails and export, and are saved
  to XMP as Camera Raw's crop fields.
- **Library:** catalog, folder and collection sources with counts; the filter bar (below);
  sort; thumbnail size; quick develop; keywords; title and caption. There are three views,
  switched from the toolbar or by keyboard:
  - **Grid:** cells with file names, ratings and flags, plus the inspector.
  - **Loupe (E):** the active photo large. Z, space or a click zooms in; drag pans. I cycles
    an info overlay (file name and capture time, then exposure).
  - **Compare (C):** a Select and a Candidate side by side with one shared zoom and pan, so
    both panes show the same part of their photo. ←/→ change the candidate, ↑ makes it the
    select, ↓ swaps, and Tab moves the keyboard to the other pane.
  - **Survey (N):** the selected photos tiled. ←/→ move among them and / drops one out.
  - **Lights and preview:** L dims and then hides the panels; F shows the active photo alone
    on black, full screen. In Loupe, Compare, Survey and the preview, ratings, flags and labels
    go to the active photo only.
  - **Culling:** P picks, X rejects and U unflags; 6–9 set colour labels; with Caps Lock on,
    each moves to the next photo. Rejected photos are dimmed, the filter bar finds them, and
    ⌘⌫ removes the rejected photos in the current source after asking whether to only remove
    them from the catalog or also move their files to the Trash. Label names are set per
    catalog in the Catalogs dialog and are written to files as `xmp:Label`.
  - **Selecting several:** click, ⌘-click and ⇧-click work as in Lightroom, in every view and
    the Develop filmstrip. ⌘A selects all shown and ⌘D returns to one. In the Library,
    ratings, pick, B, keywords, quick develop, presets, Reset, Paste and Save/Read Metadata
    apply to the whole selection; in Develop they apply to the active photo (the one with
    the bright frame). Hover a collection and click + to add the selection; Backspace removes
    it from the collection you're viewing.
  - **Gallery:** no chrome at all. Photos sit edge to edge in justified rows that keep each
    photo's shape, with 2 px gutters. Esc leaves; F toggles macOS full screen.
  - **Timeline:** newest first, grouped by capture day under date headers. A scrubber on the
    right marks years and months, follows the scroll, shows the month under the pointer, and
    jumps on click or drag.
- **Catalogs:** everything is saved to a SQLite catalog. The first one is created at
  `~/Library/Application Support/Laika/catalog.sqlite` and starts empty, with an option to
  try the sample shoot.
  If you already used the app before the rename, Laika looks in the previous Application Support
  folder when the new one does not exist. Existing catalogs, preferences and backups stay in place.
  - **Switching:** click the catalog name in the header (or press ⌘⇧O) to create, open or
    switch catalogs. The last-opened one reopens at launch.
  - **Saving:** discrete edits are saved immediately and slider drags within 400 ms. Your
    selection, view, source, filter and sort are restored next time.
  - **Upgrades:** a catalog is backed up to `<file>.schema-<n>.backup` before its schema is
    upgraded, and a catalog from a newer version is refused untouched.
  - **Background saving:** writes run in the background. The header shows Saved, Saving… or Not
    saved. If saving fails (a locked or read-only catalog, a full disk), a banner explains why.
    Your edits are kept and retried every 10 s, or immediately with Retry.
  - **Backups:** catalogs are backed up into `Backups/` next to the catalog file, once a week at
    quit by default, and the newest 10 are kept. Change the schedule, back up now, or restore a
    backup from the Catalogs dialog. A restore first backs up the current catalog.
  - **Testing:** set `LAIKA_CATALOG=/path/to/file.sqlite` to use a specific catalog
    without touching preferences.
  - **Originals:** they're referenced where they are. Laika changes one only when you save
    metadata to it (below), and never touches Apple Photos originals.
- **Import → Apple Photos** reads a Photos library in place. It never writes to the library: it
  reads a temporary copy of the library's database and references each original inside the
  bundle. Albums become collections and favourites become picks. Videos, hidden photos and
  shared-album items are skipped, and running it again adds only new photos.
- **Following a Photos library:** imported with "Keep this catalog in sync with the library"
  ticked (it is by default), the catalog follows the library from then on. It goes one way, from
  Photos to Laika, and needs no network.
  - **When:** the library is read when the catalog opens, and again a few seconds after its
    database changes. **Catalogs → Apple Photos** shows how up to date the catalog is, and has
    **Sync now** and **Stop following**.
  - **Added in Photos:** the photo comes into the catalog.
  - **Deleted in Photos:** the photo stays in the catalog with its edits and shows under
    **Missing photos**. Restored in Photos, it is no longer missing.
  - **Albums:** the collections made from them follow their names, their photos and which
    albums there are. A collection keeps the set you filed it in.
  - **Titles, captions, keywords and picks:** copied when a photo comes in, and the catalog's own
    after that. A change in Photos doesn't overwrite them.
  - **Removed from the catalog here:** the photo stays out. Importing the library by hand
    brings it back.
- **Importing files:** the Import sheet takes a camera card, a folder or files, or anything
  dropped on the window or opened with Laika. Review the photos found, untick any you
  don't want, then choose:
  - **Add:** keep the files where they are.
  - **Copy or Move:** into a destination, optionally in `YYYY/YYYY-MM-DD` folders.
  - **Naming:** original, date + original, or custom name + number.
  - **On import:** a develop preset and keywords to apply, and whether to skip duplicates.

  Copies are verified against the original's SHA-256 before they count. Duplicates are found by
  content hash (and flagged by name and size beforehand). Escape cancels an import and removes
  anything it copied. A move removes originals only after the catalog has recorded the copies.
  The settings are remembered per catalog.
- **RAW:** RAW files decode through Apple Core Image (`CIRAWFilter`) into a linear-light
  working space. Tested formats: Canon CR2, Nikon NEF, Sony ARW, Fujifilm RAF, Olympus ORF,
  Panasonic RW2, Pentax PEF and DNG.
  - **White balance:** in real Kelvin/tint. Temp reads the camera's As shot value (e.g.
    "5290 K"), and the presets (Daylight, Cloudy, Shade, Tungsten, Fluorescent, Flash) are
    absolute.
  - **Colour:** at default settings, colour lands within a median CIEDE2000 of 3 of the
    camera's own JPEG rendering (see backlog L04).
- **Metadata in files (XMP):** ratings, keywords, titles, captions and develop settings are
  written as Lightroom writes them, so Lightroom Classic, Bridge and Camera Raw read
  Laika's changes and the reverse.
  - **Where:** RAW and HEIC files get a `name.xmp` sidecar. JPEG, PNG, TIFF and DNG files get it
    embedded, without re-encoding their pixels. A write goes to a temporary copy, is read back
    to check it landed, then replaces the file.
  - **Fields:** develop settings use Camera Raw's names (`crs:Exposure2012`,
    `crs:WhiteBalance`, `crs:Temperature`, ...). Everything else in a file's XMP is kept as it
    was. They are marked `crs:AlreadyApplied="False"`, which Lightroom needs before it will
    apply settings embedded in a JPEG or TIFF. Settings marked as already applied (a file
    Lightroom exported) describe how its pixels were made and are not applied again.
  - **When:** ⌘S saves the selected photo's metadata to its file, and ⌘⌥R reads it back in. Or
    turn on "Automatically write changes into XMP" in the Catalogs dialog to save after every
    change; its "Save to files" button catches up every photo with unsaved changes.
  - **Changes from other apps:** files are checked when the catalog opens, when the window
    comes forward and when a photo is selected. A photo another app changed gets a badge, and
    its Metadata panel offers Read from file or Overwrite file.
  - **On import:** XMP, IPTC and sidecars are read, so ratings, keywords, titles, captions and
    develop settings from other apps come in, and sidecars are copied with their RAW files.
    Camera and GPS location are read from EXIF.
- **Formats and export:** other images decode through macOS ImageIO, which handles HEIC,
  orientation and colour profiles.
- **Export** (⌘⇧E) opens a dialog with presets: Web 2048, Email, Full-size JPEG, Print TIFF
  and Originals, plus your own. Its settings cover:
  - folder, subfolder and what to do with existing files
  - naming templates
  - format: JPEG, PNG, TIFF or the original file, with quality and a JPEG size limit
  - colour space (sRGB, Display P3, Adobe RGB or ProPhoto RGB, with the profile embedded)
    and bit depth
  - resizing and output sharpening
  - which metadata to keep, with location and person info strippable
  - a text or image watermark
  - Show in Finder or open the files in an app afterwards

  Exports run in the background with progress and Cancel in the header. ⌥⌘⇧E exports again
  with the last settings.
- **Large catalogs:** the grid only builds the rows on screen. Thumbnails load on demand, are
  cached in `~/Library/Caches/Laika/thumbs`, and at most 400 are kept in memory.

### Full Disk Access

macOS protects the Photos library. Run from a terminal that has Full Disk Access (`cargo run`),
Laika inherits it. Launched from Finder or with `open`, it needs its own grant: the import
dialog shows a button that opens the right pane in System Settings. A catalog that follows a
library it can't read says so once, and shows the same button under **Catalogs → Apple Photos**.
If you granted access to a previous build under the old name, grant Laika access when prompted.

The sample shoot is generated in code from the design's gradients and sunset scene, so there are
no image assets.

## Shortcuts

| Key | Action | Key | Action |
| --- | --- | --- | --- |
| G / D | Library grid / Develop | ← → ↑ ↓ | Previous / next photo |
| ⇧G | Gallery | T | Timeline |
| E / Enter | Loupe (double-click too) | C / N | Compare / Survey |
| Z / Space | Zoom in Loupe and Compare | I | Info overlay |
| ↑ / ↓ (Compare) | Make select / swap | Tab (Compare) | Other pane |
| / (Survey) | Drop the active photo | L | Lights dim, out, on |
| F | Full-screen preview | ⌃⌘F | Full-screen window |
| Esc | Back: preview, lights, zoom, then the grid | = / − | Bigger / smaller photos |
| \\ | Before / after | 0–5 | Rating |
| ⌘U | Auto tone | ⌘⇧R | Reset |
| W | White balance picker | ⇧⌘U | Auto white balance |
| ⇧R | Reference view | S / ⇧S | Soft proofing / out-of-gamut warning |
| ⌘E | Edit in another app | ⇧W / O | Masking / show the mask's overlay |
| ⌘F | Find: the filter bar's Text mode | ⌘L | Filters off and on again |
| B | Add to / remove from the target collection | ⌘N (Library) | New collection |
| ⌘⇧C / ⌘⇧V | Copy / paste settings | ⌘⇧I / ⌘⇧E | Import / export |
| ⌥⌘⇧E | Export with previous settings | ⌘N | New snapshot (Develop) |
| ⌘⇧N | New preset (Develop) | ⌘' | Create virtual copy |
| J | Clipping overlays (Develop) | ⌥⇧⌘T | Tone curve targeted adjustment tool |
| ⌘⇧O | Catalogs | ⌘Q | Quit (saves, then backs up if due) |
| ⌘↩ | Start the import (in the Import sheet) | Esc | Cancel the import / close the sheet |
| ⌘S | Save metadata to the file | ⌘⌥R | Read metadata from the file |
| ⌘A / ⌘D | Select all / only the active photo | ⇧← ⇧→ | Grow the selection |
| ⌘-click / ⇧-click | Add or remove / select a run | ⌫ | Remove from the collection on show |
| P / X / U | Pick / reject / unflag | 6–9 | Red, yellow, green, blue label (again to clear) |
| R | Crop tool (Enter keeps, Esc cancels) | O / X (crop) | Cycle guides / swap aspect |
| ⌘⇧C / ⌘⇧V | Copy settings (choose groups) / paste | ⌘⇧S | Sync settings to the selection |
| ⌥⌘⇧A | Auto Sync on/off | ⌥⌘V / ⌥⇧⌘M | Paste from previous / match total exposures |
| Caps Lock | Auto-advance after a rating, flag or label | ⌘⌫ | Delete rejected photos… |

On a focused slider: arrow keys step, Shift+arrows fine-step, and R or a double-click resets.

## mkit components used

SegmentedControl (module switch, treatment), ToggleButton (the filter bar's modes),
VirtualList (its metadata columns, with counts and ⌘/Shift selection), Tree (the Folders
panel, with counts and right-click; also the export presets), PrecisionSlider (all develop sliders,
bipolar), Slider (also the two-ended defringe hue ranges), Select (white balance, sort,
preset, vignette style, proof profile), Combobox (the lens profile box), Checkbox, Button, IconButton, Tooltip,
DisclosureTrigger/Panel, Viewport (the loupe and the Detail panel's 1:1 preview; its pointer
events and overlay layer carry the white balance picker), SplitPane (reference view: the
reference and the active photo are its two panels), LayerPanel (the Masks panel's list: a
mask is a group with an eye, its components the rows under it), SearchField, TextField, TagInput, EmptyState,
InteractiveHistogram, CurveEditor (the tone curve graph), ColourWheel (the grading wheels) and
Switch (the panel switches).
The Temp, Tint and colour mixer sliders use PrecisionSlider's gradient track.
Colours, type, spacing, radii and control heights come from `ui::COMPACT_DARK`. That is mkit's
`SHADCN_DARK` with one step smaller type (13/11 px), shorter controls and a smaller spacing scale.
Change those tokens to adjust density everywhere; the app's fixed sizes are in `ui::layout`.

## Not built yet, and where it departs from the design

- The spot removal and red-eye tools are present but marked unavailable.
- The histogram is drawn here because mkit's `Histogram` stacks the channels instead of
  overlaying them. The library grid and filmstrip are also custom, because mkit has no grid
  component.
- mkit's `Viewport` adds its own zoom strip above the loupe.
- Temp and Tint get a gradient line under the slider, because mkit's track can't be tinted.
- Text uses the system font and Menlo, the design's own fallbacks, because Geist isn't bundled.
- Camera details for the sample photos are placeholders.
- Edits made in Apple Photos aren't carried over; Laika starts from the original.
  Live Photo videos, shared albums and smart albums aren't imported.
- The filmstrip shows the 40 frames around the selection rather than the whole source.
