# Laika user guide

Choose the task you want to do. In Develop, select **?** on a panel header to open its guide in Laika.

## Get started

- [Open or import photos and videos](help/import.md)
- [Organize and review photos](help/library.md)
- [Find photos of people](help/people.md)
- [Find similar photos](help/find-similar.md)
- [Edit a photo in Develop](help/develop.md)
- [Export a finished copy](help/export.md)
- [Keep edits safe and find originals](help/catalogs.md)

## Change Settings

- [Settings reference](help/settings.md)

Open **Settings…** with **⌘,** on macOS or **Ctrl+,** on Linux. Settings opens in a separate window, so you can keep working in the catalog. Search by name or choose a section in the sidebar. A dot marks a setting that differs from its default. Look for **Applies after restart** when a change takes effect on the next launch.

Select **?** beside a Settings section title to open its reference. Press **⌘K** or **Ctrl+K** and search for **Theme: Light** or **Turn Off GPU Acceleration** to change a setting from the command palette.

To set the thumbnail disk cache to 7 GB, search for **Thumbnail disk cache**, enter **7** in the number field, and press Enter.

Set app defaults in their regular Settings sections. To give the open catalog its own value, open **This Catalog** and change the setting there. Each row shows its effective value and whether it comes from the app or a catalog override. Select **Use app default** to clear an override immediately. The catalog file and its backups carry its overrides.

Search matches setting names, help text, and keywords. Select **Changed** to see settings you’ve changed. Use **Reset** on a row, **Reset Section** for one section, or **Reset All App Settings** to restore app defaults. Laika lists the affected settings before it applies a reset.

If Laika has trouble starting, hold **Shift** while opening it, or start it with `--safe-mode`. After three incomplete launches, Laika offers Safe Mode at startup. Safe Mode uses CPU rendering and sRGB and opens without a catalog. Select **Review Saved Settings** to reset the skipped preferences or keep the GPU off for the next normal launch. Changes made in the temporary Settings session do not overwrite saved preferences.

### Set startup, language, and region

In **Settings → General → Startup**, choose which catalog opens and whether to restore the last view or start in Grid. You can choose when to show Welcome and whether to restore the last selected photo when launching into Develop.

Under **Language and Region**, choose English (UK), English (US), or **System**. Spelling changes as soon as you select a language. You can set date order, clock format, the first day of the Timeline calendar, and Map and metadata units independently. These choices format camera-local capture times without modifying them. The export filename token `{date}` uses the chosen date order and omits separators, such as `17042026` for day, month, year.

Under **Confirmations**, select **Show Again** beside a hidden Develop tip, or choose **Reset All Warnings** to restore all of them.

### Customize the workspace appearance

Open **Settings → Appearance** to set the interface scale, text size, density, theme, and accent. **Reduce motion** and **Increase contrast** can follow the desktop or be set independently in Laika.

Choose separate photo surrounds for Library Loupe, Develop, and soft proofing. Choose **Simulated paper** to keep using the proof profile’s paper colour, or choose a fixed shade for proofing.

Choose **Compact** or **Expanded** Grid cells and turn individual text and badges on or off. **Tint Grid cells by label** uses the photo’s colour label even when the label dot is hidden. Filmstrip ratings, badges, and stack counts have their own switches. In Loupe, press **I** to cycle the two information overlays and turn them off. Set each overlay’s lines under **Loupe Information**.

### Move settings to another computer

In **Settings → General**, choose **Export Settings…**, select what to include, and save the `.laikasettings` archive. On the destination computer choose **Import Settings…** and review the additions, replacements, and skipped entries before applying them. Open the destination catalog first to bring in keyword sets. Include **Shortcuts** to move your saved sets and active selection.

Use **Settings Files…** to reveal the preference files, preset files, or the catalog that holds the keyword sets.

### Customize keyboard shortcuts

In **Settings → Keyboard**, choose **Laika**, **Lightroom-style**, or a saved set. Search by command name or choose **Find by Key…** and press a shortcut to see what uses it. Select a binding to replace or remove it, or choose **Add…** to keep another key for the same command. Press **Escape** to cancel recording, or choose **Use Esc** to record Escape itself.

