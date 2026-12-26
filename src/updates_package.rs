//! Stage verified packages for an explicit install handoff.

use std::{
    fs::{self, DirEntry},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

use super::{Asset, Release};
use crate::network::Network;

fn cache_dir() -> PathBuf {
    crate::app_paths::cache_dir().join("updates")
}

fn is_staged_package(entry: &DirEntry) -> bool {
    let name = entry.file_name();
    name.to_str().is_some_and(|name| {
        name.starts_with("Laika-update-") && (name.ends_with(".dmg") || name.ends_with(".AppImage"))
    }) && entry.file_type().is_ok_and(|kind| kind.is_file())
}

pub(super) fn has_staged_packages() -> bool {
    fs::read_dir(cache_dir()).is_ok_and(|mut entries| {
        entries.any(|entry| entry.is_ok_and(|entry| is_staged_package(&entry)))
    })
}

pub(super) fn clear_staged_packages() -> std::io::Result<()> {
    clear_staged_in(&cache_dir())
}

fn clear_staged_in(path: &Path) -> std::io::Result<()> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        if is_staged_package(&entry)
            && let Err(error) = fs::remove_file(entry.path())
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(error);
        }
    }
    Ok(())
}

pub(super) enum Package {
    #[cfg(target_os = "macos")]
    DiskImage,
    #[cfg(target_os = "linux")]
    AppImage,
}

impl Package {
    pub(super) fn installed() -> Option<Self> {
        #[cfg(target_os = "macos")]
        {
            let binary = std::env::current_exe().ok()?;
            let macos = binary.parent()?;
            let contents = macos.parent()?;
            let bundle = contents.parent()?;
            (macos.file_name()? == "MacOS"
                && contents.file_name()? == "Contents"
                && bundle.extension()? == "app")
                .then_some(Self::DiskImage)
        }
        #[cfg(target_os = "linux")]
        {
            if !cfg!(target_arch = "x86_64") {
                return None;
            }
            let appimage = PathBuf::from(std::env::var_os("APPIMAGE")?);
            let appdir = PathBuf::from(std::env::var_os("APPDIR")?);
            let running = std::env::current_exe().ok()?;
            (appimage.is_absolute() && appimage.is_file() && running.starts_with(appdir))
                .then_some(Self::AppImage)
        }
    }

    pub(super) fn suffixes(&self) -> &'static [&'static str] {
        match self {
            #[cfg(target_os = "macos")]
            Self::DiskImage => {
                if cfg!(target_arch = "aarch64") {
                    &["-macos-universal.dmg", "-macos-arm64.dmg"]
                } else {
                    &["-macos-universal.dmg", "-macos-x64.dmg"]
                }
            }
            #[cfg(target_os = "linux")]
            Self::AppImage => &["-linux-x64.AppImage"],
        }
    }

    fn extension(&self) -> &'static str {
        match self {
            #[cfg(target_os = "macos")]
            Self::DiskImage => ".dmg",
            #[cfg(target_os = "linux")]
            Self::AppImage => ".AppImage",
        }
    }

    pub(super) fn matches(&self, asset: &Asset) -> bool {
        self.suffixes()
            .iter()
            .any(|suffix| asset.name.ends_with(suffix))
    }
}

pub(super) struct Downloaded {
    pub release: Release,
    file: tempfile::TempPath,
}

impl Downloaded {
    pub(super) fn path(&self) -> &Path {
        &self.file
    }

