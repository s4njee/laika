# Find a photo by date

Choose Timeline in Library to group photos by the local date where they were taken. Years shows one tile per month, with a photo and a count. Choose a month, then choose a day number or its preview strip to open that date in Days. The date heading stays visible as you scroll.

Switch between Years, Months, and Days using the control above the photos, the = and - keys, a pinch, or Ctrl-scroll on Linux or Command-scroll on macOS. Over the photos, zoom follows the date under the pointer.

The scrubber shows one bar per photographed month. Longer bars mean more photos, and the busiest month is accented. Hover or drag to see the month and its photo count. Page Up and Page Down move between photographed months, and Home and End jump to the ends of the archive. Hold Command on macOS or Ctrl on Linux with Up or Down to jump by year.

Open **Calendar** beside the scrubber to see a heat map of shooting days. Use the arrows to browse photographed months, then choose a day to open it in Days. Both the bars and the heat map reflect the current source and filters.

Choose **Range**, or hold Shift while dragging on the scrubber, to filter the current source between two shooting days. The date chip stays active in Grid, Loupe, and the Develop filmstrip. Choose the chip to clear just the date filter. A range keeps the day-start setting that was active when you selected it.

Expand **Dates** in the left panel to browse the whole catalog by year, month, or day. The counts show how many photos each date source contains. **On this day** in Collections finds photos taken on today’s calendar date in earlier years, using the dates recorded by their cameras.

Choose Events to group photos into shoots, including shoots that run past midnight. By default, a gap longer than two hours starts a new event. Use the gap button to change the interval for this catalog. Nearby quiet days with up to two photos per day share a date-range heading. Choose Events again to return to calendar days.

An event starts with a date-based name and a cover photo. Open the event heading’s menu to rename it or merge it with the neighboring event. Right-click a photo and choose Set Photo as Event Cover or Split Event Before This Photo. The chosen photo starts the newer event after a split. Renames, covers, splits, and merges are saved in the catalog and can be undone.

Click a Timeline heading to select its photos. Shift-click another heading to select all the photos in both sections and the sections between them. The flag, rejected flag, and star counts show picks, rejects, and unrated photos in the current source and filter.

Right-click a heading or hover over it and choose **⋯** to select its photos, collapse or expand the section, create a collection with its photos, export them, or open the first still photo in Develop. The catalog remembers which sections are collapsed. Export and collection actions include matching members of collapsed stacks.

Choose **Auto-Stack by Capture Time…** from a dated heading’s menu to group unstacked photos in that section. Enter the maximum gap between consecutive captures. The current source and filters determine which photos are eligible, and Undo removes the new stacks in one step.

In Days, click a stack’s photo count to expand it. Month previews show one image per stack with its photo count, even when the stack is expanded in Days. In Years, each month tile shows how many stacks it contains, and a stack used as the month cover shows its photo count. Section totals include the matching photos inside each stack.

Use the day-start button to switch between midnight and 04:00. At 04:00, photos taken after midnight and before 04:00 stay with the previous evening. Laika remembers the Timeline scale and day-start setting for this catalog.

Choose **Edit Capture Time…** from the Photo menu or a photo’s right-click menu to correct the selection. Shift by signed hours or a duration such as `-00:12:30`, assign a named time zone or UTC offset while keeping the camera clock reading, or set the first capture time and keep the intervals between shots. The Timeline preview groups moves by the catalog’s day boundary.

To synchronize cameras, select the photos from the camera you want to adjust. In **Sync cameras**, choose its matching shot and a reference photo taken at the same moment. Laika applies the difference to the selection and leaves the reference alone. If either shot has an unknown offset, it compares the recorded camera clocks.

Applying a correction is one undoable edit. For local originals Laika writes the capture date to an XMP sidecar. For embedded formats such as JPEG, the sidecar uses the full filename, such as `IMG_1234.jpg.xmp`. Virtual copies, sample photos, and Apple Photos originals keep their corrections in the catalog.

Photos with no capture time appear in Undated at the end. Select Use File Dates in that section to use the available originals’ modification dates. This changes the catalog dates and can be undone. Photos whose originals are unavailable stay in Undated.

For new imports, Laika keeps the camera’s local time and takes the UTC offset from EXIF when available. It can also infer an offset from a complete GPS timestamp. An unknown offset leaves the camera’s local date as recorded. Older catalog entries retain their stored numeric dates because the old catalog did not keep offsets or distinguish camera dates from file-date fallbacks.

Select a photo in the timeline, then open it in Loupe or Develop. To narrow the results, choose a source or use the Library filters.
