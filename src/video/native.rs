//! Native video I/O through the system FFmpeg tools. Files are passed as arguments, and
//! the demuxers may only read local inputs.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{Grade, Info, Preset, grade::Filter, tools::Tool};
use crate::imaging::SourceImage;

const CONTAINERS: &str = "mov,matroska,webm,avi,mpeg,mpegts";
pub(crate) const PLAY_EDGE: u32 = 960;
const PLAY_FPS: u64 = 24;
pub(crate) const POLL: Duration = Duration::from_millis(25);

pub(crate) fn default_preset(prefs: &crate::settings::Prefs) -> Preset {
    Preset::from_id(prefs.get(&crate::settings::VIDEO_EXPORT_PRESET)).unwrap_or_default()
}

fn local_file(path: &Path) -> Result<PathBuf, String> {
    path.canonicalize().map_err(|e| crate::ingest::source_read_error(&e))
}

fn ffmpeg() -> Result<Command, String> {
    let mut command = Tool::Ffmpeg.command()?;
    command.args(["-nostdin", "-v", "error", "-filter_threads", "1"]);
    Ok(command)
}

fn input(command: &mut Command, path: &Path, position_ms: u64) -> Result<(), String> {
    command.args(["-protocol_whitelist", "file", "-format_whitelist", CONTAINERS, "-threads", "2"]);
    if position_ms > 0 {
        command.args(["-ss", &timestamp(position_ms)]);
    }
    command.arg("-i").arg(local_file(path)?);
    Ok(())
}

fn timestamp(ms: u64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

fn command_output(command: &mut Command, tool: Tool, operation: &str) -> Result<Vec<u8>, String> {
    let output = command.output().map_err(|error| tool.start_error(error))?;
    if !output.status.success() {
        log::debug!("{operation}: {}", String::from_utf8_lossy(&output.stderr));
        return Err(format!("Couldn't {operation}. Check that the clip is readable and the codec is supported."));
    }
    Ok(output.stdout)
}

pub(crate) fn probe(path: &Path) -> Result<(Info, Option<crate::capture_time::CaptureTime>), String> {
    let mut command = Tool::Ffprobe.command()?;
    command.args(["-v", "error", "-protocol_whitelist", "file", "-format_whitelist", CONTAINERS,
        "-show_entries", "format=duration:format_tags=creation_time:stream=codec_type,width,height,duration:stream_disposition=attached_pic:stream_side_data=rotation:stream_tags=rotate,creation_time",
        "-of", "json", "-i"])
        .arg(local_file(path)?);
    let bytes = command_output(&mut command, Tool::Ffprobe, "read the video details")?;
    let data: Value = serde_json::from_slice(&bytes).map_err(|_| "Couldn't read the video details.")?;
    let streams = data["streams"].as_array().ok_or("The file doesn't contain a playable video stream.")?;
    let video = streams.iter().find(|stream| {
        stream["codec_type"].as_str() == Some("video") && stream["disposition"]["attached_pic"].as_i64() != Some(1)
    }).ok_or("The file doesn't contain a playable video stream.")?;
    let seconds = |field: &Value| field.as_str()?.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0);
    let duration = seconds(&video["duration"]).or_else(|| seconds(&data["format"]["duration"]))
        .ok_or("Couldn't read the video duration.")?;
    let size = |key: &str| video[key].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|&n| n > 0);
    let (Some(mut width), Some(mut height)) = (size("width"), size("height")) else {
        return Err("Couldn't read the video dimensions.".into());
    };
    let rotation = video["side_data_list"].as_array()
        .and_then(|list| list.iter().find_map(|entry| entry["rotation"].as_i64()))
        .or_else(|| video["tags"]["rotate"].as_str()?.parse().ok());
    if rotation.is_some_and(|degrees| degrees.rem_euclid(180) == 90) {
        std::mem::swap(&mut width, &mut height);
    }
    let capture_time = data["format"]["tags"]["creation_time"].as_str()
        .or_else(|| video["tags"]["creation_time"].as_str())
        .and_then(crate::capture_time::CaptureTime::parse_metadata);
    Ok((Info {
        duration_ms: ((duration * 1000.0).round() as u64).max(1), width, height,
        audio: streams.iter().any(|stream| stream["codec_type"].as_str() == Some("audio")),
    }, capture_time))
}

fn frame_png(path: &Path, ms: u64, limit: Option<u32>, grade: Grade) -> Result<Vec<u8>, String> {
    let filter = Filter::new(grade)?;
    let mut command = ffmpeg()?;
    input(&mut command, path, ms)?;
    let scale = limit.map_or_else(String::new, |edge| {
        format!("scale=w='min(iw,{edge})':h='min(ih,{edge})':force_original_aspect_ratio=decrease")
    });
    filter.apply(&mut command, &scale);
    command.args(["-map", "0:V:0", "-frames:v", "1", "-c:v", "png", "-threads:v", "1", "-f", "image2pipe", "pipe:1"]);
    let bytes = command_output(&mut command, Tool::Ffmpeg, "decode the video frame")?;
    if bytes.is_empty() {
        return Err("There is no video frame at this time. Move the playhead back and try again.".into());
    }
    Ok(bytes)
}

