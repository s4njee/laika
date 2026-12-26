# Settings reference

<!-- Generated from the settings registry. Run laika --write-settings-guide to update. -->

Open Settings with ⌘, on macOS or Ctrl+, on Linux. Search for a setting by name or select a section. The command palette can change switches and choices. Use This Catalog for values that apply only to the open catalog.

Defaults below are the saved defaults before any catalog override or environment override. Unset values follow the setting’s documented fallback. Platform names describe where each setting is supported by the registry.

## General

Set startup behaviour, the app’s language and region, and catalog backup defaults. Use Export Settings or Import Settings to move settings and presets between machines.

### Catalog at launch

Choose which catalog Laika opens on its next launch.

Default · {"mode":"last_used"} | App | At next launch | macOS, Linux, Windows | general.launch_catalog

### Always open Grid

Start in Library Grid instead of restoring the last workspace view.

Default · Off | App | At next launch | macOS, Linux | general.launch_grid

### Open the second window at launch

Open a photo window when another display is connected.

Default · Off | App | At next launch | macOS, Linux | general.open_second_window

### Default second window view

Choose the view for catalogs that have no saved second window view.

Default · loupe | App | Live | macOS, Linux | general.second_window_mode

### Show Welcome

Choose when Laika presents the Welcome screen.

Default · empty | App | At next launch | macOS, Linux | general.welcome

### Reopen the last Develop photo

Restore the selected photo when Laika returns to Develop at launch.

Default · On | App | At next launch | macOS, Linux | general.reopen_develop

### Language

Choose the language used in Laika’s interface.

Default · system | App | Live | macOS, Linux | general.language

### Date order

Order of the day, month and year in Timeline, metadata and export filenames.

Default · system | App | Live | macOS, Linux | general.date_order

### Time format

Display capture times using a 12-hour or 24-hour clock.

Default · system | App | Live | macOS, Linux | general.time_format

### First day of the week

Choose the first column of the Timeline calendar.

Default · system | App | Live | macOS, Linux | general.week_start

### Distance units

Choose the units shown on the Map scale.

Default · system | App | Live | macOS, Linux | general.distance_units

### Altitude units

Choose the units shown for GPS altitude.

Default · system | App | Live | macOS, Linux | general.altitude_units

### Back up catalog

Scheduled backups run when Laika quits.

Default · Unset | App default or catalog override | Live | macOS, Linux, Windows | general.backup_schedule

### Backup folder

Choose where Laika saves catalog backups.

Default · Unset | App default or catalog override | Live | macOS, Linux, Windows | general.backup_folder

### Backups to keep

Set how many backups to keep when using count-based retention.

Default · 10 | App default or catalog override | Live | macOS, Linux, Windows | general.backups_to_keep

### Backup retention

Keep backups by count or by age in the current backup folder.

Default · count | App default or catalog override | Live | macOS, Linux | general.backup_retention

### Days to keep backups

Set how long backups are kept when using age-based retention.

Default · 30 | App default or catalog override | Live | macOS, Linux | general.backup_keep_days

## Files

Choose external editors and how Laika hands them finished photos or originals. Set the offline map archive here.

### Default external editor

Choose the app offered first when you use Edit In.

Default · Unset | App | Live | macOS, Linux, Windows | files.external_editor

### External editors

Save additional applications or commands in the Edit In list.

Default · Empty list | App | Live | macOS, Linux | files.external_editors

### External editor handoff

Remember how Edit In prepares and opens photos.

Default · Unset | App | Live | macOS, Linux | files.external_editor_options

### Edit In presets

Save a separate file format and shortcut for each editor.

Default · Empty list | App | Live | macOS, Linux | files.editor_presets

### FFmpeg location

Use the system FFmpeg or choose a local executable for video tools.

Default · Unset | App | Live | macOS, Linux | files.ffmpeg

### Offline map archive

Choose a local tile archive for navigating the map offline.

Default · Unset | App | Live | macOS, Linux | files.map_archive

## Appearance

Set the interface theme, accessibility options, and which information appears in photo cells and Loupe.

### Theme

Choose the light, dark, editing, or system appearance.

Default · system | App | Live | macOS, Linux | appearance.theme

### UI scale

Resize interface text, spacing and controls.

Default · 100 | App | Live | macOS, Linux | appearance.ui_scale

### Text size

Adjust text size independently of the interface scale.

Default · 100 | App | Live | macOS, Linux | appearance.text_scale

### Interface density

Choose compact controls or the regular spacing and control sizes.

Default · compact | App | Live | macOS, Linux | appearance.density

### Accent colour

Set the colour used for active controls and focus.

Default · neutral | App | Live | macOS, Linux | appearance.accent

### Reduce motion

