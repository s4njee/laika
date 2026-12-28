# Keep edits safe and find originals

The catalog stores adjustments, ratings, collections, and links to originals. Keep the photos and the catalog backed up. A catalog backup contains the catalog data and leaves the originals in their folders.

Choose Back Up Catalog or set a schedule in Settings. If a photo goes missing after you move it, use Locate Original or relink its folder. Smart previews can let you edit eligible offline photos until you reconnect the originals.

To share edits as metadata, choose Save Metadata. Export when you need a separate file with the edits applied.

## Work in a separate catalog

Select photos or open a folder or collection in Library. Choose **File → Export as Catalog…** and select which photos to include. Include originals to work at full resolution on another computer. Include smart previews to edit supported photos while their originals are offline. The package stores Develop settings, history, snapshots, and the collections and stacks for the exported photos.

Move the whole exported folder to the other computer and open **Catalog.laika** inside it. When you finish editing, move the folder back and open your main catalog. Choose **File → Import from Catalog…** and select the returned **Catalog.laika** file.

Review the new, changed, and unchanged photos before merging. For each changed photo choose **Replace Settings**, **Keep Both as a Virtual Copy**, or **Skip**. If you changed a photo in both catalogs, Laika defaults to **Skip**. A virtual copy shares the original and keeps its own settings and history.

## Export a portable bundle

In **File → Export as Catalog…**, choose the selection, folder, collection, or entire catalog. Turn on **Include portable XMP, CSV and checksums**. Turn on **Include rendered JPEGs in the portable bundle** to add developed stills. Videos stay in the catalog and can be included as originals.

The folder contains **Catalog.laika**, a metadata CSV, and one XMP packet per photo or virtual copy. The manifest maps every entry to its original, XMP and optional JPEG. With **Include originals** selected, a master's XMP is placed beside its copied original. Separate XMP files let you choose which virtual copy to transfer.

Use the manifest to match files when importing into another editor. From the bundle's folder, run `shasum -a 256 -c VERIFY.txt` to check the manifest. The manifest lists SHA-256 checksums and byte counts for the bundle files.