pub(crate) fn preview_frame(path: &Path, ms: u64, grade: Grade) -> Result<SourceImage, String> {
    frame_at_edge(path, ms, PLAY_EDGE, grade)
}

pub(crate) fn poster(path: &Path, edge: u32) -> Result<SourceImage, String> {
    frame_at_edge(path, 0, edge, Grade::default())
}

pub(crate) fn frame_at_edge(path: &Path, ms: u64, edge: u32, grade: Grade) -> Result<SourceImage, String> {
    let bytes = frame_png(path, ms, Some(edge), grade)?;
    let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .map_err(|_| "Couldn't read the decoded video frame.")?;
    Ok(SourceImage::from_dynamic(&image, edge))
}

/// The specified frame, falling back only near the end where the last frame may
/// have begun earlier than the requested presentation time.
pub(crate) fn display_source(path: &Path, position: u64, info: Info, grade: Grade, edge: u32)
    -> Result<(u64, SourceImage), String>
{
    frame_at_edge(path, position, edge, grade).map(|source| (position, source)).or_else(|error| {
        if position > 0 && info.duration_ms.saturating_sub(position) < 200 {
            let earlier = position.saturating_sub(100);
            frame_at_edge(path, earlier, edge, grade).map(|source| (earlier, source))
        } else {
            Err(error)
        }
    })
}

pub(crate) fn display_pixels(source: &SourceImage, target: &crate::imaging::space::Target) -> crate::imaging::Developed {
    let mut bgra = source.rgb.chunks_exact(3).flat_map(|p| [p[2], p[1], p[0], 255]).collect::<Vec<_>>();
    target.convert_bgra(&mut bgra, source.width as usize);
    crate::imaging::Developed { width: source.width, height: source.height, bgra, histogram: Default::default() }
}

pub(crate) fn save_frame(path: &Path, ms: u64, grade: Grade, destination: &Path) -> Result<(), String> {
    let bytes = frame_png(path, ms, None, grade)?;
    let mut temp = output_file(destination)?;
    temp.write_all(&bytes).map_err(|e| format!("Couldn't save the still image ({e})."))?;
    commit_output(temp, destination)
}

/// Render to a temporary file and publish it on success. Returns false when the destination is occupied.
pub(crate) fn render_clip(
    path: &Path,
    range: std::ops::Range<u64>,
    grade: Grade,
    preset: Preset,
    destination: &Path,
    overwrite: bool,
    cancel: &AtomicBool,
) -> Result<bool, String> {
    if range.is_empty() {
        return Err("Choose a trim range with an end after its start.".into());
    }
    let cancelled = || cancel.load(Ordering::Relaxed);
    if cancelled() {
        return Err("cancelled".into());
    }
    let path = local_file(path)?;
    let destination = std::path::absolute(destination).map_err(|error| error.to_string())?;
    if !overwrite && destination.exists() {
        return Ok(false);
    }
    if overwrite && crate::export::same_original(&path, &destination) {
        return Err("Choose a different file to preserve the video original.".into());
    }
    let folder = destination.parent().ok_or("Choose a folder for the new file.")?;
    let temp = tempfile::NamedTempFile::new_in(folder).map_err(|error| error.to_string())?;
    let mut stderr = tempfile::tempfile().map_err(|error| error.to_string())?;
    let filter = Filter::new(grade)?;
    let mut command = ffmpeg()?;
    input(&mut command, &path, range.start)?;
    let limit = match preset {
        Preset::FullH264 => None,
        Preset::HdH264 | Preset::HdHevc => Some((1920, 1080)),
        Preset::WebVp9 => Some((1280, 720)),
    };
    let mut output = String::new();
    if let Some((long, short)) = limit {
        output = format!("scale=w='min(iw,if(gte(iw,ih),{long},{short}))':h='min(ih,if(gte(iw,ih),{short},{long}))':force_original_aspect_ratio=decrease,");
    }
    output.push_str("pad=ceil(iw/2)*2:ceil(ih/2)*2,scale=out_color_matrix=bt709:out_range=tv,format=yuv420p");
    filter.apply(&mut command, &output);
    command.args(["-t", &timestamp(range.end - range.start), "-map", "0:V:0", "-map", "0:a?",
        "-map_metadata", "-1", "-map_metadata:s", "-1", "-map_chapters", "-1", "-threads:v", "2",
        "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"]);
    match preset {
        Preset::FullH264 | Preset::HdH264 => command.args(["-c:v", "libx264", "-crf", "19", "-preset", "medium",
            "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", "-f", "mp4"]),
        Preset::HdHevc => command.args(["-c:v", "libx265", "-crf", "23", "-preset", "medium", "-tag:v", "hvc1",
            "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", "-f", "mp4"]),
        Preset::WebVp9 => command.args(["-c:v", "libvpx-vp9", "-crf", "29", "-b:v", "0", "-deadline", "good",
            "-c:a", "libopus", "-b:a", "128k", "-f", "webm"]),
    };
    let mut child = command.arg("-y").arg(temp.path())
        .stdin(Stdio::null()).stdout(Stdio::null())
        .stderr(stderr.try_clone().map_err(|error| error.to_string())?)
        .spawn().map_err(|error| Tool::Ffmpeg.start_error(error))?;
    let status = loop {
        if cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cancelled".into());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(POLL),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.to_string());
            }
        }
    };
    if !status.success() || temp.as_file().metadata().is_ok_and(|meta| meta.len() == 0) {
        use std::io::{Seek, SeekFrom};
        let _ = stderr.seek(SeekFrom::Start(0));
        let mut details = Vec::new();
        let _ = stderr.take(4096).read_to_end(&mut details);
        let detail = String::from_utf8_lossy(&details);
        let reason = detail.lines().find(|line| !line.trim().is_empty())
            .unwrap_or("Check that your FFmpeg build supports this codec.");
        return Err(format!("Couldn’t render the clip: {reason}"));
    }
    if cancelled() {
        return Err("cancelled".into());
    }
    let saved = if overwrite {
        if crate::export::same_original(&path, &destination) {
            return Err("Choose a different file to preserve the video original.".into());
        }
        temp.persist(destination)
    } else {
        temp.persist_noclobber(destination)
    };
    match saved {
        Ok(_) => Ok(true),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(format!("Couldn’t save the new clip ({error}).")),
    }
}

