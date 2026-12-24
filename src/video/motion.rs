//! Locate and extract the video resource of a Motion Photo without changing the still.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    ops::Range,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::ingest::{FileInfo, Imported, hash_file};

const CAMERA: &str = "http://ns.google.com/photos/1.0/camera/";
const CONTAINER: &str = "http://ns.google.com/photos/1.0/container/";
const ITEM: &str = "http://ns.google.com/photos/1.0/container/item/";
const MAX_CLIP: u64 = 256 * 1024 * 1024;

fn jpeg_resource(xml: &[u8], size: u64) -> Option<Range<u64>> {
    let doc = roxmltree::Document::parse(std::str::from_utf8(xml).ok()?).ok()?;
    let setting = |name| {
        doc.descendants().find_map(|node| {
            node.attribute((CAMERA, name)).or_else(|| {
                node.has_tag_name((CAMERA, name))
                    .then(|| node.text())
                    .flatten()
            })
        })
    };
    let bytes: u64 = match setting("MotionPhoto").map(str::trim) {
        Some("1") => {
            let mut clips = doc.descendants().filter(|node| {
                node.has_tag_name((CONTAINER, "Item"))
                    && node
                        .ancestors()
                        .any(|parent| parent.has_tag_name((CONTAINER, "Directory")))
                    && node.attribute((ITEM, "Semantic")) == Some("MotionPhoto")
            });
            let clip = clips.next()?;
            if clips.next().is_some()
                || !matches!(
                    clip.attribute((ITEM, "Mime"))?,
                    "video/mp4" | "video/quicktime"
                )
            {
                return None;
            }
            clip.attribute((ITEM, "Length"))?.parse().ok()?
        }
        None if setting("MicroVideo").map(str::trim) == Some("1") => {
            setting("MicroVideoOffset")?.trim().parse().ok()?
        }
        _ => return None,
    };
    let start = size.checked_sub(bytes)?;
    (bytes >= 16 && bytes <= MAX_CLIP && start > 16).then_some(start..size)
}

fn bmff_resource(file: &mut File, len: u64) -> Option<Range<u64>> {
    let mut position = 0u64;
    for _ in 0..4096 {
        if len.checked_sub(position)? < 8 {
            return None;
        }
        file.seek(SeekFrom::Start(position)).ok()?;
        let mut header = [0; 8];
        file.read_exact(&mut header).ok()?;
        let length = u32::from_be_bytes(header[..4].try_into().ok()?);
        let (length, header_length) = match length {
            0 => return None,
            1 => {
                let mut extended = [0; 8];
                file.read_exact(&mut extended).ok()?;
                (u64::from_be_bytes(extended), 16)
            }
            length => (u64::from(length), 8),
        };
        let end = position.checked_add(length)?;
        if length < header_length || end > len || position == 0 && &header[4..] != b"ftyp" {
            return None;
        }
        if &header[4..] == b"mpvd" {
            let bytes = length - header_length;
            return (end == len && (16..=MAX_CLIP).contains(&bytes))
                .then_some(position + header_length..end);
        }
        position = end;
    }
    None
}

fn resource(path: &Path, file: &mut File) -> Option<(Range<u64>, &'static str)> {
    let suffix = path.extension()?.to_str()?.to_ascii_lowercase();
    let size = file.metadata().ok()?.len();
    let range = match suffix.as_str() {
        "jpeg" | "jpg" => {
            let embedded = crate::imaging::metadata_file::read(path).ok()?;
            jpeg_resource(&embedded.xmp?, size)?
        }
        "heic" | "heif" | "avif" => bmff_resource(file, size)?,
        _ => return None,
    };
    // The offset must point to a real local MP4/MOV header before we hand it to a decoder.
    file.seek(SeekFrom::Start(range.start)).ok()?;
    let mut header = [0; 12];
    file.read_exact(&mut header).ok()?;
    let header_size = u64::from(u32::from_be_bytes(header[..4].try_into().ok()?));
    let extension = if &header[8..] == b"qt  " { "mov" } else { "mp4" };
    (&header[4..8] == b"ftyp" && (16..=range.end - range.start).contains(&header_size))
        .then_some((range, extension))
}