If the key is already assigned in the same context, Laika names the affected commands. Choose **Reassign** to move the key or **Cancel** to keep the existing assignments. The menus and **Help → Keyboard Shortcuts** update as changes are applied.

Editing a built-in set creates a named copy. Use **Duplicate Set…** to name a copy before editing, **Reset** to restore a command’s original bindings, or **Reset Set…** to restore the whole set. Use **Export Set…** and **Import Set…** to move one set between computers. A recorded Command shortcut on macOS maps to Control on Linux, and vice versa.

## Choose photos in Library

Open **Settings → Library** to choose when flagging, rating, or labelling advances to the next photo. **Never** applies across catalogs. You can also choose whether a repeated rating key clears the rating, what **Return** and a double-click open, and whether Loupe actions apply to the active photo or the full selection.

New catalogs use the default sort order, Grid thumbnail size, and Library view you choose here. **This Catalog** can override imported stack expansion, whole-stack ratings and flags, the Timeline day boundary, and colour labels. Choose Lightroom or Bridge names or edit the five names. Existing assigned labels keep their colour slot when you switch sets.

**Delete Rejected Photos** can ask every time or only above a photo count. At or below the threshold, Laika removes catalog entries, keeps the original files, and lets you undo the removal.

- [Pick photos in Grid](help/grid.md)
- [Browse a Gallery](help/gallery.md)
- [Find a photo by date](help/timeline.md)
- [Find and tag photos on the Map](help/places.md)
- [Group photos into stacks](help/stacks.md)
- [Organize and apply keywords](help/keyword-list.md)
- [View and edit photo metadata](help/metadata.md)
- [Review one photo in Loupe](help/loupe.md)
- [Adjust, trim and export video](help/video.md)
- [Choose between two photos](help/compare.md)
- [Narrow a group in Survey](help/survey.md)

## Work in Develop

In **Settings → Develop → Default settings**, choose a base recipe with a profile, lens
corrections, sharpening, and noise reduction, or select a saved Develop preset. Add a camera
rule using the model name shown in the photo’s EXIF. Leaving the ISO fields empty matches
all ISO values. An ISO range includes both endpoints and takes precedence over the rule
for all ISO values. Photos without a matching rule use the global recipe.

To capture a recipe from an edited photo, select **Set Default from This Photo…** in the
Develop History panel. Select **Global Default** or a camera rule, then choose **Use This
Photo**. Open **Settings → This Catalog** to set defaults for just the current catalog.
Saved recipes take effect on new imports and when you select **Reset** in Develop. Those
starting points appear as **Default settings** in History.

Use **Auto Tone on import** and **Correct matched lenses on import** for additional import
adjustments. Existing Develop edits read from a photo or its sidecar take precedence.
Develop settings also include independent zoom targets for click and Space, clipping and
mask overlay colours, a crop guide, and a Before and After layout. Wheel adjustment over
sliders is off by default. A history limit applies to each photo from its next edit.

- [Make a quick edit and export](help/quick.md)
- [Zoom and move around the photo](help/navigator.md)
- [Apply a look with Presets](help/presets.md)
- [Save a version with Snapshots](help/snapshots.md)
- [Return to an earlier edit](help/history.md)
- [Check shadows and highlights](help/histogram.md)
- [Set white balance, light, and presence](help/basic.md)
- [Choose a rendering profile](help/profile-browser.md)
- [Shape contrast with the Tone curve](help/tone-curve.md)
- [Change individual colors](help/color-mixer.md)
- [Add a color grade](help/color-grading.md)
- [Sharpen and reduce noise](help/detail.md)
- [Correct a lens](help/lens.md)
- [Correct perspective](help/transform.md)
- [Add a vignette or grain](help/effects.md)
- [Fine-tune camera colors](help/calibration.md)
- [Crop and straighten](help/crop.md)
- [Remove objects, heal spots, and correct red eye](help/retouch.md)
- Use **Photo → Enhance** for **Super Resolution (2×)** or **Denoise**. Laika processes the
  developed photo on your device and writes a separate 16-bit linear TIFF. The first use of
  each mode asks before downloading its model. Follow the job in **Activity** and configure
  the output folder and stacking in **Settings → Develop**.