Follow the desktop preference or set whether controls animate.

Default · system | App | Live | macOS, Linux | appearance.reduce_motion

### Increase contrast

Follow the desktop preference or choose higher contrast.

Default · system | App | Live | macOS, Linux | appearance.increase_contrast

### Library Loupe surround

Set the background around the Library Loupe photo.

Default · dark | App | Live | macOS, Linux | appearance.loupe_surround

### Develop surround

Set the background around the photo in Develop.

Default · dark | App | Live | macOS, Linux | appearance.develop_surround

### Soft proofing surround

Set the background around the proofed photo, or use the simulated paper.

Default · paper | App | Live | macOS, Linux | appearance.proof_surround

### Grid cell layout

Show compact thumbnails or a larger view of the whole photo.

Default · compact | App | Live | macOS, Linux | appearance.grid_cells

### Grid file name

Show the file name under each Grid photo.

Default · On | App | Live | macOS, Linux | appearance.grid_name

### Grid ratings

Show star ratings in Grid.

Default · On | App | Live | macOS, Linux | appearance.grid_rating

### Grid colour labels

Show colour-label dots in Grid.

Default · On | App | Live | macOS, Linux | appearance.grid_label

### Grid flags

Show Pick and Reject badges in Grid.

Default · On | App | Live | macOS, Linux | appearance.grid_flag

### Grid dimensions

Show pixel dimensions under Grid photos.

Default · Off | App | Live | macOS, Linux | appearance.grid_dimensions

### Grid stack counts

Show the number of photos in a stack on its cover.

Default · On | App | Live | macOS, Linux | appearance.grid_stack

### Grid edited badges

Mark photos with adjustments in Grid.

Default · Off | App | Live | macOS, Linux | appearance.grid_edited

### Grid keyword badges

Mark photos with keywords in Grid.

Default · Off | App | Live | macOS, Linux | appearance.grid_keywords

### Grid file status badges

Show missing files, virtual copies, video durations and metadata status in Grid.

Default · On | App | Live | macOS, Linux | appearance.grid_status

### Tint Grid cells by label

Tint each cell using its photo’s colour label.

Default · Off | App | Live | macOS, Linux | appearance.grid_tint

### Filmstrip ratings

Show star ratings in the Filmstrip.

Default · On | App | Live | macOS, Linux | appearance.filmstrip_rating

### Filmstrip badges

Show flags, colour labels, virtual copies and edited markers in the Filmstrip.

Default · On | App | Live | macOS, Linux | appearance.filmstrip_badges

### Filmstrip stack counts

Show the number of photos in each stack in the Filmstrip.

Default · On | App | Live | macOS, Linux | appearance.filmstrip_stack

### Loupe information one

Choose the lines shown on this Loupe overlay.

Default · ["file_name","captured","dimensions"] | App | Live | macOS, Linux | appearance.info_one

### Loupe information two

Choose the lines shown on this Loupe overlay.

Default · ["file_name","exposure","none"] | App | Live | macOS, Linux | appearance.info_two

## Library

Choose what happens as you review photos, navigate the catalog, and remove rejected entries.

### Auto-advance

Advance after flagging, rating or labelling a single photo.

Default · caps_lock | App | Live | macOS, Linux | library.auto_advance

### Clear rating when pressed again

Press the same number key again to clear the current rating.

Default · Off | App | Live | macOS, Linux | library.repeat_rating_clears

### Return opens

Choose where Return opens the selected Library photo.

Default · loupe | App | Live | macOS, Linux | library.return_opens

### Double-click opens

Choose where a double-click opens a Library thumbnail.

Default · loupe | App | Live | macOS, Linux | library.double_click_opens

### Apply Loupe actions to the selection

Apply flags, ratings and other photo actions to all selected photos in Loupe.

Default · Off | App | Live | macOS, Linux | library.loupe_batch

### Default sort order

Choose the sort order for new catalogs.

Default · capture | App | Live | macOS, Linux | library.default_sort

### Default Grid thumbnail size

Choose how many columns the Grid starts with in new catalogs. Fewer columns give larger thumbnails.

Default · 6 | App | Live | macOS, Linux | library.default_columns

### Default Library view

Choose the Library view for new catalogs.

Default · grid | App | Live | macOS, Linux | library.default_library_view

### Build similarity index

Choose whether to index photos on import, when you use Find Similar, or never.

Default · on-demand | App default or catalog override | Live | macOS, Linux | library.similarity_index

### Collapse imported stacks

Start automatically paired RAW and JPEG stacks collapsed.

Default · On | App default or catalog override | Live | macOS, Linux | library.collapse_import_stacks

### Rate and flag the whole stack

Apply ratings and flags to every member of a targeted stack, including hidden photos.

