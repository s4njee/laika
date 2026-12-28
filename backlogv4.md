# Laika backlog v4 — photo editing

**Goal** — Finish a shoot in Laika. Correct one frame, carry the right adjustments across the
set, refine exceptions at full resolution, and deliver consistent files without losing earlier edits.

Start with **E01**. A photographer who has already balanced 100 exposures should be able to
copy just the contrast from one frame without resetting the other 99 exposures.

This is a proposed desktop implementation order for `laika-v2` at `5fcec18` (0.3.0). Lightroom
Classic is the workflow reference. The baseline comes from the source and [user guide](docs/user-guide.md).
The checks below describe work to verify during implementation.

## Delivery order

| Priority | Work | Milestone test |
| --- | --- | --- |
| P0 — first shoot | E01–E06 | Correct a mixed-light shoot, apply a sky preset and export without opening every frame. |
| P1 — precision | E07–E12 | Match a portrait series, correct just one person and compare two finished looks at 1:1. |
| P1 — production | E13–E18 | Cull a burst, handle high ISO and sensor dust, preview a merge and deliver web and print sets. |
| P2 — advanced tools | E19–E24 | Finish specialist jobs involving depth, RAW detail, local colour, focus stacking, HDR or sidecar exchange. |

E-numbers identify independently checkable tasks. Dependencies are called out where needed.
For the first milestone, E01 → E02 and E03 → E04 → E05 can proceed independently. E06 uses E04.
A checkmark means the acceptance checks passed, with platform gaps and test evidence recorded here.

## Starting point

- [The original backlog](backlog.md) covers core Develop tools, history, virtual copies, Library
  and export. [Backlog v2](backlogv2.md) covers the desktop experience. [Backlog v3](backlogv3.md)
  adds Settings, Point Colour, Remove, Enhance, merge, HDR, Actions and more. Some open items have
  substantial implementations. The E-tickets below specify the next change.
- [Sync](src/sync_settings.rs) copies whole groups. [Presets](src/presets.rs) exclude masks.
  [Mask discovery](src/mask_finder.rs) already knows how to resolve detected regions for a photo.
  These three behaviours determine the first milestone.
- Keep release engineering in the [shipping backlog](backlog-ship.md) and gallery design in the
  [album backlog](backlog-albums.md). All proposed processing runs locally.

## P0 — Edit one frame and finish the set

The six P0 features are implemented in the desktop workflow. On macOS arm64,
`cargo test --locked --config 'profile.dev.package.laika.opt-level=0' photo_backlog -- --test-threads=1`
passed all six focused checks. The sync, preset, mask, CLI and Action delivery regression
checks also passed. The full walkthrough and Linux and Windows verification remain open.
Batch undo and Activity use Laika's existing macOS and Linux support.

### [ ] E01 — Copy individual adjustments (L11)

Expand Basic Tone and Presence in Copy and Sync. Let the user select individual sliders,
show a mixed state on the parent, and remember the last selection. Keep whole-group shortcuts.

**Done when** syncing Contrast and Dehaze to two photos with different Exposure, Highlights,
crops and masks changes only those two controls. Copy and Paste produce the same result.
An empty selection disables Apply. One Undo restores both targets.

**Start in** [Sync settings](src/sync_settings.rs) and [app tests](src/app_tests.rs).

### [ ] E02 — Apply relative adjustments across a selection (needs E01)

Add an **Adjust by** mode for Exposure, Contrast, Highlights, Shadows, Whites and Blacks.
Show the delta, affected count and how many values will hit a slider limit before committing.
Keep absolute Sync as the default.

**Done when** adding +0.30 EV to −0.70 and +0.40 produces −0.40 and +0.70. A value near
the maximum clamps once. The active photo changes exactly once even with Auto Sync on.
Cancel leaves history untouched.

**Start in** [Quick Develop](src/quick_develop.rs) and [Sync settings](src/sync_settings.rs).

