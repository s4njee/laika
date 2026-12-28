# View and edit photo metadata

Choose a view in Library’s Metadata panel. Default shows common descriptive and camera fields. EXIF shows camera and capture information. IPTC shows the description, creator, copyright, contact, location, and workflow fields. Location shows GPS coordinates and the editable place names. Minimal shows the title and file name.

Select multiple photos to edit them together. A field marked Mixed has different values across the selection. Type a replacement or use Clear on selection. Use one line per creator when a photo has multiple creators. One Undo reverses a grouped edit or preset application.

Open Presets in the Metadata panel to create a reusable preset from the active photo. Choose which fields to include, then give the preset a name. Included empty fields clear their values. Choose Apply to selection to update the catalog, or Apply and write to files to save the changes to the files through XMP. The Import dialog has its own Metadata preset selector. A preset there applies after the incoming file’s metadata is read.

In **Settings → Metadata**, choose which fields Laika writes and where each file type stores its XMP. Use **Settings → This Catalog** to override these defaults for one catalog. Choose **Photo → Save Metadata to Files** for a manual write, or turn on automatic writing. Fields excluded from a write keep their existing file values.

For Lightroom Classic, use embedded XMP for JPEG and the standard `.xmp` sidecar for proprietary RAW. Laika also offers sidecars for JPEG, TIFF, PNG, and DNG. These use the complete filename, such as `photo.jpg.xmp`, so the JPEG and its RAW partner can each keep a packet. [Adobe’s Lightroom Classic metadata guide](https://helpx.adobe.com/lightroom-classic/desktop/organize-photos-in-lightroom-classic/metadata-basics-actions.html)

Capture-time corrections normally go into sidecars. Enable **Embed capture-time corrections** to store the corrected date in XMP inside JPEG, TIFF, PNG, and DNG originals. Proprietary RAW corrections use their XMP sidecar.

Choose **Ask** to review changes from other apps. **Read Automatically** applies file-only changes to tracked fields and flags conflicts for review. **Photo → Read Metadata from Files** explicitly reloads the file’s metadata and Develop settings.

When the same photo has changes in both apps, choose **Review differences** in the Metadata panel or **Photo → Review XMP Differences…**. Choose the Laika or file value for each difference. **Apply Choices** saves the combined result to the catalog, then writes the enabled fields to the file or sidecar. If either version changes during review, reopen it to see the latest values.

Choose how portable keyword lists display paths and whether to include parents or synonyms. Lightroom’s hierarchy field keeps its standard path format. Default creator and copyright fill gaps on import. Incoming metadata and explicit import presets keep precedence.

Use **Suggested place names** to review suggestions or accept them automatically. **Export location default** can strip location everywhere or keep it outside private places. Private places stay protected regardless of the export preset. An Original export that needs location removal produces a JPEG copy.
