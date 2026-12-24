//! Resolve the video executables used by both the startup check and media I/O.

use std::{
    ffi::OsString,
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::RwLock,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tool {
    Ffmpeg,
    Ffprobe,
    Ffplay,
}

impl Tool {
    pub(super) const ALL: [Self; 3] = [Self::Ffmpeg, Self::Ffprobe, Self::Ffplay];

    fn name(self) -> &'static str {
        match self {
            Self::Ffmpeg => "ffmpeg",
            Self::Ffprobe => "ffprobe",
            Self::Ffplay => "ffplay",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Ffmpeg => "FFmpeg",
            Self::Ffprobe => "FFprobe",
            Self::Ffplay => "FFplay",
        }
    }

    pub(super) fn command(self) -> Result<Command, String> {
        let selected = SELECTED.read().unwrap_or_else(|error| error.into_inner());
        Binaries::for_path(selected.clone()).command(self)
    }

    pub(super) fn start_error(self, error: io::Error) -> String {
        if error.kind() == io::ErrorKind::NotFound {
            return match self {
                Self::Ffmpeg => {
                    "FFmpeg is missing, so install it or choose the executable in Settings → Files."
                        .into()
                }
                Self::Ffprobe => {
                    "FFprobe is missing, so install it alongside FFmpeg to import video.".into()
                }
                Self::Ffplay => {
                    "FFplay is missing, so install it alongside FFmpeg to hear clip audio.".into()
                }
            };
        }
        format!(
            "Couldn’t run {} ({error}). Check the FFmpeg location in Settings → Files.",
            self.label()
        )
    }
}

static SELECTED: RwLock<Option<PathBuf>> = RwLock::new(None);

pub(crate) fn configure(prefs: &crate::settings::Prefs) {
    *SELECTED.write().unwrap_or_else(|error| error.into_inner()) =
        prefs.get(&crate::settings::FFMPEG_BINARY).clone();
}

pub(super) struct Binaries {
    selected: Option<PathBuf>,
    search: Vec<PathBuf>,
}

impl Binaries {
    pub(super) fn for_path(selected: Option<PathBuf>) -> Self {
        // Finder-launched apps do not get package-manager directories from a login shell.
        #[cfg(target_os = "macos")]
        let prefixes = ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"];
        #[cfg(target_os = "linux")]
        let prefixes: [&str; 0] = [];
        let path = std::env::var_os("PATH").unwrap_or_else(|| OsString::from("/usr/bin:/bin"));
        let search = prefixes
            .iter()
            .map(PathBuf::from)
            .chain(std::env::split_paths(&path).filter_map(|dir| {
                if dir.as_os_str().is_empty() {
                    std::env::current_dir().ok()
                } else {
                    std::path::absolute(dir).ok()
                }
            }))
            .collect();
        Self { selected, search }
    }

    fn resolve(&self, tool: Tool) -> Option<PathBuf> {
        if let Some(selected) = &self.selected {
            if tool == Tool::Ffmpeg {
                return Some(selected.clone());
            }
            if let Some(parent) = selected.parent() {
                let sibling = parent.join(tool.name());
                if executable(&sibling) {
                    return Some(sibling);
                }
            }
        }
        self.search
            .iter()
            .map(|folder| folder.join(tool.name()))
            .find(|path| executable(path))
    }

    fn command(&self, tool: Tool) -> Result<Command, String> {
        let path = self
            .resolve(tool)
            .ok_or_else(|| tool.start_error(io::ErrorKind::NotFound.into()))?;
        if !path.is_absolute() {
            return Err("Choose an absolute FFmpeg executable path in Settings → Files.".into());
        }
        Ok(Command::new(path))
    }

    pub(super) fn check(&self, tool: Tool) -> Check {
        let Some(path) = self.resolve(tool) else {
            return Check::Missing;
        };
        if !path.is_absolute() {
            return Check::Unusable;
        }
        let result = version(&path, tool);
        match result {
            Ok(true) => Check::Ready,
            Err(error) if error.kind() == io::ErrorKind::NotFound && !path.exists() => {
                Check::Missing
            }
            _ => Check::Unusable,
        }
    }
}

fn executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Check {
    Ready,
    Missing,
    Unusable,
}

fn version(path: &Path, tool: Tool) -> io::Result<bool> {
    // A file avoids a pipe deadlock if a third-party build prints a long configuration.
    let mut stdout = tempfile::tempfile()?;
    let mut child = Command::new(path)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(stdout.try_clone()?)
        .stderr(Stdio::null())
        .spawn()?;
    let until = Instant::now() + Duration::from_secs(2);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(15)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return result.map(|_| false);
            }
        }
    };
    stdout.seek(SeekFrom::Start(0))?;
    let mut header = Vec::new();
    stdout.take(128).read_to_end(&mut header)?;
    let expected = format!("{} version ", tool.name());
    Ok(status.success() && header.starts_with(expected.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn executable_script(path: &Path, script: &str) {
        std::fs::write(path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn ffmpeg_discovery_checks_identity_and_uses_the_selected_siblings() {
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join("system");
        let custom = home.path().join("chosen");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&custom).unwrap();
        let mut binaries = Binaries {
            selected: None,
            search: vec![bin.clone()],
        };
        assert_eq!(binaries.check(Tool::Ffmpeg), Check::Missing);
        executable_script(&bin.join("ffmpeg"), "printf 'ffmpeg version test-build\\n'");
        executable_script(
            &bin.join("ffprobe"),
            "printf 'ffprobe version test-build\\n'",
        );
        assert_eq!(binaries.check(Tool::Ffmpeg), Check::Ready);
        assert_eq!(binaries.check(Tool::Ffplay), Check::Missing);

        binaries.selected = Some(custom.join("Chosen FFmpeg"));
        assert_eq!(binaries.check(Tool::Ffmpeg), Check::Missing);
        executable_script(
            binaries.selected.as_ref().unwrap(),
            "printf 'other version 1\\n'",
        );
        assert_eq!(binaries.check(Tool::Ffmpeg), Check::Unusable);
        assert_eq!(binaries.check(Tool::Ffprobe), Check::Ready);
        executable_script(
            &custom.join("ffprobe"),
            "printf 'ffprobe version chosen-build\\n'",
        );
        assert_eq!(
            binaries.command(Tool::Ffprobe).unwrap().get_program(),
            custom.join("ffprobe")
        );
        executable_script(
            binaries.selected.as_ref().unwrap(),
            "printf 'ffmpeg version chosen-build\\n'",
        );
        assert_eq!(binaries.check(Tool::Ffmpeg), Check::Ready);
    }
}