Default · Off | App default or catalog override | Live | macOS, Linux | library.rate_flag_stack

### Timeline day boundary

Group photos into camera-local days beginning at midnight or 4:00 a.m.

Default · midnight | App default or catalog override | Live | macOS, Linux | library.timeline_day_boundary

### Delete rejected confirmation

Choose when Delete Rejected Photos asks before removing photos.

Default · always | App | Live | macOS, Linux | library.delete_confirmation

### Delete confirmation threshold

At or below this count, photos are removed from the catalog and can be restored with Undo.

Default · 1 | App | Live | macOS, Linux | library.delete_threshold

### Color label names

Choose a label set or name the five colors used in this catalog.

Default · ["Red","Yellow","Green","Blue","Purple"] | App default or catalog override | Live | macOS, Linux | files.label_names

## Develop

Set editing defaults, interaction behaviour, clipping indicators, and comparison layout.

### Annotation font

Pick the starting font for new text annotations.

Default · IBM Plex Sans | App default or catalog override | Live | macOS, Linux | develop.annotation_font

### Annotation text size

Set the starting text size as a percentage of the photo’s shortest edge.

Default · 6 | App default or catalog override | Live | macOS, Linux | develop.annotation_size

### Annotation colour

Set the starting colour for text and shapes using a hex RGB or RGBA value.

Default · #FFFFFF | App default or catalog override | Live | macOS, Linux | develop.annotation_colour

### Annotation font list

Offer bundled IBM Plex fonts, installed system fonts, or both.

Default · both | App default or catalog override | Live | macOS, Linux | develop.annotation_fonts

### Default settings

Choose a starting point and optional camera and ISO rules.

Default · {"global":{"profile":"color","lens":false,"sharpening":0.0,"luminance":0.0,"color":0.0,"preset":null},"cameras":[]} | App default or catalog override | Live | macOS, Linux | develop.develop_defaults

### Auto Tone on import

Analyze each new photo and apply Auto Tone when it has no edits from its file.

Default · Off | App default or catalog override | Live | macOS, Linux | develop.auto_tone_import

### Correct matched lenses on import

Turn on profile corrections when Lensfun recognizes the lens.

Default · Off | App default or catalog override | Live | macOS, Linux | develop.match_import_lens

### Remove fill method

Choose how new Remove strokes use nearby pixels. Blend patch matches the surrounding colour. Copy patch keeps the donor colours.

Default · blend | App | Live | macOS, Linux | develop.remove_fill

### Show Remove source overlay

Outline the sampled area of the selected Remove stroke in Develop.

Default · Off | App | Live | macOS, Linux | develop.remove_source_overlay

### Scroll wheel adjusts sliders

Use the wheel over a Develop adjustment to change its value.

Default · Off | App | Live | macOS, Linux | develop.slider_wheel

### Fine-drag modifier

Choose the modifier for smaller changes while dragging a Develop slider.

Default · shift | App | Live | macOS, Linux | develop.slider_fine

### Double-click resets sliders

Double-click a slider or its label to restore the parameter’s starting value.

Default · On | App | Live | macOS, Linux | develop.slider_double_reset

### Develop click zoom

Choose the level to zoom to when clicking the photo at Fit.

Default · last | App | Live | macOS, Linux | develop.click_zoom

### Develop Space zoom

Choose the level to zoom to when pressing Space or the zoom shortcut.

Default · last | App | Live | macOS, Linux | develop.space_zoom

### Shadow clipping colour

Choose the colour that marks fully clipped shadows.

Default · blue | App | Live | macOS, Linux | develop.shadow_clip_color

### Highlight clipping colour

Choose the colour that marks clipped highlights.

Default · red | App | Live | macOS, Linux | develop.highlight_clip_color

### Focus peaking colour

Choose the colour that marks sharp detail in Loupe, Compare and Develop.

Default · yellow | App | Live | macOS, Linux | develop.peaking_color

### Focus peaking threshold

Raise the threshold to mark only stronger fine detail.

Default · 35 | App | Live | macOS, Linux | develop.peaking_threshold

### Zebra level

Mark areas at or above this display luma level.

Default · 95 | App | Live | macOS, Linux | develop.zebra_level

### Default scope

Choose which scope Develop shows at startup.

Default · histogram | App | Live | macOS, Linux | develop.default_scope

### Default mask overlay colour

Choose the starting colour for the masking overlay.

Default · red | App | Live | macOS, Linux | develop.mask_color

### Default mask overlay opacity

Choose the initial opacity of the masking overlay.

Default · 50 | App | Live | macOS, Linux | develop.mask_opacity

### Default crop guide

Choose the guide displayed when opening the Crop tool.

Default · thirds | App | Live | macOS, Linux | develop.crop_guide

