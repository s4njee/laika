# Organize and review photos

Open Library to select, rate, filter, and organize photos. Use the Folders panel to browse the original files or Collections to group photos without moving them.

Choose **Window → Second Window** on macOS or Linux to keep another view of the same catalog open. Choose **Loupe** for the active photo at Fit, **Grid** for the current Library source, **Compare** for two photos, or **Survey** for the selection. **Lock to photo** holds the current photo in Loupe while you keep culling in the main window. **Follow selection** returns to the previous view. Use **Full screen** on the second window to keep the main window's Develop panels available. On Wayland, the window fills the second display when the compositor supports layer shell.

Laika remembers the display and view for each catalog. In **Settings → General**, choose the default second window view and whether to open it at launch when another display is connected.

Press G for Grid, E for Loupe, C for Compare, or N for Survey. The Library toolbar also gives you Gallery and Timeline. Your selection carries over to Develop.

To work across a whole folder tree, turn on Include Subfolders in the Folders panel. Pick a source before you apply filters. Use the filter lock to carry your filters to the next source.

## Cull a shoot

On macOS and Linux, choose **Library → Cull Mode** or press **Shift+C**. Cull Mode opens full screen and uses the current source, filters, and sort order as they were when you opened it. The arrow keys move through the filmstrip. Press **P** to keep, **X** to reject, **U** to clear the flag, **0–5** to rate, or **6–9** to assign a colour label. Auto-advance follows **Settings → Library**, with Caps Lock as the default. Decisions apply to the active frame. Use Undo to reverse one decision at a time.

Existing stack members and bursts appear side by side. Laika groups unstacked captures when the gap between consecutive shots is at most two seconds. Move to your preferred frame and press **Enter** to keep it and reject the other frames in that group in one undoable decision. Press **F** for a 100% focus inset. It starts at the recorded camera focus point when available, or at the centre. Move the pointer over the active photo to inspect a different spot.

Press **Esc** to see the kept, rejected, and undecided totals. **Show rejects** (**R**) returns to Grid with the rejected-only filter for this source. **Stack the rest** (**S**) creates collapsed stacks from the remaining rejected and undecided frames in each burst, leaving kept frames and existing stacks in place. Press **Enter** or **Esc** to close the summary.
