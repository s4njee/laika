//! Generate the download tables without building Laika or querying the network.

use std::{env, fmt::Write, fs};

#[allow(dead_code)]
#[path = "../src/host.rs"]
mod host;

use host::{DesktopPlatform, RawDecoder};

const BEGIN: &str = "<!-- BEGIN GENERATED DOWNLOADS -->";
const END: &str = "<!-- END GENERATED DOWNLOADS -->";
const NOTES: &str = "docs/release-notes.md";
const RELEASES: &str = "https://github.com/s4njee/laika/releases";
// Tag linked by the README download table.
const README_TAG: &str = "v0.3.0";

const APPLE_RAW: &str = "https://support.apple.com/en-us/120534";
const APPLE_RAW_TAHOE: &str = "https://support.apple.com/en-us/122870";
const APPLE_RAW_27: &str = "https://support.apple.com/en-us/127493";
const FLASHRAW_FORMATS: &str = "https://github.com/ybouane/flashraw/blob/b589404090c992b051dc314d5cbe638a2c177187/docs/formats.md";

const MAC: &str = "macOS 15 build baseline";
const LINUX: &str = "Ubuntu 24.04-class desktop with Vulkan";
const WINDOWS: &str = "Direct3D 11. Built on Windows Server 2025";

#[derive(Clone, Copy)]
enum Edition {
    Current,
    ArchiveV02,
    ArchiveV01,
}

struct Row {
    platform: DesktopPlatform,
    name: &'static str,
    packages: &'static [&'static str],
    requirements: &'static str,
}

const WINDOWS_ZIP: Row = Row {
    platform: DesktopPlatform::Windows,
    name: "Windows x86-64",
    packages: &["windows-x64.zip"],
    requirements: WINDOWS,
};

const CURRENT: &[Row] = &[
    Row {
        platform: DesktopPlatform::MacOs,
        name: "Mac with Apple Silicon or Intel",
        packages: &["macos-universal.dmg"],
        requirements: MAC,
    },
    Row {
        platform: DesktopPlatform::Linux,
        name: "Linux x86-64",
        packages: &["linux-x64.AppImage", "linux-x64.tar.gz"],
        requirements: "Ubuntu 24.04-class desktop with Vulkan. FUSE for AppImage",
    },
    WINDOWS_ZIP,
];

const V02: &[Row] = &[
    Row {
        platform: DesktopPlatform::MacOs,
        name: "Mac with Apple Silicon",
        packages: &["macos-arm64.zip"],
        requirements: MAC,
    },
    Row {
        platform: DesktopPlatform::MacOs,
        name: "Mac with Intel",
        packages: &["macos-x64.zip"],
        requirements: MAC,
    },
    Row {
        platform: DesktopPlatform::Linux,
        name: "Linux x86-64",
        packages: &["linux-x64.tar.gz"],
        requirements: LINUX,
    },
    WINDOWS_ZIP,
];

const V01: &[Row] = &[Row {
    platform: DesktopPlatform::MacOs,
    name: "Mac with Apple Silicon",
    packages: &["macos-arm64.dmg", "macos-arm64.zip"],
    requirements: MAC,
}];

impl Edition {
    fn rows(self) -> &'static [Row] {
        match self {
            Self::Current => CURRENT,
            Self::ArchiveV02 => V02,
            Self::ArchiveV01 => V01,
        }
    }
}

fn historical(tag: &str) -> Option<(Edition, &str)> {
    match tag {
        "v0.3.0" => Some((Edition::Current, &tag[1..])),
        "v0.2.0" | "v0.2.0-preview.1" => Some((Edition::ArchiveV02, &tag[1..])),
        "v0.1" | "v0.1.1" => Some((Edition::ArchiveV01, &tag[1..])),
        "nightly" => Some((Edition::ArchiveV01, "0.1.1-nightly.20260917.78e3150")),
        _ => None,
    }
}

fn version(tag: &str) -> Result<&str, String> {
    let version = tag
        .strip_prefix('v')
        .ok_or("Expected a release tag beginning with v")?;
    let core = version.split('-').next().unwrap_or_default();
    let numbers: Vec<_> = core.split('.').collect();
    if numbers.len() != 3
        || numbers
            .iter()
            .any(|n| n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()))
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
    {
        return Err(format!("Invalid release tag {tag:?}"));
    }
    Ok(version)
}

fn filename(version: &str, suffix: &str) -> String {
    format!("Laika-{version}-{suffix}")
}

fn raw(decoder: Option<RawDecoder>) -> String {
    match decoder {
        None => "Unavailable in this release".into(),
        Some(RawDecoder::CoreImage) => format!(
            "Core Image. Check your camera in Apple’s lists for [macOS 15]({APPLE_RAW}), [26]({APPLE_RAW_TAHOE}) or [27]({APPLE_RAW_27})."
        ),
        Some(RawDecoder::FlashRaw) => format!(
            "FlashRaw for formats such as NEF, CR2, CR3, ARW, RAF, ORF, RW2 and DNG. Check the [format and capture-mode list]({FLASHRAW_FORMATS})."
        ),
    }
}