### Default Before and After layout

Choose how the two images are arranged before a catalog sets its own layout.

Default · split-left-right | App | Live | macOS, Linux | develop.comparison_mode

### Develop history steps

Keep this many recent steps per photo from its next edit. Use zero for unlimited history.

Default · 0 | App default or catalog override | Live | macOS, Linux | develop.history_limit

### Enhance output folder

Choose where new Enhance TIFFs are saved. By default, use the original photo’s folder or Pictures for Apple Photos.

Default · Unset | App | Live | macOS, Linux | develop.enhance_folder

### Stack Enhance results with originals

Add new Enhance TIFFs to the original photos’ stacks.

Default · On | App | Live | macOS, Linux | develop.enhance_stack

### Align HDR brackets

Match the photos in a bracket before merging. Turn off alignment for a bracket shot from a fixed camera.

Default · On | App | Live | macOS, Linux | develop.merge_align

### HDR deghost amount

Favor the reference exposure where a subject moves. Use zero to blend all exposures.

Default · 35 | App | Live | macOS, Linux | develop.merge_deghost

### Panorama projection

Choose the projection used for new panoramas.

Default · perspective | App | Live | macOS, Linux | develop.merge_projection

### Panorama boundary warp

Stretch the panorama toward a rectangular boundary.

Default · 0 | App | Live | macOS, Linux | develop.merge_boundary_warp

### Fill panorama edges

Use surrounding colours to fill uncovered areas at the panorama’s edges.

Default · Off | App | Live | macOS, Linux | develop.merge_fill_edges

### Auto Tone after merge

Apply Auto Tone to the new DNG’s Develop settings.

Default · Off | App | Live | macOS, Linux | develop.merge_auto_tone

### Stack merges with sources

Put the new DNG and its sources in the same stack.

Default · On | App | Live | macOS, Linux | develop.merge_stack

## Performance

Choose rendering and cache limits for this machine. Storage shows how much disk space the stores currently use.

### Thumbnail disk cache

Set how much disk space Laika may use for cached thumbnails.

Default · 3072 | App | Live | macOS, Linux | performance.thumbnail_cache_mb

### Map tile disk cache

Limit disk space for downloaded map tiles independently of local archives.

Default · 256 | App | Live | macOS, Linux | performance.map_cache_mb

### Thumbnails in memory

Limit the decoded thumbnails kept for fast browsing.

Default · 400 | App | Live | macOS, Linux, Windows, Browser | performance.memory_thumbnails

### GPU acceleration

Use a graphics adapter to accelerate supported Develop operations.

Default · On | App | Live | macOS, Linux | performance.gpu

### Smart preview storage limit

Limit new smart preview builds. Zero means unlimited.

Default · 0 | App default or catalog override | Live | macOS, Linux | performance.smart_preview_limit_mb

### Video proxy storage limit

Set a storage budget for generated video proxies. Zero means unlimited.

Default · 4096 | App | Live | macOS, Linux | performance.video_proxy_limit_mb

### Local model storage limit

Set a budget for installed models. Zero means unlimited.

Default · 8192 | App | Live | macOS, Linux | performance.model_limit_mb

### Log storage limit

Set the combined size of the active log and its rotated copy.

Default · 8 | App | Live | macOS, Linux | performance.log_limit_mb

### Catalog backup storage limit

Prune older backups within this limit. Zero means unlimited.

Default · 0 | App default or catalog override | Live | macOS, Linux | performance.backup_limit_mb

### Standard preview long edge

Set the long edge in pixels. Zero uses the display resolution.

Default · 0 | App | Live | macOS, Linux | performance.preview_pixels

### CPU cores to leave free

Set how many logical cores to reserve for other work. Zero uses automatic sizing.

Default · 0 | App | Live | macOS, Linux | performance.worker_cores_free

### Pause background work on battery

Pause thumbnail generation, automatic smart previews, and cache maintenance on battery power.

Default · Off | App | Live | macOS, Linux | performance.pause_on_battery

### Discard unused smart previews after

Discard old previews when their originals are accessible. Zero keeps previews until removed.

Default · 0 | App default or catalog override | Live | macOS, Linux | performance.smart_preview_expire_days

### Develop graphics adapter

Choose a graphics adapter for Develop at the next launch.

Default · Unset | App | At next launch | macOS, Linux | performance.gpu_adapter

## Storage

Inspect disk use by store. Reveal or move a managed folder, purge its files, or use Set Limit to open the relevant limit in Performance or This Catalog.

## Import

Choose the starting values for the import sheet. Catalog overrides can keep separate destinations and import behaviour. Add watched folders and choose their presets and subfolder rules for the current catalog.

### Destination for Copy and Move

Choose a default destination folder for copied and moved imports.