### [ ] E03 — Adjust the strength of a whole mask (L26)

Add Amount to each mask. Start at 100%, allow fading to zero and strengthening to 200%.
Scale the effect of the local adjustments together while preserving the slider values,
Point Colour swatches, component coverage and feathering.

**Done when** zero matches disabling that mask, 100 matches an existing catalog, and returning
from 200 to 100 restores the original rendering. Test overlapping masks and a feathered edge.
Changing one mask leaves the other mask's controls untouched.

**Start in** [Masks panel](src/masks_panel.rs), [mask data](src/imaging/masks.rs) and
[Develop rendering](src/imaging/develop.rs).

### [ ] E04 — Save adaptive presets that find the subject or sky (needs E03)

Let a preset contain a named Subject, Background or Sky adjustment with its Amount. Store
the detection request and adjustments. Resolve fresh coverage on each destination. Append
to existing masks by default. Explain which hand-painted or mixed components cannot travel.

**Done when** a sky preset follows two different skylines and preserves an existing brush
repair. A frame with no detected sky receives no sky adjustment and appears in the result
summary. Reapplying the preset offers to update its previous mask without stacking duplicates.
A saved preset works after removing its source photo from the catalog.

**Start in** [Preset capture](src/presets.rs), [Presets panel](src/preset_panel.rs) and
[mask discovery](src/mask_finder.rs).

### [ ] E05 — Review and retry automatic masks in bulk (needs E04)

Add **Update Masks** for selected photos and a Library filter for pending or failed masks.
Run detection in Activity for frames the user has never opened. Show the reason for each
failure and offer a retry limited to failed frames.

**Done when** a 30-frame selection with one offline file and one unsupported detector
finishes the other 28 without changing the active photo. Reconnecting the drive and retrying
resolves the offline frame. Cancellation or Undo prevents late results from restoring removed edits.

**Start in** [Mask discovery](src/mask_finder.rs), [Library filters](src/filter.rs) and
[Activity](src/activity.rs).

### [ ] E06 — Flag incomplete edits and undersized exports before writing (needs E04)

Check every selected still against the chosen output. Group missing originals, smart preview
substitutions, insufficient cropped pixels and unresolved masks. Offer to locate originals,
wait for masks, skip affected photos or explicitly accept a smaller rendition.

**Done when** a 4000 px export identifies a 2000 px proxy and a pending sky mask before any
file is created. The user can export the ready subset and retry the rest. Unattended exports
report affected IDs and reasons when the requested result cannot be made.

**Start in** [Export dialog](src/export_dialog.rs), [export worker](src/export.rs) and
[smart previews](src/smart_preview.rs).

### First milestone walkthrough

1. Import twelve outdoor frames with different skylines. Give three frames different exposures
   and add a brush correction to one. Save a snapshot of each adjusted frame.
2. Sync Contrast alone, then lift all twelve exposures by 0.30 EV. Check that the three
   exposure differences survive. Undo and redo the lift as a single operation.
3. Save a Sky preset at 60% Amount. Take one original offline with only a small smart preview
   available. Apply the preset to the set and start a full-size export from Grid.
4. Resolve pending masks in bulk, export the eleven ready frames, then reconnect and retry
   the twelfth. Verify twelve distinct files, correct skylines and the original brush correction.
   Reopen the catalog and compare the three frames against their snapshots.

## P1 — Refine colour, light and local edits

### [ ] E07 — Run Auto separately on every selected photo (L11, W10)

Offer Auto Tone and Auto White Balance independently in batch editing. Compute each result
from that frame's pixels. Preview a representative selection and report frames with no usable
neutral sample. Preserve manual settings outside the requested adjustments.

**Done when** a dark interior and a bright exterior each match their single-photo Auto result.
Running tone alone preserves both white balances. An unreadable file leaves the other results usable.

**Start in** [Quick Develop](src/quick_develop.rs), [white balance](src/imaging/white.rs) and
[import defaults](src/develop_defaults.rs).