fn output_file(destination: &Path) -> Result<tempfile::NamedTempFile, String> {
    if destination.exists() {
        return Err("A file with this name already exists. Choose a different name.".into());
    }
    let folder = destination.parent().ok_or("Choose a folder for the new file.")?;
    tempfile::NamedTempFile::new_in(folder).map_err(|e| format!("Couldn't create a file in this folder ({e})."))
}

fn commit_output(temp: tempfile::NamedTempFile, destination: &Path) -> Result<(), String> {
    temp.persist_noclobber(destination).map(|_| ()).map_err(|e| format!("Couldn't save the new file ({e})."))
}

pub(crate) struct Frame {
    pub ms: u64,
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct Stream {
    pub frame: Option<Frame>,
    pub ended: bool,
}

pub(crate) struct Playback {
    pub stream: Arc<Mutex<Stream>>,
    decoder: Child,
    audio: Option<Child>,
    cancel: Arc<AtomicBool>,
    _filter: Filter,
}

impl Playback {
    pub(crate) fn start(path: &Path, info: Info, start_ms: u64, end_ms: u64, grade: Grade) -> Result<Self, String> {
        if start_ms >= end_ms {
            return Err("There is no video to play in this range.".into());
        }
        let scale = PLAY_EDGE as f64 / info.width.max(info.height) as f64;
        let dimension = |n| (n as f64 * scale.min(1.0)).round().max(1.0) as u32;
        let (width, height) = (dimension(info.width), dimension(info.height));
        let filter = Filter::new(grade)?;
        let mut command = ffmpeg()?;
        input(&mut command, path, start_ms)?;
        filter.apply(&mut command, &format!("scale={width}:{height},fps={PLAY_FPS}"));
        command.args(["-t", &timestamp(end_ms - start_ms), "-map", "0:V:0",
            "-pix_fmt", "bgra",
            "-threads:v", "1", "-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped());
        let mut decoder = command.spawn().map_err(|error| Tool::Ffmpeg.start_error(error))?;
        let mut from = decoder.stdout.take().expect("decoder stdout is piped");
        let stream = Arc::new(Mutex::new(Stream::default()));
        let cancel = Arc::new(AtomicBool::new(false));
        let player = Self { stream: stream.clone(), decoder, audio: None, cancel: cancel.clone(), _filter: filter };
        std::thread::Builder::new().name("laika-video".into()).spawn(move || {
            let mut start = None;
            let mut index = 0;
            while !cancel.load(Ordering::Relaxed) {
                let mut bgra = vec![0u8; width as usize * height as usize * 4];
                if from.read_exact(&mut bgra).is_err() {
                    break;
                }
                let delay = Duration::from_millis(index * 1000 / PLAY_FPS);
                let origin = *start.get_or_insert_with(Instant::now);
                if let Some(wait) = delay.checked_sub(origin.elapsed()) {
                    std::thread::sleep(wait);
                }
                let ms = start_ms + delay.as_millis() as u64;
                if ms >= end_ms {
                    break;
                }
                stream.lock().unwrap_or_else(|e| e.into_inner()).frame = Some(Frame { ms, width, height, bgra });
                index += 1;
            }
            stream.lock().unwrap_or_else(|e| e.into_inner()).ended = true;
        }).map_err(|e| format!("Couldn't start video playback ({e})."))?;
        Ok(player)
    }

    pub(crate) fn start_audio(&mut self, path: &Path, start_ms: u64, end_ms: u64) {
        if start_ms >= end_ms {
            return;
        }
        let Ok(path) = local_file(path) else { return };
        let Ok(mut command) = Tool::Ffplay.command() else { return };
        self.audio = command.args(["-v", "error", "-nostats", "-nodisp", "-autoexit", "-vn", "-sn",
            "-protocol_whitelist", "file", "-format_whitelist", CONTAINERS,
            "-ss", &timestamp(start_ms), "-t", &timestamp(end_ms - start_ms), "-i"])
            .arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok();
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.decoder.kill();
        let _ = self.decoder.wait();
        if let Some(mut audio) = self.audio.take() {
            let _ = audio.kill();
            let _ = audio.wait();
        }
    }
}

#[cfg(test)]
pub(crate) fn test_clip(path: &Path) -> bool {
    let Ok(mut command) = ffmpeg() else { return false };
    let output = command.args(["-f", "lavfi", "-i", "testsrc2=size=160x90:rate=24:duration=3",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=3", "-c:v", "libx264", "-threads:v", "1",
        "-pix_fmt", "yuv420p", "-c:a", "aac"]).arg(path).output();
    match output {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => panic!("couldn't start FFmpeg: {error}"),
        Ok(output) => {
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::{Catalog, Origin},
        export::{self, ExportSettings, Item, Progress},
        video::Edit,
    };

    #[test]
    fn graded_clip_matches_preview_and_keeps_audio_in_mixed_export() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("Original.mov");
        if !test_clip(&source) {
            eprintln!("Skipped because FFmpeg isn't installed.");
            return;
        }
        let original = std::fs::read(&source).unwrap();
        let (info, _) = probe(&source).unwrap();
        let mut grade = Grade::default();
        grade.set(0, 22.0);
        grade.set(1, -12.0);
        grade.set(2, 0.6);
        grade.set(3, 15.0);
        grade.set(4, -15.0);
        grade.profile = "warm-matte";
        let trim = 500..1750;
        let preview = preview_frame(&source, trim.start, grade).unwrap();
        let before = preview_frame(&source, trim.start, Grade::default()).unwrap();
        let difference = |a: &SourceImage, b: &SourceImage| {
            assert_eq!((a.width, a.height), (b.width, b.height));
            a.rgb.iter().zip(&b.rgb).map(|(&a, &b)| a.abs_diff(b) as f64).sum::<f64>() / a.rgb.len() as f64
        };
        assert!(difference(&preview, &before) > 12.0);
        let catalog = Catalog::sample();
        let mut clip = catalog.photos()[0].clone();
        clip.name = "Clip.mov".into();
        clip.origin = Origin::File { path: source.clone() };
        clip.exif.video = Some(info);
        clip.clip_edit = Edit { grade, trim: Some([trim.start, trim.end]), ..Default::default() };
        let still = &catalog.photos()[1];
        let settings = ExportSettings {
            folder: dir.path().join("Mixed"),
            video_preset: Some(Preset::HdH264),
            ..Default::default()
        };
        let report = export::run(&settings, &[Item::of(still), Item::of(&clip)], &Progress::default());
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.written.len(), 2);
        assert_eq!(report.written[0].extension().unwrap(), "jpg");
        let path = &report.written[1];
        assert_eq!(path.extension().unwrap(), "mp4");
        let (encoded, _) = probe(path).unwrap();
        assert!(encoded.audio && encoded.duration_ms.abs_diff(trim.end - trim.start) < 90, "{encoded:?}");
        let decoded = preview_frame(path, 0, Grade::default()).unwrap();
        let delta = difference(&preview, &decoded);
        assert!(delta < 8.0, "mean RGB difference {delta}");
        assert_eq!(std::fs::read(&source).unwrap(), original);
        let cancelled = dir.path().join("Cancelled.mp4");
        assert_eq!(
            render_clip(&source, trim, grade, Preset::FullH264, &cancelled, false, &AtomicBool::new(true)),
            Err("cancelled".into()),
        );
        assert!(!cancelled.exists());
    }
}