Default · Unset | App default or catalog override | Live | macOS, Linux, Windows | import.destination

### Filename template

Choose the template used to name copied files.

Default · Unset | App default or catalog override | Live | macOS, Linux, Windows | import.naming

### Suspected duplicates

Choose whether Laika skips suspected duplicates during import.

Default · Unset | App default or catalog override | Live | macOS, Linux, Windows | import.skip_duplicates

### Import mode

Choose Add, Copy, or Move when opening the Import dialog.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.mode

### Dated folder pattern

Use date tokens and slashes for nested folders. An empty pattern copies directly into the destination.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.date_pattern

### Develop preset on import

Apply a saved Develop preset to new photos.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.develop_preset

### Metadata preset on import

Apply a saved metadata preset to new photos.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.metadata_preset

### Watched folders

Add new files in place using this catalog’s folder presets. Review moved and missing originals before changing their catalog entries.

Default · {"paused":false,"folders":[]} | App default or catalog override | Live | macOS, Linux | import.watched_folders

### Keywords on import

Apply these comma-separated keywords to new photos.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.keywords

### Build smart previews on import

Build smart previews for newly imported photos.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.smart_previews

### Stack RAW and JPEG on import

Group new RAW and JPEG files that share an original filename.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.pair_raw_jpeg

### RAW and JPEG stack cover

Choose which file represents a new RAW and JPEG stack.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.jpeg_on_top

### Ignore filename patterns

Enter comma-separated filename patterns. Use * for multiple characters and ? for one.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.ignore_patterns

### Minimum file size (KiB)

Skip media smaller than this size. Zero includes every file size.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.minimum_kb

### Ignore hidden folders

Skip hidden folders when scanning a source.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.hide_folders

### Include video on import

Show supported video files when scanning an import source.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.include_video

### Open Import when a card is detected

Open the Import dialog already scanning a newly connected camera card.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.open_card

### Eject card after import

Unmount the card after a successful Copy or Move.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.eject_card

### Make a second copy on import

Save an additional copy on another volume during Copy or Move.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.second_copy

### Second copy destination

Choose an existing folder on a separate volume.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.second_folder

### Verify imported copies

Compare checksums for copied files. Move always verifies before removing originals.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.verify_copies

## Export

Choose the starting values for photo exports and how Laika hands off an exported file.

### Video export preset

Choose the default size and codec for rendered clips.

Default · full-h264 | App | Live | macOS, Linux | export.video_preset

### Export preset

Start the Export dialog with this preset.

Default · Unset | App default or catalog override | Live | macOS, Linux | export.preset

### Export folder

Use this folder as the starting export destination.

Default · Unset | App default or catalog override | Live | macOS, Linux | export.folder

### After exporting

Set what happens after the files have been written.

Default · Unset | App default or catalog override | Live | macOS, Linux | export.after

### After-export application

Choose the application that opens the exported files.

Default · Unset | App default or catalog override | Live | macOS, Linux | export.application

### Default watermark

Use the preset’s watermark, turn it off, or apply default text or an image.

Default · Unset | App default or catalog override | Live | macOS, Linux | export.watermark

### Watermark text

Use this text when the default watermark is set to Text.

Default · Unset | App default or catalog override | Live | macOS, Linux | export.watermark_text

### Watermark image

Use this image when the default watermark is set to Image.

Default · Unset | App default or catalog override | Live | macOS, Linux | export.watermark_image

### Save a Copy preset

Choose the rendering preset for Save a Copy.

Default · Unset | App default or catalog override | Live | macOS, Linux | export.save_copy_preset

### Save a Copy format

Use this image format or follow the Save a Copy preset.

Default · Unset | App default or catalog override | Live | macOS, Linux | export.save_copy_format

### Save a Copy quality

Set the quality for JPEG, WebP and AVIF copies or follow the preset.

Default · Unset | App default or catalog override | Live | macOS, Linux | export.save_copy_quality

### Save a Copy folder

Start in this folder or beside the original photo when a folder is unset.

Default · Unset | App default or catalog override | Live | macOS, Linux | export.save_copy_folder

### Clipboard and drag preset

Choose the export preset that sets the size, format and colour space for copied photos and rendered drags.

Default · Unset | App default or catalog override | Live | macOS, Linux | export.clipboard_preset

### Drag photo as

Choose what a plain drag from the grid hands to another application.

Default · rendition | App default or catalog override | Live | macOS, Linux | export.drag_photo

### Drag photo with Option / Alt as

Choose what a drag from the grid hands to another application while Option or Alt is held.

Default · original | App default or catalog override | Live | macOS, Linux | export.drag_photo_alt

### Album encoding preset

Start new albums with this encoding preset.