pub(crate) fn extract(
    still: &Imported,
    directory: &Path,
    cancel: &AtomicBool,
) -> Result<Option<Imported>, String> {
    if still.info.exif.video.is_some()
        || !still
            .path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ["jpg", "jpeg", "heic", "heif", "avif"]
                    .iter()
                    .any(|kind| ext.eq_ignore_ascii_case(kind))
            })
    {
        return Ok(None);
    }
    let mut input = File::open(&still.path).map_err(|error| error.to_string())?;
    let Some((range, extension)) = resource(&still.path, &mut input) else {
        return Ok(None);
    };
    let size = range.end - range.start;
    let copy = || -> io::Result<tempfile::NamedTempFile> {
        std::fs::create_dir_all(directory)?;
        let mut output = tempfile::Builder::new()
            .suffix(&format!(".{extension}"))
            .tempfile_in(directory)?;
        input.seek(SeekFrom::Start(range.start))?;
        let mut stream = input.take(size);
        let mut buffer = [0u8; 64 * 1024];
        while stream.limit() != 0 {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "Cancelled"));
            }
            let read = stream.read(&mut buffer)?;
            if read == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Motion Photo video is truncated",
                ));
            }
            output.write_all(&buffer[..read])?;
        }
        output.as_file().sync_all()?;
        Ok(output)
    };
    let mut staged = copy().map_err(|error| error.to_string())?;
    let (info, _) = super::probe(staged.path())?;
    let hash = hash_file(staged.path(), cancel).map_err(|error| error.to_string())?;
    let stem = still.path.file_stem().unwrap_or_default().to_string_lossy();
    let preferred = directory.join(format!("{stem}-motion.{extension}"));
    let path = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let path = crate::ingest::unique(&preferred);
        match staged.persist_noclobber(&path) {
            Ok(_) => break path,
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => staged = error.file,
            Err(error) => return Err(error.to_string()),
        }
    };
    let exif = crate::catalog::Exif {
        dimensions: format!("{} × {}", info.width, info.height),
        video: Some(info),
        ..Default::default()
    };
    Ok(Some(Imported {
        source: path.clone(),
        path,
        size,
        hash,
        info: FileInfo {
            as_shot: None,
            capture_time: still.info.capture_time,
            exif,
            xmp: None,
        },
        created: true,
        sidecar: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tagged_motion_photo_extraction_preserves_the_original_and_video() {
        let temp = tempfile::tempdir().unwrap();
        let clip = temp.path().join("input.mp4");
        if !crate::video::test_clip(&clip) {
            return;
        }
        let movie = std::fs::read(&clip).unwrap();
        let path = temp.path().join("Motion.jpg");
        image::RgbImage::from_pixel(64, 48, image::Rgb([172, 105, 71]))
            .save(&path)
            .unwrap();
        let xmp = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:C="{CAMERA}" xmlns:D="{CONTAINER}" xmlns:I="{ITEM}" C:MotionPhoto="1">
   <D:Directory><rdf:Seq>
    <rdf:li rdf:parseType="Resource"><D:Item I:Mime="image/jpeg" I:Semantic="Primary"/></rdf:li>
    <rdf:li rdf:parseType="Resource"><D:Item I:Mime="video/mp4" I:Semantic="MotionPhoto" I:Length="{}"/></rdf:li>
   </rdf:Seq></D:Directory>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#,
            movie.len()
        );
        crate::imaging::metadata_file::write_xmp(&path, xmp.as_bytes()).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&movie)
            .unwrap();
        let original = std::fs::read(&path).unwrap();
        let input = Imported {
            source: path.clone(),
            path: path.clone(),
            size: original.len() as u64,
            hash: String::new(),
            info: crate::ingest::probe(&path).unwrap(),
            created: false,
            sidecar: None,
        };
        let directory = temp.path().join("Copies");
        let cancel = AtomicBool::new(false);
        let motion = extract(&input, &directory, &cancel).unwrap().unwrap();
        assert!(motion.info.exif.video.unwrap().audio);
        assert_eq!(std::fs::read(&motion.path).unwrap(), movie);
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(
            jpeg_resource(
                xmp.replace("MotionPhoto=\"1\"", "MotionPhoto=\"0\"")
                    .as_bytes(),
                input.size
            ),
            None
        );

        let bmff = temp.path().join("Motion.avif");
        let mut file = File::create(&bmff).unwrap();
        file.write_all(b"\0\0\0\x10ftypavif\0\0\0\0").unwrap();
        file.write_all(&((movie.len() + 8) as u32).to_be_bytes())
            .unwrap();
        file.write_all(b"mpvd").unwrap();
        file.write_all(&movie).unwrap();
        drop(file);
        let mut file = File::open(&bmff).unwrap();
        assert_eq!(
            resource(&bmff, &mut file).unwrap(),
            (24..24 + movie.len() as u64, "mp4")
        );
    }
}