    pub(super) fn stage(
        network: &Network,
        release: Release,
        manual: bool,
        cache_epoch: u64,
    ) -> Result<Self, String> {
        let package = Package::installed().ok_or("This installation is updated outside Laika.")?;
        release
            .asset
            .as_ref()
            .filter(|asset| package.matches(asset))
            .ok_or("This release has no verified package for your installation.")?;
        let dir = cache_dir();
        std::fs::create_dir_all(&dir).map_err(io_message)?;
        let mut file = tempfile::Builder::new()
            .prefix("Laika-update-")
            .suffix(package.extension())
            .tempfile_in(&dir)
            .map_err(io_message)?;
        network.download_update(&release, manual, cache_epoch, file.as_file_mut())?;
        file.as_file().sync_all().map_err(io_message)?;
        #[cfg(target_os = "macos")]
        mark_downloaded(file.path())?;
        Ok(Self {
            release,
            file: file.into_temp_path(),
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn install(&self, path: PathBuf) -> Result<PathBuf, String> {
        use std::os::unix::fs::PermissionsExt;
        let mut path = path;
        if path.extension().and_then(|ext| ext.to_str()) != Some("AppImage") {
            let mut name = path.into_os_string();
            name.push(".AppImage");
            path = PathBuf::from(name);
        }
        let dir = path.parent().ok_or("Choose an AppImage location.")?;
        let mut target = tempfile::NamedTempFile::new_in(dir).map_err(io_message)?;
        self.release
            .asset
            .as_ref()
            .ok_or("The package details are missing.")?
            .copy_verified(
                std::fs::File::open(self.path()).map_err(io_message)?,
                target.as_file_mut(),
                || true,
            )?;
        target
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o700))
            .map_err(io_message)?;
        target.as_file().sync_all().map_err(io_message)?;
        target
            .persist_noclobber(&path)
            .map_err(|error| io_message(error.error))?;
        Ok(path)
    }
}

#[cfg(target_os = "macos")]
fn mark_downloaded(path: &Path) -> Result<(), String> {
    let timestamp = chrono::Utc::now().timestamp();
    let status = std::process::Command::new("/usr/bin/xattr")
        .args([
            "-w",
            "com.apple.quarantine",
            &format!("0083;{timestamp:x};Laika;"),
        ])
        .arg(path)
        .status()
        .map_err(io_message)?;
    if status.success() {
        Ok(())
    } else {
        Err("Couldn’t mark the disk image as an Internet download.".into())
    }
}

impl Asset {
    pub(crate) fn copy_verified(
        &self,
        mut input: impl Read,
        mut target: impl Write,
        allowed: impl Fn() -> bool,
    ) -> Result<(), String> {
        let hash = self
            .digest
            .strip_prefix("sha256:")
            .ok_or("The package checksum is missing.")?;
        let mut sha = Sha256::new();
        let mut bytes = 0;
        let mut block = [0; 64 * 1024];
        while allowed() {
            let read = input
                .read(&mut block)
                .map_err(|_| "Couldn’t read the update package.")?;
            if read == 0 {
                if bytes == self.size && format!("{:x}", sha.finalize()).eq_ignore_ascii_case(hash)
                {
                    return Ok(());
                }
                return Err(
                    "The update package did not match its published size and checksum.".into(),
                );
            }
            bytes += read as u64;
            if bytes > self.size {
                return Err("The update package exceeded its published size.".into());
            }
            sha.update(&block[..read]);
            target.write_all(&block[..read]).map_err(io_message)?;
        }
        Err("The update download was paused.".into())
    }
}

fn io_message(error: std::io::Error) -> String {
    format!("Couldn’t save the update package. {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_cache_clears_only_staged_packages() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("Laika-update-abcd.dmg");
        let other = dir.path().join("My AppImage.AppImage");
        let link = dir.path().join("Laika-update-link.dmg");
        fs::write(&staged, b"partial download").unwrap();
        fs::write(&other, b"existing package").unwrap();
        std::os::unix::fs::symlink(&other, &link).unwrap();
        clear_staged_in(dir.path()).unwrap();
        assert!(!staged.exists());
        assert_eq!(fs::read(other).unwrap(), b"existing package");
        assert!(link.is_symlink());
        clear_staged_in(dir.path()).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn update_cache_installs_an_executable_copy_and_keeps_existing_files() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let bytes = b"verified AppImage test payload";
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        file.write_all(bytes).unwrap();
        let package = Downloaded {
            release: Release {
                tag: "v9.0.0".into(),
                version: "9.0.0".into(),
                notes: String::new(),
                asset: Some(Asset {
                    name: "Laika-9.0.0-linux-x64.AppImage".into(),
                    size: bytes.len() as u64,
                    digest: format!("sha256:{:x}", Sha256::digest(bytes)),
                }),
            },
            file: file.into_temp_path(),
        };
        let base = dir.path().join("Laika-9.0.0");
        let installed = package.install(base.clone()).unwrap();
        assert_eq!(installed.extension().unwrap(), "AppImage");
        assert_eq!(fs::read(&installed).unwrap(), bytes);
        assert_ne!(
            fs::metadata(&installed).unwrap().permissions().mode() & 0o100,
            0
        );
        fs::write(&installed, b"keep this file").unwrap();
        assert!(package.install(base).is_err());
        assert_eq!(fs::read(installed).unwrap(), b"keep this file");
        assert_eq!(fs::read(package.path()).unwrap(), bytes);
    }
}