Default · Unset | App default or catalog override | Live | macOS, Linux | export.album_preset

### Default print paper

Start new print layouts with this paper size.

Default · letter | App default or catalog override | Live | macOS, Linux, Windows | print.paper

### Default print margin (mm)

Leave this much space on each edge of a new print layout.

Default · 12 | App default or catalog override | Live | macOS, Linux, Windows | print.margin_mm

### Default print sharpening

Set sharpening for matte or glossy paper.

Default · none | App default or catalog override | Live | macOS, Linux, Windows | print.sharpen

## Metadata

Choose how Laika writes XMP and manages keywords, capture time, and metadata in exported copies.

### Write XMP

Write after catalog changes or use Save Metadata to Files.

Default · Unset | App default or catalog override | Live | macOS, Linux | files.auto_write_xmp

### Write Develop settings

Include Develop settings when saving XMP.

Default · On | App default or catalog override | Live | macOS, Linux | metadata.xmp_develop

### Write ratings and colour labels

Include star ratings and colour labels when saving XMP.

Default · On | App default or catalog override | Live | macOS, Linux | metadata.xmp_ratings

### Write keywords

Include keywords when saving XMP.

Default · On | App default or catalog override | Live | macOS, Linux | metadata.xmp_keywords

### Write location

Include GPS corrections and IPTC place names when saving metadata.

Default · On | App default or catalog override | Live | macOS, Linux | metadata.xmp_location

### JPEG XMP storage

Choose embedded metadata or a sidecar for JPEG files.

Default · automatic | App default or catalog override | Live | macOS, Linux | metadata.xmp_jpeg

### TIFF XMP storage

Choose embedded metadata or a sidecar for TIFF files.

Default · automatic | App default or catalog override | Live | macOS, Linux | metadata.xmp_tiff

### PNG XMP storage

Choose embedded metadata or a sidecar for PNG files.

Default · automatic | App default or catalog override | Live | macOS, Linux | metadata.xmp_png

### DNG XMP storage

Choose embedded metadata or a sidecar for DNG files.

Default · automatic | App default or catalog override | Live | macOS, Linux | metadata.xmp_dng

### Embed capture-time corrections

Write corrected capture time inside JPEG, TIFF, PNG and DNG originals. Proprietary RAW uses a sidecar.

Default · Off | App default or catalog override | Live | macOS, Linux | metadata.xmp_embed_capture

### Read external metadata changes

Read file-only changes automatically or ask before reading them.

Default · Off | App default or catalog override | Live | macOS, Linux | metadata.xmp_read_auto

### Keyword hierarchy separator

Choose how the portable keyword list renders paths. Lightroom paths retain their standard separator.

Default · leaf | App default or catalog override | Live | macOS, Linux | metadata.xmp_keyword_style

### Include parent keywords

Write ancestor keywords alongside their children in XMP and photo exports.

Default · Off | App default or catalog override | Live | macOS, Linux | metadata.xmp_parent_keywords

### Export keyword synonyms

Include keyword synonyms in XMP and photo exports.

Default · Off | App default or catalog override | Live | macOS, Linux | metadata.xmp_synonyms

### Default creator on import

Fill a missing creator during import.

Default · Unset | App default or catalog override | Live | macOS, Linux | metadata.import_creator

### Default copyright on import

Fill a missing copyright notice during import.

Default · Unset | App default or catalog override | Live | macOS, Linux | metadata.import_copyright

### Export location default

Strip location from every export, or keep it outside private places.

Default · Unset | App default or catalog override | Live | macOS, Linux | metadata.export_strip_location

### Suggested place names

Save suggested IPTC place names when importing or placing photos that have no place name.

Default · Off | App default or catalog override | Live | macOS, Linux | files.accept_place_names

## Display

Choose display colour management, monitor overrides, and soft-proof settings.

### Display profile

Use this default on displays without a specific profile choice.

Default · {"mode":"system"} | App | Live | macOS, Linux | display.profile

### Connected displays

Choose a profile and HDR preference for each monitor.

Default · Empty object | App | Live | macOS, Linux | display.display_overrides

### Default proof profile

Choose the output ICC profile used when starting a soft proof.

Default · Unset | App default or catalog override | Live | macOS, Linux | display.proof_default_profile

### Default rendering intent

Choose how a new soft proof maps out-of-gamut colours.

Default · perceptual | App default or catalog override | Live | macOS, Linux | display.proof_default_intent

### Default black-point compensation

Map source black to the output’s black point for new soft proofs.

Default · On | App default or catalog override | Live | macOS, Linux | display.proof_default_bpc

### Gamut warning colour

Choose the colour used to mark pixels outside the proof gamut.

Default · red | App | Live | macOS, Linux | display.gamut_warning_color

