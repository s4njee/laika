//! Transport for the publishing lease. Only registered destination URLs can reach these adapters.

use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use curl::easy::{Easy, List, ReadError};
use sha2::{Digest, Sha256};
use ssh2::{HashType, OpenFlags, OpenType, RenameFlags, Session};
use uuid::Uuid;

use super::{Error, LastUse, Network, now};
use crate::{
    publish::{Destination, Login, Target, host_key, uri},
    settings::{PUBLISH_DESTINATIONS, Prefs},
};

pub(super) type Grants = HashMap<Uuid, Target>;

pub(super) fn grants(prefs: &Prefs) -> Grants {
    prefs
        .get(&PUBLISH_DESTINATIONS)
        .destinations
        .iter()
        .filter(|dest| dest.approved() && dest.target.remote() && dest.target.valid())
        .map(|dest| (dest.id, dest.target.clone()))
        .collect()
}

struct Upload<'a> {
    network: &'a Network,
    dest: &'a Destination,
    cancel: &'a AtomicBool,
    epoch: u64,
}

impl Upload<'_> {
    fn check(&self) -> Result<(), Error> {
        let state = self.network.lock();
        if state.epoch != self.epoch
            || !self.network_allows(&state.policy)
            || self.cancel.load(Ordering::Relaxed)
        {
            return Err(Error::Blocked);
        }
        Ok(())
    }

    fn network_allows(&self, policy: &super::Policy) -> bool {
        !policy.offline
            && !policy.safe
            && policy.publishing
            && policy.publish_grants.get(&self.dest.id) == Some(&self.dest.target)
    }
}

impl Drop for Upload<'_> {
    fn drop(&mut self) {
        self.network.lock().active -= 1;
    }
}

impl Network {
    pub(crate) fn can_publish(&self, dest: &Destination) -> bool {
        if !dest.target.remote() {
            return true;
        }
        let state = self.lock();
        !state.policy.offline
            && !state.policy.safe
            && state.policy.publishing
            && state.policy.publish_grants.get(&dest.id) == Some(&dest.target)
    }

    pub(crate) fn upload(
        &self,
        dest: &Destination,
        relative: &str,
        bytes: &[u8],
        login: &Login,
        cancel: &AtomicBool,
    ) -> Result<(), Error> {
        let target = match &dest.target {
            Target::S3 { url, .. } => uri(url, "https"),
            Target::Sftp { url, .. } => uri(url, "sftp"),
            Target::Folder { .. } => None,
        };
        let base = target
            .filter(|_| dest.target.valid() && login.valid())
            .ok_or(Error::InvalidSource)?;
        let segments = crate::publish::object_path(relative).ok_or(Error::InvalidSource)?;
        let mut url = base.clone();
        url.path_segments_mut()
            .map_err(|_| Error::InvalidSource)?
            .pop_if_empty()
            .extend(segments);
        let (lease, persist) = {
            let mut state = self.lock();
            if !state.policy.publishing
                || state.policy.offline
                || state.policy.safe
                || state.policy.publish_grants.get(&dest.id) != Some(&dest.target)
                || cancel.load(Ordering::Relaxed)
            {
                return Err(Error::Blocked);
            }
            state.active += 1;
            let at = now();
            let used = LastUse {
                at,
                host: super::display_host(&base),
            };
            let changed = state.publish_used.get(&dest.id) != Some(&used);
            state.publish_used.insert(dest.id, used);
            (
                Upload {
                    network: self,
                    dest,
                    cancel,
                    epoch: state.epoch,
                },
                state
                    .path
                    .clone()
                    .filter(|_| changed)
                    .map(|path| (path, at)),
            )
        };
        let result = match &dest.target {
            Target::Folder { .. } => Err(Error::InvalidSource),
            Target::S3 { region, .. } => s3(&lease, &url, relative, region, bytes, login),
            Target::Sftp { fingerprint, .. } => sftp(&lease, &url, fingerprint, bytes, login),
        };
        drop(lease);
        if let Some((path, at)) = persist {
            let _ = Prefs::modify_when(&path, |prefs| {
                let Some(row) = prefs
                    .get(&PUBLISH_DESTINATIONS)
                    .destinations
                    .iter()
                    .position(|row| {
                        row.id == dest.id
                            && row.target == dest.target
                            && row.last_used.is_none_or(|previous| previous < at)
                    })
                else {
                    return false;
                };
                prefs.edit(&PUBLISH_DESTINATIONS).destinations[row].last_used = Some(at);
                true
            });
        }
        result
    }

    pub(crate) fn publish_last_use(&self, dest: &Destination) -> Option<u64> {
        self.lock()
            .publish_used
            .get(&dest.id)
            .map(|used| used.at)
            .or(dest.last_used)
    }
}

fn content_type(filename: &str) -> &'static str {
    match filename.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("avif") => "image/avif",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        _ => "application/octet-stream",
    }
}

