//! Reuse the running desktop window when the file manager launches Laika with paths.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions, TryLockError};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::channel::mpsc::UnboundedSender;

const MAX_REQUEST: usize = 64 * 1024;

pub(crate) fn argument_paths() -> Vec<PathBuf> {
    // Desktop entries pass paths after "--". Keep the filesystem's encoding.
    let mut paths_only = false;
    std::env::args_os()
        .skip(1)
        .filter_map(|arg| {
            if !paths_only && arg == "--" {
                paths_only = true;
                return None;
            }
            (paths_only || !arg.as_encoded_bytes().starts_with(b"-")).then(|| arg.into())
        })
        .collect()
}

/// Returns true when the running app received the launch request.
pub(crate) fn forward_or_listen(
    paths: &[PathBuf],
    opened: &UnboundedSender<Vec<PathBuf>>,
) -> io::Result<bool> {
    // Explicit catalog launches have their own window and catalog lock.
    if crate::app_paths::catalog_override().is_some() {
        return Ok(false);
    }
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
    else {
        return Ok(false);
    };
    let runtime = if Path::new("/.flatpak-info").is_file() {
        runtime.join("app/dev.laika.app")
    } else {
        runtime
    };
    let meta = fs::symlink_metadata(&runtime)?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != fs::metadata("/proc/self")?.uid()
    {
        return Ok(false);
    }

    let address = runtime.join("dev.laika.app-open.sock");
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(runtime.join("dev.laika.app-open.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return forward(paths, &address),
        Err(TryLockError::Error(error)) => return Err(error),
    }

    // Holding the lock lets a fresh instance replace a socket left by the last exit.
    match fs::symlink_metadata(&address) {
        Ok(meta) if meta.file_type().is_socket() => fs::remove_file(&address)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Laika's socket path is occupied",
            ));
        }
        Err(error) => return Err(error),
    }
    let socket = UnixDatagram::bind(address)?;
    let opened = opened.clone();
    std::thread::Builder::new()
        .name("laika-desktop-open".into())
        .spawn(move || {
            let _lock = lock;
            let mut buffer = vec![0; MAX_REQUEST];
            while let Ok(len) = socket.recv(&mut buffer) {
                if let Some(paths) = request_paths(&buffer[..len])
                    && opened.unbounded_send(paths).is_err()
                {
                    break;
                }
            }
        })?;
    Ok(false)
}

fn forward(paths: &[PathBuf], address: &Path) -> io::Result<bool> {
    if paths.is_empty() {
        return Ok(false);
    }
    let mut request = Vec::new();
    for path in paths {
        request.extend(std::path::absolute(path)?.as_os_str().as_bytes());
        request.push(0);
    }
    if request.len() >= MAX_REQUEST {
        return Ok(false);
    }
    let client = UnixDatagram::unbound()?;
    client.set_nonblocking(true)?;
    for _ in 0..20 {
        match client.send_to(&request, address) {
            Ok(len) => return Ok(len == request.len()),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::WouldBlock
                ) =>
            {
                // The owning process may still be binding its socket.
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

fn request_paths(request: &[u8]) -> Option<Vec<PathBuf>> {
    if request.len() >= MAX_REQUEST {
        return None;
    }
    request
        .strip_suffix(&[0])?
        .split(|byte| *byte == 0)
        .map(|path| {
            let path = PathBuf::from(OsStr::from_bytes(path));
            path.is_absolute().then_some(path)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_request_preserves_path_bytes_and_groups() {
        let directory = tempfile::tempdir().unwrap();
        let address = directory.path().join("open.sock");
        let listener = UnixDatagram::bind(&address).unwrap();
        listener
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let paths = vec![
            PathBuf::from("/path/one photo.nef"),
            PathBuf::from(OsStr::from_bytes(b"/path/\xff.jpg")),
        ];
        assert!(forward(&paths, &address).unwrap());
        let mut buffer = [0; 1024];
        let count = listener.recv(&mut buffer).unwrap();
        assert_eq!(request_paths(&buffer[..count]), Some(paths));
        assert!(request_paths(b"relative\0").is_none());
        assert!(request_paths(b"/truncated").is_none());
    }
}
