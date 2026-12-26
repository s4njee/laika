//! One writable Laika session per catalog. The OS, not the recorded PID, owns the lock.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const MAGIC: &str = "Laika catalog lock\n";

/// Hold the handle until after the SQLite connection has closed. Leave the file in place so
/// two processes never end up locking different inodes at the same path across a handoff.
pub(super) struct CatalogLock(File);

impl CatalogLock {
    pub(super) fn acquire(path: &Path) -> Result<Self, String> {
        let path = lock_path(path);
        let fail = |e: io::Error| format!("Couldn't lock the catalog at {}: {e}", path.display());
        // The sidecar is deliberately neither truncated at open nor deleted at close.
        if let Ok(meta) = std::fs::symlink_metadata(&path)
            && !meta.is_file()
        {
            return Err(format!(
                "The catalog lock at {} is not a regular file.",
                path.display()
            ));
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(fail)?;
        match file.try_lock() {
            Ok(()) => {
                let old = read_marker(&file).map_err(fail)?;
                if !old.is_empty() && !old.starts_with(MAGIC) {
                    return Err(format!("The catalog lock at {} is not a Laika lock file.", path.display()));
                }
                let marker = format!("{MAGIC}{}\n{}\n", std::process::id(), hostname());
                file.rewind().map_err(fail)?;
                file.write_all(marker.as_bytes()).map_err(fail)?;
                file.set_len(marker.len() as u64).map_err(fail)?;
                Ok(Self(file))
            }
            Err(TryLockError::WouldBlock) => Err(match read_marker(&file).ok().as_deref().and_then(owner) {
                Some((pid, host)) => format!("This catalog is already open in Laika (process {pid} on {host}). Close that window before opening it here, or choose another catalog."),
                None => "This catalog is already open in Laika. Close that window before opening it here, or choose another catalog.".into(),
            }),
            Err(TryLockError::Error(e)) => Err(fail(e)),
        }
    }
}

impl Drop for CatalogLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Resolve symlinks and relative paths before picking the lock filename. For a new
/// catalog the parent must already exist, so only its directory can be canonicalized.
pub(super) fn canonical_catalog_path(path: &Path) -> io::Result<PathBuf> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    match path.canonicalize() {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
            let name = path.file_name().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "missing catalog filename")
            })?;
            Ok(parent.canonicalize()?.join(name))
        }
        Err(error) => Err(error),
    }
}

pub(super) fn lock_path(catalog: &Path) -> PathBuf {
    let mut name = catalog.as_os_str().to_os_string();
    name.push(".laika-lock");
    name.into()
}

fn read_marker(mut file: &File) -> io::Result<String> {
    file.rewind()?;
    let mut marker = String::new();
    file.take(512).read_to_string(&mut marker)?;
    Ok(marker)
}

fn owner(marker: &str) -> Option<(u32, &str)> {
    let mut lines = marker.strip_prefix(MAGIC)?.lines();
    let pid: u32 = lines.next()?.parse().ok()?;
    let host = lines.next()?;
    (!host.is_empty() && host.len() <= 128 && host.bytes().all(host_char)).then_some((pid, host))
}

fn host_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
}

fn hostname() -> &'static str {
    static HOST: OnceLock<String> = OnceLock::new();
    HOST.get_or_init(|| {
        let name = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .ok();
        #[cfg(unix)]
        let name = name.or_else(|| {
            let output = std::process::Command::new("hostname").output().ok()?;
            output
                .status
                .success()
                .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
        });
        name.map(|s| {
            s.bytes()
                .filter(|b| host_char(*b))
                .take(128)
                .map(char::from)
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "this-machine".into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    struct LockProcess(Child);

    impl Drop for LockProcess {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    #[ignore = "the process-death test launches this fixture"]
    fn hold_lock_for_process_death_test() {
        let Some(path) = std::env::var_os("LAIKA_CATALOG_LOCK_TEST_PATH").map(PathBuf::from) else {
            return;
        };
        let _lock = CatalogLock::acquire(&path).unwrap();
        std::fs::write(path.with_extension("ready"), b"locked").unwrap();
        loop {
            std::thread::park();
        }
    }

    #[test]
    fn os_releases_a_writer_lock_when_its_process_dies() {
        let dir = std::env::temp_dir().join(format!("laika-lock-child-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("catalog.sqlite");
        let child = LockProcess(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "db::catalog_lock::tests::hold_lock_for_process_death_test",
                ])
                .env("LAIKA_CATALOG_LOCK_TEST_PATH", &path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let pid = child.0.id();
        let until = Instant::now() + Duration::from_secs(8);
        while !path.with_extension("ready").is_file() {
            assert!(
                Instant::now() < until,
                "child didn't acquire the catalog lock"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            CatalogLock::acquire(&path)
                .err()
                .unwrap()
                .contains("already open")
        );
        drop(child); // kill, without running the child's Drop impls
        assert_eq!(
            owner(&std::fs::read_to_string(lock_path(&path)).unwrap())
                .unwrap()
                .0,
            pid
        );
        let recovered = CatalogLock::acquire(&path).expect("the dead PID does not block reopening");
        drop(recovered);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