fn s3(
    lease: &Upload<'_>,
    url: &Url,
    name: &str,
    region: &str,
    mut bytes: &[u8],
    login: &Login,
) -> Result<(), Error> {
    let mut run = || -> Result<u32, curl::Error> {
        let mut curl = Easy::new();
        curl.url(url.as_str())?;
        curl.follow_location(false)?;
        curl.proxy("")?;
        curl.ssl_verify_peer(true)?;
        curl.ssl_verify_host(true)?;
        curl.connect_timeout(Duration::from_secs(10))?;
        curl.timeout(Duration::from_secs(120))?;
        curl.aws_sigv4(&format!("aws:amz:{region}:s3"))?;
        curl.username(&login.user)?;
        curl.password(&login.secret)?;
        curl.upload(true)?;
        curl.in_filesize(bytes.len() as u64)?;
        let mut headers = List::new();
        headers.append(&format!("Content-Type: {}", content_type(name)))?;
        headers.append(&format!(
            "x-amz-content-sha256: {:x}",
            Sha256::digest(bytes)
        ))?;
        curl.http_headers(headers)?;
        curl.progress(true)?;
        {
            let mut transfer = curl.transfer();
            transfer.progress_function(|_, _, _, _| lease.check().is_ok())?;
            transfer.read_function(|buffer| {
                lease.check().map_err(|_| ReadError::Abort)?;
                bytes.read(buffer).map_err(|_| ReadError::Abort)
            })?;
            transfer.write_function(|body| Ok(body.len()))?;
            transfer.perform()?;
        }
        curl.response_code()
    };
    lease.check()?;
    match run() {
        Ok(200..=299) => Ok(()),
        Ok(code) => Err(Error::Http(code as u16)),
        Err(error) => {
            lease.check()?;
            Err(Error::Transport(format!(
                "S3 upload failed (curl error {}).",
                error.code()
            )))
        }
    }
}

fn sftp(
    lease: &Upload<'_>,
    url: &Url,
    fingerprint: &str,
    bytes: &[u8],
    login: &Login,
) -> Result<(), Error> {
    let pin = host_key(fingerprint).ok_or(Error::InvalidSource)?;
    let host = url
        .host_str()
        .ok_or(Error::InvalidSource)?
        .trim_matches(['[', ']']);
    let port = url.port().unwrap_or(22);
    let failed = |message: &str| Error::Transport(message.to_owned());
    lease.check()?;
    let addresses = (host, port)
        .to_socket_addrs()
        .map_err(|_| failed("Couldn’t resolve the SFTP host."))?;
    let mut tcp = None;
    for address in addresses.take(4) {
        lease.check()?;
        if let Ok(socket) = TcpStream::connect_timeout(&address, Duration::from_secs(8)) {
            tcp = Some(socket);
            break;
        }
    }
    let tcp = tcp.ok_or_else(|| failed("Couldn’t connect to the SFTP host."))?;
    let mut session = Session::new().map_err(|_| failed("Couldn’t start SSH."))?;
    session.set_timeout(12_000);
    session.set_tcp_stream(tcp);
    lease.check()?;
    session
        .handshake()
        .map_err(|_| failed("The SFTP host could not complete the SSH handshake."))?;
    if session.host_key_hash(HashType::Sha256) != Some(&pin[..]) {
        return Err(failed(
            "The SFTP server’s host key doesn’t match the approved fingerprint.",
        ));
    }
    lease.check()?;
    session
        .userauth_password(&login.user, &login.secret)
        .map_err(|_| failed("The SFTP host rejected the saved login."))?;
    let sftp = session
        .sftp()
        .map_err(|_| failed("The server didn’t open its SFTP subsystem."))?;
    let path = Path::new(url.path());
    let mut folder = std::path::PathBuf::from("/");
    for segment in path.parent().ok_or(Error::InvalidSource)?.iter().skip(1) {
        lease.check()?;
        folder.push(segment);
        if !sftp.lstat(&folder).is_ok_and(|stat| stat.is_dir()) {
            sftp.mkdir(&folder, 0o755)
                .map_err(|_| failed("Couldn’t create a directory at the SFTP destination."))?;
        }
    }
    let temporary = path.with_file_name(format!(".laika-{}.tmp", Uuid::new_v4()));
    lease.check()?;
    let mut file = sftp
        .open_mode(
            &temporary,
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
            0o644,
            OpenType::File,
        )
        .map_err(|_| failed("Couldn’t create a file at the SFTP destination."))?;
    let result = (|| {
        for chunk in bytes.chunks(64 * 1024) {
            lease.check()?;
            file.write_all(chunk)
                .map_err(|_| failed("Couldn’t write the SFTP upload."))?;
        }
        file.close()
            .map_err(|_| failed("Couldn’t finish the SFTP upload."))?;
        lease.check()?;
        if sftp
            .rename(
                &temporary,
                path,
                Some(RenameFlags::OVERWRITE | RenameFlags::ATOMIC | RenameFlags::NATIVE),
            )
            .is_ok()
        {
            return Ok(());
        }
        lease.check()?;
        if sftp.lstat(path).is_ok_and(|stat| stat.is_file())
            && posix_rename(&session, &temporary, path)
        {
            return Ok(());
        }
        Err(failed(
            "Couldn’t replace the published file on the SFTP destination.",
        ))
    })();
    if result.is_err() && lease.check().is_ok() {
        drop(file);
        let _ = sftp.unlink(&temporary);
    }
    result
}

