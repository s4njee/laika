//! Names and actions for the desktop file manager.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const AVAILABLE: bool = cfg!(any(target_os = "macos", target_os = "linux"));

#[cfg(target_os = "macos")]
pub const LABEL: &str = "Show in Finder";
#[cfg(target_os = "linux")]
pub const LABEL: &str = "Show in Files";
#[cfg(target_os = "windows")]
pub const LABEL: &str = "Show in Explorer";
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub const LABEL: &str = "Show in File Manager";

#[cfg(target_os = "macos")]
pub const SYSTEM_DISK: &str = "This Mac";
#[cfg(not(target_os = "macos"))]
pub const SYSTEM_DISK: &str = "File System";

pub fn show(paths: &[PathBuf], select: bool) -> io::Result<()> {
    let Some(path) = paths.first() else { return Ok(()) };
    if cfg!(test) || !AVAILABLE {
        return Ok(());
    }
    let command = command(path, paths, select)?;
    let mut child = launch(command)?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn launch(mut command: Command) -> io::Result<std::process::Child> {
    let result = command.spawn();
    #[cfg(target_os = "linux")]
    if result.as_ref().is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
        return Command::new("gio").arg("open").args(command.get_args()).spawn();
    }
    result
}

#[cfg(target_os = "macos")]
fn command(_: &Path, paths: &[PathBuf], select: bool) -> io::Result<Command> {
    let mut command = Command::new("/usr/bin/open");
    if select {
        command.arg("-R");
    }
    for path in paths.iter().take(50) {
        command.arg(std::path::absolute(path)?);
    }
    Ok(command)
}

#[cfg(not(target_os = "macos"))]
fn command(path: &Path, _: &[PathBuf], select: bool) -> io::Result<Command> {
    let path = std::path::absolute(path)?;
    let folder = if select { path.parent().unwrap_or(&path) } else { &path };
    let mut command = Command::new("xdg-open");
    command.arg(folder);
    Ok(command)
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn photo_location_uses_the_platform_file_manager() {
        let files = [PathBuf::from("/photos/My shoot/a.jpg"), PathBuf::from("/photos/My shoot/b.jpg")];
        let reveal = command(&files[0], &files, true).unwrap();
        let arguments: Vec<_> = reveal.get_args().collect();
        if cfg!(target_os = "macos") {
            assert_eq!(LABEL, "Show in Finder");
            assert_eq!(reveal.get_program(), "/usr/bin/open");
            assert_eq!(arguments, [OsStr::new("-R"), files[0].as_os_str(), files[1].as_os_str()]);
        } else {
            assert_eq!(LABEL, "Show in Files");
            assert_eq!(reveal.get_program(), "xdg-open");
            assert_eq!(arguments, [OsStr::new("/photos/My shoot")]);
        }
    }
}