### [ ] E08 — Pin colour samples while editing (L16, L23)

Extend the histogram's live RGB readout with up to five numbered pins and a sample radius.
Show before and current values in a labelled colour space. Keep the pins on their source
patches through zoom, rotation and crop. Mark a pin outside the crop as hidden.

**Done when** a white balance correction makes a neutral test patch read equal RGB channels
within one 8-bit level. Reframing brings the same sample back. Pins never appear in exports.

**Start in** [Histogram](src/histogram.rs), [picker](src/white_picker.rs) and
[geometry](src/imaging/geometry.rs).

### [ ] E09 — Match light and colour to a reference frame (needs E08)

In Reference view, pair neutral patches on the reference and active frame. Suggest editable
Exposure, Temp and Tint changes, with independent switches for brightness and white balance.
Warn about dark or clipped samples and leave the reference untouched.

**Done when** two test shots of a grey card differing by one stop and a colour cast match
within 0.1 EV and two sRGB levels per channel after correction. Rejecting the preview adds
no history. A clipped card produces an explanation instead of a correction.

**Start in** [Reference view](src/reference.rs) and [white balance](src/imaging/white.rs).

### [ ] E10 — Apply a tone curve inside a mask (needs E03)

Reuse the point curve editor for composite RGB and individual channels within a mask.
Show which mask owns the curve, provide a local reset and include the curve in mask Amount.
Define the order of overlapping curves and preserve it on save.

**Done when** lifting the red midtones inside a radial gradient changes only covered pixels
on a grey ramp. The feather is continuous, an identity curve preserves the image, and local
reset leaves the global curve and the other masks intact.

**Start in** [Curve editor](src/tone_curve.rs), [curve evaluation](src/imaging/curve.rs)
and [mask adjustments](src/imaging/masks.rs).

### [ ] E11 — Choose one person in a group portrait (L27)

Show numbered person outlines on the current frame. Let the editor choose one person,
several or everyone, then refine by existing body parts such as skin, hair and eyes.
Keep selections local to the frame and independent of named People in the Library.

**Done when** brightening one face in a three-person fixture leaves the other two faces
unchanged. Rotating and reopening preserves the chosen face. Pasting to another frame
requires a fresh choice for an individual. Unsupported devices offer manual masking.

**Start in** [Detectors](src/imaging/detect.rs), [mask discovery](src/mask_finder.rs)
and [Masks panel](src/masks_panel.rs).

### [ ] E12 — Compare two snapshots at full resolution (L13, L24)

Allow either side of Before and After to show a named snapshot, a history step or Current.
Link pan and zoom for matching crops. For different crops, offer a fit view of each framing.
Let the user promote either version to a virtual copy.

**Done when** inspecting grain at 1:1 loads real detail on both sides. Switching snapshots
and exiting leaves the current adjustments and history unchanged. Creating a copy preserves
the selected snapshot's own crop and masks.

**Start in** [Before and After](src/before_after.rs), [history](src/history.rs) and
[virtual copies](src/copies.rs).

## P1 — Process and deliver a shoot

### [ ] E13 — Compare the same detail across a burst (W47)

Extend Cull mode's focus inset with a strip of adjacent shots at 1:1. Let the photographer
position a shared inspection point, move it for a single frame when the subject moves,
and pick a winner from the keyboard.

**Done when** a five-frame burst shows the same eye in each inset after adjustment.
Picking frame four sets only its flag. Unavailable originals are marked so an upscaled
thumbnail cannot be mistaken for a focus check.

**Start in** [Cull mode](src/cull_mode.rs) and [focus inset](src/cull_mode/focus.rs).

### [ ] E14 — Interpolate Detail settings by ISO (W10, L20)

Create an ISO-adaptive preset from two or more edited frames from the same camera model.
Interpolate sharpening and noise reduction in stops between ISO anchors. Show the predicted
values before applying. Keep existing fixed camera and ISO rules available.