fn capabilities(edition: Edition, platform: DesktopPlatform) -> (String, String) {
    let raster = "JPEG, PNG, TIFF";
    let caps = match edition {
        Edition::ArchiveV01 => {
            return (
                "Rawler 0.8.0. Check the [camera database](https://github.com/dnglab/dnglab/tree/v0.8.0/rawler/data/cameras) for your model.".into(),
                format!("{raster}, Apple Photos integration and XMP sidecars"),
            );
        }
        Edition::ArchiveV02 => host::v02_download_capabilities(platform),
        Edition::Current => host::desktop_capabilities(platform),
    };
    let mut extras = vec![raster];
    for (available, label) in [
        (caps.heic, "HEIC"),
        (caps.apple_photos, "Apple Photos import"),
        (caps.xmp, "XMP read/write"),
        (caps.trash, "Trash"),
        (
            caps.vision_masks,
            "Subject and People masks where Vision is available",
        ),
        (caps.display_profiles, "display profiles"),
        (caps.text_watermarks, "text watermarks"),
        (caps.camera_cards, "camera cards"),
    ] {
        if available {
            extras.push(label);
        }
    }
    (raw(caps.raw), extras.join(", "))
}

fn table(edition: Edition, release: Option<(&str, &str)>) -> String {
    let mut table = String::from(concat!(
        "### Which download?\n\n",
        "| Platform | Download | System requirements | Camera RAW | Other capabilities |\n",
        "| --- | --- | --- | --- | --- |\n",
    ));
    for row in edition.rows() {
        let downloads = row
            .packages
            .iter()
            .map(|suffix| match release {
                Some((tag, version)) => {
                    let name = filename(version, suffix);
                    format!("[`{name}`]({RELEASES}/download/{tag}/{name})")
                }
                None => format!("`*-{suffix}`"),
            })
            .collect::<Vec<_>>()
            .join("<br>");
        let (raw, extra) = capabilities(edition, row.platform);
        writeln!(
            table,
            "| {} | {downloads} | {} | {raw} | {extra} |",
            row.name, row.requirements
        )
        .unwrap();
    }
    if matches!(edition, Edition::ArchiveV01) {
        table.push_str("\nThe minimum macOS version is unverified.\n");
    } else {
        table.push_str("\nMinimum macOS and Windows versions are unverified.\n");
        table.push_str("\nSky and Object masks are available on all three platforms.\n");
    }
    table
}

fn replace_table(document: &str, table: &str) -> Result<String, String> {
    let (before, rest) = document
        .split_once(BEGIN)
        .ok_or("Missing download table start marker")?;
    let (_, after) = rest
        .split_once(END)
        .ok_or("Missing download table end marker")?;
    if rest.contains(BEGIN) || after.contains(END) || before.contains(END) {
        return Err("Expected a single download table".into());
    }
    Ok(format!("{before}{BEGIN}\n{table}{END}{after}"))
}

fn read(path: &str) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))
}

fn sync_tables(write: bool) -> Result<(), String> {
    let (edition, version) =
        historical(README_TAG).ok_or("The README needs a published download record")?;
    let published = format!(
        "**[Download Laika {version}]({RELEASES}/tag/{README_TAG})**\n\n{}",
        table(edition, Some((README_TAG, version))),
    );
    for (path, table) in [
        ("README.md", published),
        (NOTES, table(Edition::Current, None)),
    ] {
        let current = read(path)?;
        let updated = replace_table(&current, &table)?;
        if updated == current {
            continue;
        }
        if write {
            fs::write(path, updated).map_err(|error| format!("{path}: {error}"))?;
        } else {
            return Err(format!(
                "{path} has a stale download table. Run target/release-downloads --write and commit the result."
            ));
        }
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [flag] if flag == "--write" => sync_tables(true),
        [flag] if flag == "--check" => sync_tables(false),
        [flag, tag] if flag == "--packages" => {
            let version = version(tag)?;
            for suffix in CURRENT.iter().flat_map(|row| row.packages) {
                println!("{}", filename(version, suffix));
            }
            Ok(())
        }
        [flag, tag] if flag == "--notes" => {
            let version = version(tag)?;
            let notes = replace_table(&read(NOTES)?, &table(Edition::Current, Some((tag, version))))?;
            print!("{notes}");
            Ok(())
        }
        [flag, tag] if flag == "--archive" => {
            let (edition, version) = historical(tag).ok_or_else(|| format!("No archive record for {tag}"))?;
            print!("{}", table(edition, Some((tag, version))));
            Ok(())
        }
        _ => Err("Usage: release-downloads --check | --write | --packages TAG | --notes TAG | --archive TAG".into()),
    }
}

fn main() -> std::process::ExitCode {
    if let Err(error) = run() {
        eprintln!("{error}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