### Default export colour space

Override the starting export colour space. Use the export preset to inherit its setting.

Default · Unset | App default or catalog override | Live | macOS, Linux | display.export_color_space

### Default Edit In colour space

Set the starting colour space for one-off edits and new editor presets.

Default · Unset | App | Live | macOS, Linux | display.editor_color_space

## Privacy

Choose which features may use the network. Work offline pauses those requests. Preview Diagnostics reviews the local files before they are saved.

### Work offline

Pause all of Laika’s network features without changing their individual permissions.

Default · Off | App | Live | macOS, Linux | privacy.work_offline

### Automatic update checks

Allow Laika to check GitHub for releases at most once a day.

Default · Off | App | Live | macOS, Linux | privacy.automatic_updates

### Update channel

Choose which releases Laika checks for.

Default · Stable, or Nightly in a nightly build | App | Live | macOS, Linux | updates.channel

### When an update is available

Notify, or download a compatible package during automatic checks and offer to install it. After Check Now, choose Download in Release Notes.

Default · notify | App | Live | macOS, Linux | updates.delivery

### Online map tiles

Allow Laika to request map tiles from the selected provider.

Default · Off | App | Live | macOS, Linux | privacy.map_online

### Map tile source

Choose the HTTPS address Laika uses for online map tiles.

Default · Unset | App | Live | macOS, Linux | privacy.map_tile_url

### Map tile attribution

Set the provider credit that appears on the map.

Default · Unset | App | Live | macOS, Linux | privacy.map_attribution

### Model downloads

Allow downloads of local inference models after approving their source and size.

Default · Off | App | Live | macOS, Linux | privacy.model_downloads

### Publish destinations

Allow publishing to individually approved network destinations.

Default · Off | App | Live | macOS, Linux | privacy.publish_network

### Plug-in uploads

Manage installed plug-ins and allow uploads to individually approved endpoints.

Default · Off | App | Live | macOS, Linux | privacy.plugin_network

## Models

Review the size and licence of each local inference model, or delete its download. Removing a model pauses new analysis. The Models section manages downloads. Storage shows the similarity index for the open catalog.

## Advanced

Set diagnostic logging and the Lensfun location. This section identifies active environment overrides and lists experimental features that you can opt into.

### Log level

Choose which general messages are written to the local application log.

Default · info | App | Live | macOS, Linux | advanced.log_level

### Frame timing

Record Develop preview and render timings in a local file.

Default · Off | App | Live | macOS, Linux | advanced.frame_timing

### Tile tracing

Record Develop tile render and queue times in the local log.

Default · Off | App | Live | macOS, Linux | advanced.tile_tracing

### Lensfun data location

Choose a directory containing Lensfun XML profiles, or use the bundled data.

Default · Unset | App | At next launch | macOS, Linux | advanced.lensfun_folder

## Keyboard

Choose a shortcut set, then search by command or key. Editing a built-in set creates a named copy. Export Set and Import Set transfer bindings between machines.

## This Catalog

Set overrides for the open catalog. Each row shows the effective value and its source. Use app default removes the override. Settings marked App default or catalog override in this reference are available here.

### People indexing

Find faces on this device. Turning this off deletes faces, names, and suggestions from this catalog.

Default · Off | This catalog | Live | macOS, Linux | people.enabled

### Scan people on import

Scan new photos on import when People is on and its models are installed. Scan from the People view when this is off.

Default · Off | This catalog | Live | macOS, Linux | people.scan_import

### Write people names to XMP

When you confirm a name, export it as a keyword under People using this catalog’s XMP options.

Default · Off | This catalog | Live | macOS, Linux | people.write_xmp

## Internal state

These entries describe stored application state. Their values are recorded by Laika.

### Last opened catalog

Remember the last successfully opened catalog.

Default · Unset | App | At next launch | macOS, Linux, Windows | session.catalog

### Recent catalogs

Remember recently opened catalogs for the Catalogs list.

Default · Empty list | App | Live | macOS, Linux, Windows | session.recent_catalogs

### Settings window layout

Remember the window size and last Settings section.

Default · {"width":845,"height":650,"section":"general"} | App | Live | macOS, Linux | session.settings_window

### Use soft-proof defaults for print

Use the default proof profile and intent for a new print layout.

Default · On | App default or catalog override | Live | macOS, Linux, Windows | print.inherit_proof

### Default printer profile

Use this ICC profile for a new print layout.

Default · Unset | App default or catalog override | Live | macOS, Linux, Windows | print.profile

### Default print rendering intent

Choose how a print maps colours to the printer.

Default · perceptual | App default or catalog override | Live | macOS, Linux, Windows | print.intent

### Slideshow duration

Show each slide for this many seconds.