**Done when** ISO 100 and 1600 anchors with luminance reduction 10 and 50 give 30 at
ISO 400. Values outside the range use the nearest anchor. Missing ISO keeps the current
Detail values and reports a skip. Import and manual application agree.

**Start in** [Camera defaults](src/develop_defaults.rs), [presets](src/presets.rs) and
[Detail panel](src/detail_panel.rs).

### [ ] E15 — Repair recurring sensor dust across a shoot (L30, V29)

Let users mark selected Heal spots as sensor dust and propagate just those locations to
compatible frames. Map positions through camera orientation before crop and lens corrections.
Choose a fresh donor patch on each frame and show a review strip for uncertain repairs.

**Done when** one marked spot lands on the same sensor location across landscape, portrait
and cropped versions of a test scene. A different sensor layout is skipped. An unrelated
portrait retouch stays on its original frame. One Undo removes the propagated repairs.

**Start in** [Retouch tools](src/retouch.rs), [repair data](src/imaging/retouch.rs)
and [orientation](src/imaging/orientation.rs).

### [ ] E16 — Inspect and refine object removal (W26)

Add **Find another source** and a draggable donor area to painted Remove strokes. Allow
painting back missed edges and erasing spill without redrawing the stroke. Keep the chosen
source fixed when zooming or exporting. Start with the existing local patch methods.

**Done when** a user can replace a poor donor on a fence, restore an adjacent post and
reopen the image with the same repair. Undo reverses the last refinement independently.
Check the boundary across two full-resolution tiles.

**Start in** [Remove tool](src/retouch.rs) and [patch selection](src/imaging/retouch/remove.rs).

### [ ] E17 — Preview HDR and panorama merges (W28)

Open a per-job preview with alignment, deghost amount, projection and edge treatment
where applicable. Overlay moving areas for HDR and empty borders for panoramas. Estimate
the final dimensions and keep the current quick-merge shortcut.

**Done when** a moving pedestrian is highlighted in a bracket and switching projection
updates a stitched horizon and crop. Commit uses the displayed options for that job.
Cancel writes no DNG, creates no catalog entry and leaves merge defaults unchanged.

**Start in** [Merge jobs](src/merge.rs) and [merge renderer](src/imaging/merge/render.rs).

### [ ] E18 — Export several renditions in one pass (needs E06, builds on W49)

Let users select multiple still presets directly in Export. Preview each destination,
pixel size, colour profile, watermark and metadata policy. Detect filename conflicts across
all outputs. Reuse the existing export worker and Action execution where practical.

**Done when** ten picks produce ten full-size print TIFFs and ten watermarked web JPEGs.
The web preset strips GPS without changing the print preset. A failed destination can be
retried alone. A conflicting pair of paths is flagged before the first write.

**Start in** [Export dialog](src/export_dialog.rs), [Actions](src/actions.rs) and
[export worker](src/export.rs).

## P2 — Advanced editing

### [ ] E19 — Add depth-aware lens blur (L27, W37)

Use an embedded depth map to pick a focus plane, set the range that stays sharp and vary
blur with distance in front of and behind it. Show depth as an overlay and allow brush
corrections. Keep the existing uniform cutout blur available for photos without depth.

**Done when** a three-plane fixture keeps the selected middle plane sharp and renders
different blur radii on the other two planes. Foreground colour stays out of background
highlights. A missing map disables the depth controls with an explanation.

**Start in** [Depth extraction](src/imaging/detect.rs), [masks](src/imaging/masks.rs)
and [cutout rendering](src/imaging/cutout.rs).

### [ ] E20 — Recover fine detail before RAW demosaicing (remaining W27)

Add a RAW Details mode to Enhance. First establish which decoder and camera combinations
expose sensor samples. Support one documented mosaic layout end to end, with a 1:1
comparison against normal decoding. Reuse Enhance's separate output and stacking controls.