- Select an exposure bracket or overlapping photos and choose **Photo → Merge**. For **HDR
  Panorama**, group each bracket with **Auto-Stack by Capture Time** and select the bracket
  stacks. Laika uses the original image data and saves a new editable linear DNG. Follow
  progress in **Activity**. **Settings → Develop** controls alignment, deghosting, panorama
  projection, boundary warp, edge fill, Auto Tone, and stacking.
- [Adjust a part of a photo](help/masking.md)
- [Preview how a print will look](help/soft-proofing.md)

## Annotate a photo

In **Develop**, open **Annotate** from the tool strip. Add text, a rectangle, an ellipse, a line, an arrow, or a placed image. Use the layer list to select, hide, reorder, or delete artwork. Click the photo to position the selected layer, or enter its position and dimensions in the panel.

Text layers have font, size, alignment, colour, and shadow controls. Use a hex value such as `#FFFFFF` for white or `#FFFFFF80` for translucent white. Laika embeds placed images in the catalog. The artwork stays editable and its position follows the cropped frame when you change the crop.

Choose **Annotations** in **Copy Develop Settings…** to paste the layers onto other photos. Set the starting font, text size, colour, and available font lists under **Settings → Develop** on macOS and Linux. Text watermarks in **Export** use bundled IBM Plex on macOS, Linux and Windows.

## Remove the background

On a Mac with Vision subject detection, choose **Photo → Remove Background**. Laika opens the subject mask in Develop and previews the cutout on a checkerboard. In **Masks**, add or subtract a Brush component to refine the edge. Turn on **Show overlay** when you need to see the area behind the cutout while brushing.

Choose **Transparent**, **Colour**, or **Blur** under **Cutout background**. A solid colour accepts a hex value such as `#FFFFFF`. To keep transparency, choose PNG, TIFF, or JPEG XL in **Export** or **Save a Copy**. JPEG and other colour-only exports use white for a transparent cutout. Switch off the subject mask to keep the original background.

## Copy, paste, and drag photos

In Loupe or Develop, use **Edit → Copy Photo to Clipboard** (⌘C on macOS, Ctrl+C on Linux and Windows) to copy the developed photo. Use **Edit → Paste Photo from Clipboard** (⌘V or Ctrl+V) to add an image to the catalog. Laika saves it in the **Clipboard** folder beside the catalog.

On macOS and Wayland, drag a photo from the Library grid into another app to share a rendered copy. Hold Option or Alt as the pointer leaves Laika to share a copy of the original file. Photos with protected location data use a rendered copy.

In **Settings → Export**, choose **Clipboard and drag preset** to use a saved export preset’s size, format, and colour space. The default is a full-size sRGB JPEG. The two drag settings choose what a plain drag or a drag with Option or Alt hands to the other app. Copying photos on Linux requires `wl-clipboard` on Wayland or `xclip` on X11.

## Save and export a photo

Choose **File → Save a Copy…** (⇧⌘S on macOS, Ctrl+Shift+S on Linux and Windows) to save the active photo with its Develop edits. On macOS, choose the format and quality in the save panel. On Linux and Windows, choose them before opening the system file picker.

The save dialog starts beside the original when its folder is available. On macOS and Linux, choose a **Save a Copy preset** in **Settings → Export** and optionally set a default format, quality, or folder.

In **File → Export…**, the preview shows the active photo encoded with the current export settings. Check its dimensions and file size as you change format, quality, or sizing.

Desktop **Export** offers **JPEG XL** at 8 or 16 bits per component. Turn on **Lossless compression** to preserve the rendered samples exactly. Leave it off to control compression with **Quality**. You can import the exported `.jxl` back into Laika.

**HEIC** appears when a system HEVC encoder is available. The preview shows an estimated file size because the system encoder can vary between runs. Windows HEIC exports use sRGB. The Linux build uses the installed libheif HEVC encoder, with setup details in the [packaging guide](../packaging/README.md).