Default · 4 | App | Live | macOS, Linux, Windows | slideshow.duration

### Slideshow transition

Cut or fade between slides.

Default · fade | App | Live | macOS, Linux, Windows | slideshow.transition

### Slideshow background

Choose the colour around the photo.

Default · black | App | Live | macOS, Linux, Windows | slideshow.background

### Slideshow caption

Choose the catalog field shown under each photo.

Default · none | App | Live | macOS, Linux, Windows | slideshow.caption

### Slideshow loop

Return to the first slide after the last one.

Default · Off | App | Live | macOS, Linux, Windows | slideshow.loop

### Approved map tile provider

Remember which map provider you approved for online tiles.

Default · Unset | App | Live | macOS, Linux | privacy.map_consented_source

### Thumbnail cache location

Store cached thumbnails in this folder.

Default · Unset | App | Live | macOS, Linux | performance.thumbnail_folder

### Map tile cache location

Store downloaded map tiles in this folder.

Default · Unset | App | Live | macOS, Linux | performance.map_cache_folder

### Smart preview location

Store this catalog’s smart previews in this folder.

Default · Unset | App default or catalog override | Live | macOS, Linux | performance.smart_preview_folder

### Video proxy location

Store locally generated video proxies in this folder.

Default · Unset | App | Live | macOS, Linux | performance.video_proxy_folder

### Local model location

Store downloaded inference models in this folder.

Default · Unset | App | Live | macOS, Linux | performance.model_folder

### Log location

Store Laika’s session logs in this folder.

Default · Unset | App | Live | macOS, Linux | performance.log_folder

### Stack RAW and JPEG on import

Group matching filenames from the same folder with the RAW on top.

Default · On | App default or catalog override | Live | macOS, Linux | import.stack_raw_jpeg

### Tethered capture session

Remember the session folder, filename prefix, Develop preset and follow choice.

Default · Unset | App default or catalog override | Live | macOS, Linux | import.tether_session

### Actions

Saved sequences of photo commands and their shortcuts.

Default · {"entries":[]} | App | Live | macOS, Linux | library.actions

### Automatic Actions

Choose a saved Action to run after import or export.

Default · {"after_import":null,"after_export":null} | App | Live | macOS, Linux | library.action_hooks

### Shortcut sets

Customize commands and choose the active set.

Default · {"active":"Laika","sets":{}} | App | Live | macOS, Linux | keyboard.sets

### Metadata presets

Reuse named sets of metadata across photos and imports.

Default · Empty object | App | Live | macOS, Linux, Windows, Browser | files.metadata_presets

### Hidden Develop tips

Remember which introductory Develop tips you have dismissed permanently.

Default · 0 | App | Live | macOS, Linux, Windows, Browser | session.develop_hints

### Last model network request

Remember the last time Laika attempted to download a model.

Default · Unset | App | Live | macOS, Linux | privacy.model_used_at

### Saved publish destinations

Remember destination locations, approval and last use. Login details are kept in the system keychain.

Default · {"destinations":[]} | App | Live | macOS, Linux | privacy.publish_destinations

### Plug-in approvals

Remember local plug-in permissions and the approved module digests.

Default · {"entries":[]} | App | Live | macOS, Linux | privacy.plugin_approvals

### Last plug-in upload request

Remember when a plug-in upload was attempted and which host received the request.

Default · Unset | App | Live | macOS, Linux | privacy.plugin_last_use

### Last map network request

Remember the last time Laika attempted an online tile request.

Default · Unset | App | Live | macOS, Linux | privacy.map_network_at

### Last map network host

Remember the last map host without its URL, query, or tile coordinates.

Default · Unset | App | Live | macOS, Linux | privacy.map_network_host

### Last release network request

Remember the last time Laika attempted a release request.

Default · Unset | App | Live | macOS, Linux | privacy.update_network_at

### Last update check

Remember when Laika last attempted an update check.

Default · Unset | App | Live | macOS, Linux | updates.checked_at

### Update check result

Remember the result of the last update check.

Default · Unset | App | Live | macOS, Linux | updates.result

### Skipped stable release

Suppress the selected stable version.

Default · Unset | App | Live | macOS, Linux | updates.skipped_stable

### Skipped nightly build

Suppress the selected nightly build.

Default · Unset | App | Live | macOS, Linux | updates.skipped_nightly

### Cached release

Remember the checked release and its notes for offline review.

Default · Unset | App | Live | macOS, Linux | updates.release

### Release cache revision

Keep in-flight checks from writing data after the release cache is cleared.

Default · 0 | App | Live | macOS, Linux | updates.cache_epoch

### Latest release

Remember the newest Laika release found by the last update check.

Default · Unset | App | Live | macOS, Linux | updates.latest_tag