**Done when** a supported RAW resolution chart shows fewer false-colour pixels on neutral
fine lines than the default decode without losing resolved line pairs. Preserve the original,
record the processing mode and reopen the derivative. JPEGs and unsupported RAW variants
explain why RAW Details is unavailable.

**Start in** [RAW support](docs/raw-support.md), [FlashRaw](src/imaging/flash_raw.rs),
[Core Image](src/imaging/raw.rs) and [Enhance](src/enhance.rs).

### [ ] E21 — Suppress moiré in a local adjustment (needs E03)

Add a Moiré slider to local Detail controls. Reduce false colour on fabric and screens
while retaining luminance texture. Provide a 1:1 preview and let the user brush the correction
away from lettering or skin.

**Done when** a masked neutral weave shows lower chroma variation at the same mean
brightness, measured on a fixed test patch. Adjacent coloured threads outside the mask remain
unchanged. Check both a small preview and full-size export for seams.

**Start in** [Detail rendering](src/imaging/detail.rs) and [local controls](src/masks_panel.rs).

### [ ] E22 — Merge a focus bracket (builds on E17)

Add Focus Stack to Photo → Merge. Align frames, compensate for small changes in magnification
and blend the sharp regions. Show a source overlay so the user can inspect transitions
before creating a separate 16-bit TIFF stacked with its sources.

**Done when** a tripod macro sequence resolves near, middle and far detail in one image.
Each focus target retains at least 90% of the sharpest input's measured edge contrast.
Reject an unalignable frame by name and let the user retry without it.

**Start in** [Merge workflow](src/merge.rs), [alignment](src/imaging/merge/alignment.rs)
and [TIFF output](src/imaging/enhance.rs).

### [ ] E23 — Tune the standard rendition of an HDR edit (W32)

Add SDR brightness and highlight roll-off controls to Preview SDR. Save them per photo and
use them for the base rendition of gain-map exports. Keep the current tone mapping as the
default for existing photos.

**Done when** changing the SDR controls preserves the HDR master. The decoded base rendition
matches Preview SDR within the encoder's measured tolerance. Verify that a gain-map reader
still reconstructs the same highlight ramp and that old edits keep their previous appearance.

**Start in** [HDR preview](src/hdr_preview.rs), [tone mapping](src/imaging/hdr.rs)
and [output renditions](src/export.rs).

### [ ] E24 — Exchange editable local adjustments through XMP (remaining W29)

Start with linear gradients carrying Exposure and Point Colour. Map coordinates, feathering
and supported adjustments in both directions. List unsupported components in the import
summary. Preserve unrelated sidecar fields and warn before a lossy rewrite.

**Done when** a reference sidecar imports with the gradient on the correct side after
rotation and crop. Export and reopen preserve the gradient endpoints and swatch settings.
A mixed file with an unsupported mask retains its original data. Compare a rendered fixture
in both editors and document the supported fields and measured differences.

**Start in** [Metadata](src/metadata.rs), [XMP](src/imaging/xmp.rs),
[preset exchange](src/presets.rs) and [Point Colour](src/imaging/point_colour.rs).

## Checks shared by all tickets

- **Reversibility** — Keep originals unchanged. Exercise Undo, Redo, catalog reopen and
  virtual copies for saved edits. Older catalogs must render the same until the new control is used.
- **Rendering** — For pixel changes, compare preview, 1:1 tiles and full-resolution export
  at a common scale and colour space. Record the fixture and tolerance. Exercise CPU and GPU
  where available, including the fallback path.
- **Batch work** — Keep the starting selection stable, show progress and failures, and test
  cancellation and catalog switching. Group committed catalog edits into one undoable action.
  State which physical outputs remain after Undo.
- **Desktop support** — Record macOS, Linux and Windows results separately. Explain unavailable
  features in the UI. Use existing model download consent and offline settings for optional models.
- **Evidence** — Add a regression test and update the relevant [help topic](docs/help).
  Record the test command, result and any manual checks under the ticket before checking it off.