### Add a border or fit a sharing canvas

In **Export → Border and canvas**, enter a width in pixels for **Border** or **Inner mat**. The mat sits between the photo and the border. Use a hex colour such as `#FFFFFF` for either. Leave a width at zero to omit it.

Choose **1:1**, **4:5**, or **9:16** to fit the whole photo on a fixed-ratio canvas with solid or blurred padding. With a fixed ratio, **Image sizing** sizes the canvas and **Don’t enlarge** applies to the photo inside it. With **No fixed ratio**, the border and mat add to the resized photo’s dimensions.

Start with **Instagram Square** (1080 × 1080), **Instagram Portrait** (1080 × 1350), or **Instagram Stories** (1080 × 1920). To reuse your own framing, enter a name and choose **Add preset**.

## Shoot tethered

On macOS and Linux, choose **File → Tethered Capture…** and select the folder where your camera utility saves still photos. Laika applies your Develop preset as frames arrive and shows the newest frame in a separate Loupe. [Set up a tethered session](help/import.md#shoot-into-a-tethered-session)

## Print photos and contact sheets

Select photos in Library and choose **File → Print…** (⌘P on macOS, Ctrl+P on Linux and Windows). **One photo per page** fits each photo inside the margins. **Contact sheet** starts at four columns by five rows and adds pages as needed. Captions use the photo’s caption, then its title, then its filename. You can choose filenames or turn captions off.

Set paper size, orientation, margins, and sharpening in the print dialog. Laika starts from the catalog’s paper, margin, and sharpening defaults and uses the soft-proof profile and intent for colour. Choose another ICC profile for the current job or use **Save Print Defaults** to remember paper, margins, sharpening, profile, and intent for the catalog. On macOS and Linux, the paper, margin, and sharpening defaults are also available in **Settings → Export**.

**Print…** opens the system print dialog. **Save PDF…** saves all pages at 300 ppi and offers 16-bit output. **Save JPEG…** writes one 300 ppi JPEG per page. Choose an output folder when saving multiple JPEG pages.

## Play a slideshow

Choose **Window → Slideshow…** (⇧⌘P on macOS, Ctrl+Shift+P on Linux and Windows). The slideshow follows the current Library source’s filtered sort order and fits each photo on screen with its Develop edits. On macOS and Linux, it also plays clips with their saved trim, colour adjustments and audio. Clips advance when playback finishes.

Choose how long to show each slide, then select **Cut** or **Fade**, a background, and a caption field. **Loop slideshow** starts over after the last photo. Laika remembers your choices when you play. If Reduce Motion is on, slides cut between photos.

Laika opens playback full screen on another display when the window system supports choosing an output. Move the pointer to the top of the slideshow for controls, or press Space to pause and resume, Left or Right to step, and Esc to close.

## Publish a collection

On macOS and Linux, add a folder, S3-compatible bucket, or SFTP destination in **Settings → Privacy → Publish destinations**. For a server, turn on **Publish destinations** and choose **Allow Uploads** on that destination’s row. **Work offline** pauses server uploads and still allows folder publishing.

Open a Library collection and choose **File → Publish Collection or Album…**. Choose a destination to see new, modified, and unchanged photos, then click **Publish**. Collections deliver edited sRGB JPEGs without embedded photo metadata. The first delivery creates a dedicated folder or prefix. Subsequent runs reuse it and send the changed photos. Files from earlier deliveries stay at the destination when a photo leaves the collection.

Use an HTTPS bucket URL with its bucket name in the path for S3, such as `https://storage.example.com/bucket/deliveries`. Enter the signing region and access key pair. For SFTP, enter an absolute URL such as `sftp://files.example.com/deliveries`, the server’s SHA256 host fingerprint, and the username and password. Laika stores login details in the system keychain.

## Make and publish an album

- [Make and publish a photo album](help/album.md)

On macOS and Linux, select photos in Library and choose **Library → New Album from Selection…**. Open **Album** and choose a layout. Arrange and resize photos in **Desktop**, then check their order in **Tablet** and **Phone**. Use **Photo** for captions and alt text, **Page** for the title and links, and **Theme** to start with Studio, Paper, or Laika.

In **Output → Encoding Presets…**, choose **Balanced** for general sharing, **Small and fast** for a smaller WebP album, **Maximum compatibility** for JPEG, or **Archive** for original-size developed JPEGs. Use **Preview in Browser** to review the page and **Export Album…** to create the upload folder.

Keep `index.html` and `images/` together when uploading to a static host such as Netlify Drop or Cloudflare Pages. After a change, use **Re-export** and upload the refreshed folder to the same site. The help topic has the steps for each host.

## Automate delivery with Actions

On macOS and Linux, choose **Photo → Manage Actions** to name a workflow and add commands in the order you want them to run. Choose a Develop preset, enter a keyword, choose an export preset and optional absolute output folder, or enter a regular collection. The move step adds the photos to the destination collection and removes them from the original collection when you started in a regular collection.

Select photos and choose **Photo → Run Action**, search for the Action by name in the command palette, or assign it a shortcut such as `secondary-alt-shift-9`. A sequence appears as one job in **Activity**. Each export uses the edits from the steps before it. When delivery succeeds, Laika saves the catalog changes together. One Undo reverses those catalog changes. Exported files stay in the output folder.

Use **After import** or **After export** in Manage Actions to run a saved workflow automatically. These apply to the new imports or to the photos whose exports finished. An export step inside an Action does not trigger another Action. Settings archives include Action definitions and shortcuts in the **App** group. Automatic triggers stay configured on the machine where you set them.

## Use plug-ins

On macOS and Linux, install a plug-in folder and approve its permissions under **Settings → Privacy → Plug-in uploads**. Select photos in Library and use **Run on Selection** in the plug-in’s settings row. Metadata plug-ins add fields in the Default Metadata view, and catalog scripts can set ratings and add keywords. Upload plug-ins also need the **Plug-in uploads** switch and obey **Work offline**. Use **Revoke Permission** to pause any installed plug-in. The [plug-in guide](plugins.md) has runnable examples and CLI commands.

## Run Laika from the command line

On macOS and Linux, Laika can export, import, and back up a catalog from a terminal or scheduled job. Use the executable inside the macOS app bundle or the installed `laika` command on Linux. Run `laika --help` for syntax. These commands run without opening a window.

```sh
laika catalog info --catalog /photos/Studio.laika
laika export --catalog /photos/Studio.laika --collection 'Nightly picks' --preset 'Web 2048' --output /photos/delivery
laika export --preset 'Full-size JPEG' --output /photos/delivery /incoming/portrait.dng
laika import --catalog /photos/Studio.laika /incoming/new-shoot
laika import --catalog /photos/Studio.laika --copy-to /photos/originals /incoming/new-shoot
laika backup --catalog /photos/Studio.laika
laika action list
laika action run 'Deliver photos' --catalog /photos/Studio.laika --collection 'Nightly picks'
```

Export evaluates a smart collection when the command runs. Use a name or the ID from `catalog info` if names repeat. Omit `--collection` to export the whole catalog. Exports of standalone files read Develop edits from embedded metadata and XMP sidecars. Built-in and saved export presets use their exact names. `--output` sets the final export folder. Post-export actions such as opening Finder are skipped. Rendered exports use the selected photo preset for stills and the video preset from Settings for clips. Use `--video-preset ID` to change the clip preset for a run. See [video presets](help/video.md#export-clips-and-photos). Use **Originals** to copy original files, including video.

`action run` uses the saved Action with the given name or ID. It runs over the whole catalog when you omit `--collection`. Use `--output` to direct the Action’s export steps to a different folder for that run.

Import adds media in place by default. `--copy-to` verifies and catalogs copies according to the catalog’s import settings. Backup uses the verified archive format and configured retention. To back up to a different location, use `backup --output EXISTING_DIR`.

With `--catalog` omitted, catalog commands use `LAIKA_CATALOG` when set, then the catalog selected in startup settings. Close the selected catalog in Laika before running an unattended job. The command fails if another Laika process holds its lock. Use absolute paths in a cron job and log stderr alongside the JSON result on stdout.

```cron
0 2 * * * /usr/local/bin/laika export --catalog /photos/Studio.laika --collection 'Nightly picks' --preset 'Web 2048' --output /photos/delivery >> /photos/laika-export.log 2>&1
```

```sh
laika settings list
laika settings get library.auto_advance
laika settings set library.auto_advance always
laika settings set import.skip_duplicates true --catalog /photos/Studio.laika
```

Use `settings list` to find IDs, scopes, and value types. Setting values accept JSON, or bare text for string settings. Pass `null` to clear an optional value. Use `--catalog` to set an override for a catalog-scoped setting. To see effective values for a catalog, pass its path to `settings get` or `settings list`.

| Exit status | Meaning |
| --- | --- |
| 0 | The command completed. Skipped duplicates and outputs skipped by the preset count as success. |
| 1 | The job failed, the catalog is busy, or some items failed. Successful items in a partial result remain available. |
| 2 | An argument or setting value was invalid. |

## Keyboard shortcuts

In Laika, choose **Help → Keyboard Shortcuts** to see the keys for your platform.

<!-- BEGIN GENERATED SHORTCUTS -->
| Menu | Command | macOS | Linux |
| --- | --- | --- | --- |
| Laika / File | Settings… | `⌘,` | `Ctrl+,` |
| Laika / File | Quit Laika | `⌘Q` | `Ctrl+Q` |
| File | Open Files… | `⌘O` | `Ctrl+O` |
| File | Catalogs… | `⇧⌘O` | `Ctrl+Shift+O` |
| File | Import Photos… | `⇧⌘I` | `Ctrl+Shift+I` |
| File | Import from Lightroom Catalog… | `⌥⌘I` | `Ctrl+Alt+I` |
| File | Start Import | `⌘Enter` | `Ctrl+Enter` |
| File | Cancel Import | `⌘.` | `Ctrl+.` |
| File | Export… | `⇧⌘E` | `Ctrl+Shift+E` |
| File | Save a Copy… | `⇧⌘S` | `Ctrl+Shift+S` |
| File | Print… | `⌘P` | `Ctrl+P` |
| File | Export with Previous Settings | `⌥⇧⌘E` | `Ctrl+Alt+Shift+E` |
| File | Edit in Another App… | `⌘E` | `Ctrl+E` |
| Edit | Undo | `⌘Z` | `Ctrl+Z` |
| Edit | Redo | `⇧⌘Z` | `Ctrl+Shift+Z` |
| Edit | Copy Photo to Clipboard | `⌘C` | `Ctrl+C` |
| Edit | Paste Photo from Clipboard | `⌘V` | `Ctrl+V` |
| Edit | Find Photos | `⌘F` | `Ctrl+F` |
| Edit | Select All Shown | `⌘A` | `Ctrl+A` |
| Edit | Keep Only the Active Photo Selected | `⌘D` | `Ctrl+D` |
| Edit | Extend Selection Left | `⇧←` | `Shift+←` |
| Edit | Extend Selection Right | `⇧→` | `Shift+→` |
| Edit | New Snapshot or Collection… | `⌘N` | `Ctrl+N` |
| Photo | Open Selected Photo or Finish Crop | `Enter` | `Enter` |
| Photo | Group into Stack | `⌘G` | `Ctrl+G` |
| Photo | Expand or Collapse Stack | `S` | `S` |
| Photo | Merge to HDR | `⌃⇧H` | `Ctrl+Shift+H` |
| Photo | Rotate Left | `⌘[` | `Ctrl+[` |
| Photo | Rotate Right | `⌘]` | `Ctrl+]` |
| Photo | Create Virtual Copy | `⌘'` | `Ctrl+'` |
| Photo | Save Metadata to Files | `⌘S` | `Ctrl+S` |
| Photo | Read Metadata from Files | `⌥⌘R` | `Ctrl+Alt+R` |
| Photo | Toggle Pick Flag | `P` | `P` |
| Photo | Clear Flag | `U` | `U` |
| Photo | Reject Photo or Swap Crop Aspect | `X` | `X` |
| Photo | Delete Rejected Photos… | `⌘Backspace` | `Ctrl+Backspace` |
| Photo → Rating | 0 Stars | `0` | `0` |
| Photo → Rating | 1 Star | `1` | `1` |
| Photo → Rating | 2 Stars | `2` | `2` |
| Photo → Rating | 3 Stars | `3` | `3` |
| Photo → Rating | 4 Stars | `4` | `4` |
| Photo → Rating | 5 Stars | `5` | `5` |
| Photo → Colour Label | Red | `6` | `6` |
| Photo → Colour Label | Yellow | `7` | `7` |
| Photo → Colour Label | Green | `8` | `8` |
| Photo → Colour Label | Blue | `9` | `9` |
| Develop | Develop | `D` | `D` |
| Develop | Before and After | `\` | `\` |
| Develop | Crop | `R` | `R` |
| Develop | Spot Removal | `Q` | `Q` |
| Develop | Visualize Spots | `/` | `/` |
| Develop | Cycle Crop Guides or Toggle Mask Overlay | `O` | `O` |
| Develop | White Balance Picker | `W` | `W` |
| Develop | Reference View | `⇧R` | `Shift+R` |
| Develop | Soft Proofing | `S` | `S` |
| Develop | Gamut Warning | `⇧S` | `Shift+S` |
| Develop | Masking | `⇧W` | `Shift+W` |
| Develop | Clipping Indicators | `J` | `J` |
| Develop | Targeted Tone Curve Adjustment | `⌥⇧⌘T` | `Ctrl+Alt+Shift+T` |
| Develop | New Develop Preset… | `⇧⌘N` | `Ctrl+Shift+N` |
| Develop → Settings | Auto Tone | `⌘U` | `Ctrl+U` |
| Develop → Settings | Auto White Balance | `⇧⌘U` | `Ctrl+Shift+U` |
| Develop → Settings | Reset Develop Settings | `⇧⌘R` | `Ctrl+Shift+R` |
| Develop → Settings | Copy Develop Settings… | `⇧⌘C` | `Ctrl+Shift+C` |
| Develop → Settings | Paste Develop Settings | `⇧⌘V` | `Ctrl+Shift+V` |
| Develop → Settings | Synchronize Develop Settings… | `⌥⇧⌘S` | `Ctrl+Alt+Shift+S` |
| Develop → Settings | Paste Settings from Previous Photo | `⌥⌘V` | `Ctrl+Alt+V` |
| Develop → Settings | Auto Sync | `⌥⇧⌘A` | `Ctrl+Alt+Shift+A` |
| Develop → Settings | Match Total Exposures | `⌥⇧⌘M` | `Ctrl+Alt+Shift+M` |
| Develop → Tone Curve Points | Move Tone Curve Point Left | `←` | `←` |
| Develop → Tone Curve Points | Move Tone Curve Point Right | `→` | `→` |
| Develop → Tone Curve Points | Move Tone Curve Point Up | `↑` | `↑` |
| Develop → Tone Curve Points | Move Tone Curve Point Down | `↓` | `↓` |
| Develop → Tone Curve Points | Fine-step Tone Curve Point Left | `⇧←` | `Shift+←` |
| Develop → Tone Curve Points | Fine-step Tone Curve Point Right | `⇧→` | `Shift+→` |
| Develop → Tone Curve Points | Fine-step Tone Curve Point Up | `⇧↑` | `Shift+↑` |
| Develop → Tone Curve Points | Fine-step Tone Curve Point Down | `⇧↓` | `Shift+↓` |
| Develop → Tone Curve Points | Delete Tone Curve Point | `Delete / Backspace` | `Delete / Backspace` |
| Library | Grid | `G` | `G` |
| Library | Gallery | `⇧G` | `Shift+G` |
| Library | Timeline | `T` | `T` |
| Library | Map | `M` | `M` |
| Library | Loupe | `E` | `E` |
| Library | Compare | `C` | `C` |
| Library | Survey | `N` | `N` |
| Library | Cull Mode | `⇧C` | `Shift+C` |
| Library | Choose Cull Keeper | `Enter` | `Enter` |
| Library | Toggle 100% Focus Inset | `F` | `F` |
| Library | Show or Hide Filters | `⌘L` | `Ctrl+L` |
| Library | Add to or Remove from Target Collection | `B` | `B` |
| Library | Remove from Current Collection | `Backspace` | `Backspace` |
| View | Album | `⌘3` | `Ctrl+3` |
| View | Zoom In or Out | `Z / Space` | `Z / Space` |
| View | Full-screen Photo Preview | `F` | `F` |
| View | Cycle Photo Information | `I` | `I` |
| View | Cycle Lights | `L` | `L` |
| View | Larger Thumbnails | `=` | `=` |
| View | Smaller Thumbnails | `-` | `-` |
| View | Exit Current View or Cancel Tool | `Esc` | `Esc` |
| View | Show or Hide Both Side Panels | `Tab` | `Tab` |
| View | Show or Hide All Workspace Panels | `⇧Tab` | `Shift+Tab` |
| View | Show or Hide Top Bar | `F5` | `F5` |
| View | Show or Hide Filmstrip | `F6` | `F6` |
| View | Show or Hide Left Panel | `F7` | `F7` |
| View | Show or Hide Right Panel | `F8` | `F8` |
| View → Photo Navigation | Previous Photo | `←` | `←` |
| View → Photo Navigation | Next Photo | `→` | `→` |
| View → Photo Navigation | Photo Above or Make Compare Select | `↑` | `↑` |
| View → Photo Navigation | Photo Below or Swap Compare | `↓` | `↓` |
| View → Photo Navigation | Newest Timeline Photos | `Home` | `Home` |
| View → Photo Navigation | Oldest Timeline Photos | `End` | `End` |
| View → Photo Navigation | Newer Timeline Month | `Page Up` | `Page Up` |
| View → Photo Navigation | Older Timeline Month | `Page Down` | `Page Down` |
| View → Photo Navigation | Newer Timeline Year | `⌘↑` | `Ctrl+↑` |
| View → Photo Navigation | Older Timeline Year | `⌘↓` | `Ctrl+↓` |
| View → Photo Navigation | Switch Compare Panes | `⇧Space` | `Shift+Space` |
| View → Photo Navigation | Remove Active Photo from Survey | `/` | `/` |
| View → Album Actions | Focus Next Album Control | `⌃Tab` | `Ctrl+Tab` |
| View → Album Actions | Focus Previous Album Control | `⌃⇧Tab` | `Ctrl+Shift+Tab` |
| View → Album Actions | Place on Album Page | `⇧Enter` | `Shift+Enter` |
| View → Album Actions | Move Earlier on Album Page | `⌥⇧←` | `Alt+Shift+←` |
| View → Album Actions | Move Later on Album Page | `⌥⇧→` | `Alt+Shift+→` |
| View → Album Actions | Decrease Album Span Width | `⌥←` | `Alt+←` |
| View → Album Actions | Increase Album Span Width | `⌥→` | `Alt+→` |
| View → Album Actions | Decrease Album Span Height | `⌥↑` | `Alt+↑` |
| View → Album Actions | Increase Album Span Height | `⌥↓` | `Alt+↓` |
| View → Album Actions | Take Off Album Page | `Delete / Backspace` | `Delete / Backspace` |
| View → Album Actions | Export Album… | `⇧⌘Enter` | `Ctrl+Shift+Enter` |
| Window | Slideshow… | `⇧⌘P` | `Ctrl+Shift+P` |
| Window | Toggle Full-screen Window | `⌃⌘F` | `F11` |
| Window | Focus the Menu Bar | — | `F10` |
| Help | Command Palette… | `⌘K` | `Ctrl+K` |
| Help | Keyboard Shortcuts | `?` | `?` |
| Help | Check for Updates… | `⌥⌘U` | `Ctrl+Alt+U` |
| Help | Update Settings… | `⌥⇧⌘U` | `Ctrl+Alt+Shift+U` |
| Help | Save Diagnostics… | `⌥⇧⌘D` | `Ctrl+Alt+Shift+D` |
<!-- END GENERATED SHORTCUTS -->
