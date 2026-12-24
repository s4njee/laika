# Adjust, trim and export video

## Set up FFmpeg

Laika checks your local FFmpeg tools at startup. FFmpeg opens and renders clips, FFprobe reads video details for import, and FFplay supplies playback audio. When a tool is missing, choose **Get FFmpeg…** from the video view or **Settings → Files → FFmpeg location**. Choose **Check Again** after setup.

- **macOS** — In **About This Mac**, check whether the Mac uses Apple silicon or Intel. In the download page’s **Release Build** section, open the FFmpeg and FFprobe **Installer (PKG)** files for that architecture in Finder. Add the FFplay installer for audio. The installers put the tools in `/usr/local/bin`, which Laika checks automatically. [macOS FFmpeg installers](https://ffmpeg.martin-riedl.de/)
- **Linux** — Use your distribution’s graphical package manager to install its `ffmpeg` package. If you use downloaded binaries, unpack FFmpeg, FFprobe and optionally FFplay together in a folder you control, then choose the `ffmpeg` executable in Settings. [Linux packages and builds](https://ffmpeg.org/download.html#build-linux) · [ZIP releases](https://ffmpeg.martin-riedl.de/)
- **Flatpak** — Choose tools that can run inside the app sandbox, or use Laika’s AppImage or tarball with your system tools. [Flatpak sandbox permissions](https://docs.flatpak.org/en/latest/sandbox-permissions.html)

Laika looks for FFprobe and FFplay beside a chosen executable before looking in the system locations. Laika opens the installation page in your browser when you choose it. **Work offline** pauses that link and leaves the local tools available. Supported video containers and export codecs depend on the installed build.

## Browse clips

Grid shows each clip’s duration. Move the pointer left or right across a thumbnail to scrub through the saved trim range. Move away to see the poster again. Click the tile to select the clip. Rate, tag, search and collect clips as you would stills.

In Loupe, move the playhead to the frame you want, open **Adjust Clip**, and choose **Use Frame as Poster**. The catalog remembers that frame. **Reset Poster** uses the first frame of the trim range again.

### Live Photos and Motion Photos

Import the still and short companion MOV or MP4 exported from your camera or Apple Photos together, with the same base filename in the same folder. Laika stacks a unique pair with the still as cover. It also extracts the video from embedded Android Motion Photo JPEGs and supported HEIC or AVIF containers when **Include video** is on. The extracted clip lives in Laika’s app data, and the original embedded file stays intact.

Scrub a collapsed motion stack by moving across its still cover. Use the stack badge to expand it and select the video separately.

### Slideshow

On macOS and Linux, choose **Window → Slideshow…** to show photos and clips from the current Library source. Clips play their saved trim with audio and colour adjustments and advance when playback finishes. The duration setting applies to photos. Expand motion stacks to include their clips as separate slides.

## Edit a clip

Double-click a clip in Grid to open Library Loupe. Choose **Adjust Clip**, or choose **Develop** with the clip selected. Change Temperature, Tint, Exposure, Contrast or Saturation to preview the correction at the playhead. Choose a built-in colour profile or a creative LUT already imported through the photo profile browser. Camera-matched RAW profiles are for photos.

Drag the two **Trim** handles to set the start and end. Select **Play** to review that range with the adjustments. The catalog remembers colour and trim for each clip, and you can use Undo to reverse your edits. **Capture Frame…** saves the adjusted playhead frame as a PNG and imports it.

## Export clips and photos

Use **Save Clip…** in Loupe for a single clip. Pick the size and codec beside the button. To deliver clips with photos, select both and open **Export**. Choose the image format for the photos and the **Video preset** for the clips. Laika preserves audio tracks on rendered clips and writes new files. The original media stays intact.

| Video preset | Size | Video and audio |
| --- | --- | --- |
| Original Size · H.264 | Source dimensions, padded by up to one pixel per axis for encoding | H.264 and AAC in MP4 |
| 1080p · H.264 | Fits a 1920 × 1080 frame or the portrait equivalent | H.264 and AAC in MP4 |
| 1080p · HEVC | Fits the same 1080p frame | HEVC and AAC in MP4 |
| 720p · VP9 | Fits a 1280 × 720 frame or the portrait equivalent | VP9 and Opus in WebM |

The clip adjustment pipeline is designed for SDR footage and produces 8-bit video. Clip presets preserve aspect ratio and avoid enlarging smaller sources. Choose the starting preset in **Settings → Export → Video export preset**. For a file copy with its existing grade, duration and metadata, use **Originals** with location stripping off. When Laika needs to remove location data, it creates a rendered clip with metadata stripped.

The macOS and Linux command line accepts the same size and codec presets by ID. For example, this export applies the Web 2048 image preset to photos and 1080p H.264 to clips.

```sh
laika export --catalog /photos/Studio.laika --preset "Web 2048" --video-preset hd-h264 --output /photos/Delivery
```

Preset IDs are `full-h264`, `hd-h264`, `hd-hevc`, and `web-vp9`.
