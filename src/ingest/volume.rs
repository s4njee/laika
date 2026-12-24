use std::{io, path::Path};

#[cfg(unix)]
pub(super) fn volume_id(path: &Path) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    Ok(std::fs::metadata(path)?.dev())
}

#[cfg(target_os = "windows")]
pub(super) fn volume_id(path: &Path) -> io::Result<u64> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, GetFileInformationByHandle,
        },
    };

    // Query attributes on the resolved file or directory, including directory mount points.
    let file = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)?;
    let mut metadata = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut metadata) }
        .map_err(|error| io::Error::other(error.to_string()))?;
    Ok(u64::from(metadata.dwVolumeSerialNumber))
}

#[cfg(not(any(unix, target_os = "windows")))]
pub(super) fn volume_id(_: &Path) -> io::Result<u64> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Storage volume information is unavailable.",
    ))
}
