# Open or import photos and videos

Choose Open Photos for one or more files. Opening a photo adds it to the catalog in place. Opening the same file again selects its existing entry.

Choose **Import** for a card or folder. Review the selected files and choose **Add** to reference them in place, **Copy** to keep the originals and put a copy in your destination, or **Move** to remove the originals after their verified copies are recorded in the catalog.

On macOS and Linux, **Settings → Import** sets how the dialog opens. Choose **Use Last Import** for any option you want it to remember from the previous run. Use **Settings → This Catalog** to override defaults for the current catalog.

Copy and Move can use `{year}/{date}` for dated folders, or a pattern such as `{year}/{month}`. Leave the pattern blank to copy directly into the destination. The filename editor shares its tokens with Export. For example, `{text}-{seq}` with custom text `Trip` gives `Trip-0001.jpg`. Laika keeps the original extension.

Set source filters for filename patterns such as `test-*.jpg`, a minimum size, hidden folders, and videos. In Import, select **Apply filters** after editing the filters for a source already on screen. You can also set Develop and metadata presets, keywords, smart previews, and the cover of RAW and JPEG stacks.

Enable **Open Import when a card is detected** to open the dialog with the card already selected. For Copy or Move, **Make a second copy** writes to a separate mounted volume. A file whose second copy fails stays on the source. **Verify copies** checks copied contents, and Move always verifies before removing originals. **Eject card after import** applies to successful Copy and Move runs when the catalog and destinations can operate without that card.

After importing from a detected camera card, the report shows **Safe to format** only when the import verified copies of every file on the card and the catalog and copies are off the card. Files skipped by filters, left unselected, or skipped as duplicates can keep the report at **Do not format**. Review the named failures in the report or in **Activity**.

With FFmpeg installed, enable **Include video** to import clips and extract supported embedded Motion Photos. Exported Live Photo pairs stack when the still and short companion clip share a base filename and folder. Scrub clips and motion stacks in Grid. [Browse and edit clips](video.md)

## Import from a phone or camera

Connect the device by USB and unlock it. Choose **File Transfer** or **Photo Transfer** if the device offers those modes. On an iPhone, tap **Trust** when prompted. Open **Import**, select the device by name, and choose a destination folder. Review files by name before importing. Laika copies the selected files, keeps their embedded capture metadata, and applies the same duplicate checks as a card import.

On Linux, the desktop needs GVfs and its media backends. On macOS, a device must appear in Image Capture for Laika to see it.

## Watch an incoming folder

Right-click a folder in Library and choose **Watch Folder**, or choose **Add Folder…** under **Settings → Import → Watched folders**. Set the folder's Develop preset, Metadata preset, and whether to include subfolders. Use **Pause All Watching** to suspend background imports for this catalog.

Laika waits for incoming files to settle and adds them in place. Open **Previous Import** to find the latest batch or **Activity** to see what happened. Watching leaves your current Library source and selection in place.

Use **Review Watched Folder Changes…** from the folder menu or **Review Changes…** in Settings to check moved and missing originals. Relink a suggested move, locate the file yourself, keep the missing entry, or remove it from the catalog.

Choose Import Lightroom Classic Catalog for a migration. Review the preview and relink originals if needed. For Apple Photos on macOS, grant Full Disk Access if Laika needs permission to read your Photos library.

## Shoot into a tethered session

On macOS and Linux, set your camera utility to save still photos into a dedicated session folder. In Laika, choose **File → Tethered Capture…**, select that folder and an optional Develop preset, then click **Start Session**. Laika waits for files to settle, imports eligible stills from the folder, and applies the preset on arrival.

Leave **Filename prefix** blank to use the camera filenames. Enter a prefix such as `Studio` to save verified copies such as `Studio-0001.CR3` in the **Captures** subfolder. The camera utility keeps writing its originals into the session folder.

The capture Loupe opens on a second display when supported. With one display, it opens in its own window. Choose **Pause Following** to hold a frame while imports continue, and **Follow Newest** to catch up. **End Session** or closing the capture Loupe stops the session. Laika remembers the setup for the catalog.

## Migrate a Lightroom cloud library

Choose **File → Import from Lightroom Cloud Library…** and select a local `.lrlibrary` package. Laika reviews a temporary catalog snapshot and matches available originals by their recorded SHA-256. If Lightroom keeps the originals in another folder, choose **Locate Originals…** from the review. Download any cloud-only originals using Lightroom before importing them.

Originals stay where they are. The review shows unavailable files and skipped settings. Existing Laika entries keep their edits when you repeat a migration.