fn posix_rename(session: &Session, from: &Path, to: &Path) -> bool {
    use libssh2_sys::{LIBSSH2_SFTP, libssh2_sftp_init, libssh2_sftp_shutdown};
    use std::ffi::{CString, c_char, c_int};
    use std::os::unix::ffi::OsStrExt;

    unsafe extern "C" {
        // The safe ssh2 wrapper exposes SFTP v3 rename, which refuses an existing target.
        fn libssh2_sftp_posix_rename_ex(
            sftp: *mut LIBSSH2_SFTP,
            from: *const c_char,
            from_len: usize,
            to: *const c_char,
            to_len: usize,
        ) -> c_int;
    }
    let (Ok(from), Ok(to)) = (
        CString::new(from.as_os_str().as_bytes()),
        CString::new(to.as_os_str().as_bytes()),
    ) else {
        return false;
    };
    let mut raw = session.raw();
    // The session guard serializes libssh2 access, and this function owns the second SFTP
    // subsystem handle. The C strings remain live through the blocking rename.
    unsafe {
        let sftp = libssh2_sftp_init(&mut *raw);
        if sftp.is_null() {
            return false;
        }
        let result = libssh2_sftp_posix_rename_ex(
            sftp,
            from.as_ptr(),
            from.as_bytes().len(),
            to.as_ptr(),
            to.as_bytes().len(),
        );
        libssh2_sftp_shutdown(sftp);
        result == 0
    }
}

use url::Url;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        publish::Destinations,
        settings::{PUBLISH_NETWORK, WORK_OFFLINE},
    };

    #[test]
    fn network_publish_requires_both_approvals_for_the_exact_destination() {
        let mut prefs = Prefs::default();
        let mut destination = Destination {
            id: Uuid::new_v4(),
            name: "Example".into(),
            target: Target::S3 {
                url: "https://example.invalid/bucket/folder".into(),
                region: "us-east-1".into(),
            },
            approval: None,
            last_used: None,
        };
        let network = Network::new(&prefs, false, None);
        let set = |prefs: &mut Prefs, dest: &Destination| {
            prefs.set(
                &PUBLISH_DESTINATIONS,
                Destinations {
                    destinations: vec![dest.clone()],
                },
            );
        };
        set(&mut prefs, &destination);
        assert!(!network.can_publish(&destination));
        prefs.set(&PUBLISH_NETWORK, true);
        network.configure(&prefs, false);
        assert!(!network.can_publish(&destination));
        destination.approval = Some(destination.target.clone());
        set(&mut prefs, &destination);
        network.configure(&prefs, false);
        assert!(network.can_publish(&destination));
        let mut changed = destination.clone();
        changed.target = Target::S3 {
            url: "https://elsewhere.invalid/bucket/folder".into(),
            region: "us-east-1".into(),
        };
        let login = Login {
            user: "fixture-key".into(),
            secret: "fixture-secret".into(),
        };
        let cancel = AtomicBool::new(false);
        assert_eq!(
            network.upload(&changed, "album/index.html", b"body", &login, &cancel),
            Err(Error::Blocked)
        );
        set(&mut prefs, &changed);
        network.configure(&prefs, false);
        assert!(!network.can_publish(&changed));
        set(&mut prefs, &destination);
        prefs.set(&WORK_OFFLINE, true);
        network.configure(&prefs, false);
        assert_eq!(
            network.upload(&destination, "album/index.html", b"body", &login, &cancel),
            Err(Error::Blocked)
        );
        assert!(network.publish_last_use(&destination).is_none());
        assert!(
            !crate::settings::PUBLISH_DESTINATIONS
                .definition
                .json(&prefs)
                .to_string()
                .contains("fixture-secret")
        );
    }

    #[test]
    fn remote_urls_cannot_include_unapproved_path_or_login_information() {
        assert!(uri("sftp://example.invalid:2200/", "sftp").is_some());
        assert!(uri("https://example.invalid/bucket/2026", "https").is_some());
        for url in [
            "https://key:secret@example.invalid/bucket",
            "https://example.invalid/other/../bucket",
            "https://example.invalid/bucket?token=foo",
            "https://example.invalid/bucket/%2e%2e",
            "http://example.invalid/bucket",
        ] {
            assert!(uri(url, "https").is_none(), "{url}");
        }
    }
}
