//! Private file IO, file locks, and server hardening via [`unixd_os`].

use std::{
    fs,
    io::{Error, ErrorKind},
    path::Path,
    process,
    sync::atomic::{AtomicU64, Ordering},
};
#[cfg(unix)]
use std::{os::unix::net::UnixStream, time::Duration};

#[cfg(unix)]
use unixd_os::{
    hardening, identity,
    lock::{KeyLockGuard, LockError},
    private::{
        PathError, create_private_file_noclobber, ensure_private_dir, read_private_file,
        remove_if_present, sync_dir,
    },
    socket,
};

use crate::error::KibanError;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Reads a regular user-owned file up to `max_bytes` without following links.
///
/// Returns `None` if the file is missing, too large, not regular, or
/// unreadable.
#[must_use]
pub fn read_private(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    #[cfg(unix)]
    {
        read_private_file(path, max_bytes)
            .ok()
            .flatten()
            .map(|(bytes, _meta)| bytes)
    }
    #[cfg(not(unix))]
    {
        let meta = fs::symlink_metadata(path).ok()?;
        if !meta.file_type().is_file() || meta.len() > max_bytes {
            return None;
        }
        fs::read(path).ok()
    }
}

/// Sets how a parent dir is checked before a private write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParentDirPolicy {
    /// Enforce a user-owned `0700` dir for kiban state and default cache.
    EnforcePrivate,
    /// Create missing parent dirs for a user path and leave modes as set.
    PreserveExisting,
}

/// Writes `bytes` to `path` in a `0700` dir with `0600` mode and `flock`.
///
/// Refuses symlinked parents and non-regular target paths.
///
/// # Errors
///
/// Returns [`KibanError::Io`] if setup, lock, write, rename, or sync fails.
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<(), KibanError> {
    write_private_atomic_with_policy(path, bytes, ParentDirPolicy::EnforcePrivate)
}

/// Writes `bytes` to `path` with `0600` mode and `flock` using `policy`.
///
/// # Errors
///
/// Returns [`KibanError::Io`] if setup, lock, write, rename, or sync fails.
pub fn write_private_atomic_with_policy(
    path: &Path,
    bytes: &[u8],
    policy: ParentDirPolicy,
) -> Result<(), KibanError> {
    #[cfg(unix)]
    {
        write_private_atomic_unix(path, bytes, policy)
    }
    #[cfg(not(unix))]
    {
        let _ = policy;
        write_private_atomic_fallback(path, bytes)
    }
}

/// Writes `bytes` to `target` atomically via a sibling temporary file and
/// rename, creating missing parent directories and preserving existing file
/// permissions when `target` already exists.
///
/// # Errors
///
/// Returns [`KibanError::Io`] if directory creation, temp-file write, or
/// atomic rename fails.
pub fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), KibanError> {
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| KibanError::io(parent, err))?;
    }
    let parent = target
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("file");
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = process::id();
    let temp_path = parent.join(format!(".{file_name}.kiban-tmp.{pid}.{seq}"));

    let original_perms = fs::metadata(target).ok().map(|meta| meta.permissions());

    let result = (|| -> Result<(), KibanError> {
        fs::write(&temp_path, bytes).map_err(|err| KibanError::io(&temp_path, err))?;
        if let Some(perms) = original_perms {
            let _ = fs::set_permissions(&temp_path, perms);
        }
        fs::rename(&temp_path, target).map_err(|err| KibanError::io(target, err))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

/// Returns the effective user ID of the current process.
#[cfg(unix)]
#[must_use]
pub fn current_uid() -> u32 {
    identity::own_uid()
}

/// Connects to a local Unix stream socket with an optional connect timeout.
///
/// Checks that the peer runs as a trusted UID before returning the stream.
///
/// # Errors
///
/// Returns [`KibanError::Io`] when connect fails, peer lookup fails, or the
/// peer UID is not trusted.
#[cfg(unix)]
pub fn connect_trusted_unix_socket(
    path: &Path,
    timeout: Option<Duration>,
) -> Result<UnixStream, KibanError> {
    let stream =
        socket::connect_with_timeout(path, timeout).map_err(|err| KibanError::io(path, err))?;
    let peer_uid = identity::peer_uid(&stream).map_err(|err| KibanError::io(path, err))?;
    verify_trusted_peer_uid(path, peer_uid)?;
    Ok(stream)
}

#[cfg(unix)]
fn verify_trusted_peer_uid(path: &Path, peer_uid: u32) -> Result<(), KibanError> {
    if identity::trusted_listener(peer_uid) {
        return Ok(());
    }
    Err(KibanError::io(
        path,
        Error::new(
            ErrorKind::PermissionDenied,
            "unix socket peer uid is not trusted",
        ),
    ))
}

/// Sets `RLIMIT_CORE = 0`, Linux `PR_SET_DUMPABLE = 0`, and raises
/// `RLIMIT_NOFILE`.
///
/// Ignores errors when a sandbox blocks `setrlimit` or `prctl`.
pub fn harden_server_process() {
    #[cfg(unix)]
    {
        let _ = hardening::harden_process();
        let _ = hardening::raise_nofile_limit();
    }
}

#[cfg(unix)]
fn write_private_atomic_unix(
    path: &Path,
    bytes: &[u8],
    policy: ParentDirPolicy,
) -> Result<(), KibanError> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    match policy {
        ParentDirPolicy::EnforcePrivate => {
            // Also tightens pre-existing user-owned 0755 kiban state/cache dirs
            // to 0700.
            ensure_private_dir(parent).map_err(|err| path_error_to_kiban(parent, err))?;
        }
        ParentDirPolicy::PreserveExisting => {
            fs::create_dir_all(parent).map_err(|err| KibanError::io(parent, err))?;
        }
    }
    refuse_non_regular_target(path)?;

    let stem = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("state");
    let lock_path = parent.join(format!(".{stem}.lock"));
    let _lock = KeyLockGuard::lock_exclusive(&lock_path)
        .map_err(|err| lock_error_to_kiban(&lock_path, err))?;

    refuse_non_regular_target(path)?;

    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".{stem}.tmp.{}.{seq}", process::id());
    let tmp_path = parent.join(&tmp_name);
    let _ = remove_if_present(&tmp_path);

    create_private_file_noclobber(parent, &tmp_name, bytes)
        .map_err(|err| path_error_to_kiban(&tmp_path, err))?;
    if let Err(rename_err) = fs::rename(&tmp_path, path) {
        let _ = remove_if_present(&tmp_path);
        return Err(KibanError::io(path, rename_err));
    }
    sync_dir(parent).map_err(|err| KibanError::io(parent, err))
}

#[cfg(not(unix))]
fn write_private_atomic_fallback(path: &Path, bytes: &[u8]) -> Result<(), KibanError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| KibanError::io(parent, err))?;
    }
    refuse_non_regular_target(path)?;
    fs::write(path, bytes).map_err(|err| KibanError::io(path, err))
}

fn refuse_non_regular_target(path: &Path) -> Result<(), KibanError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => Err(KibanError::io(
            path,
            Error::new(
                ErrorKind::PermissionDenied,
                "refusing to overwrite symlink or non-regular file",
            ),
        )),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(KibanError::io(path, err)),
    }
}

#[cfg(unix)]
fn path_error_to_kiban(path: &Path, err: PathError) -> KibanError {
    match err {
        PathError::UnsafePath => KibanError::io(
            path,
            Error::new(
                ErrorKind::PermissionDenied,
                "path is not private to the current user",
            ),
        ),
        PathError::Io(io_err) => KibanError::io(path, io_err),
        other => KibanError::io(path, Error::other(other.to_string())),
    }
}

#[cfg(unix)]
fn lock_error_to_kiban(path: &Path, err: LockError) -> KibanError {
    match err {
        LockError::UnsafePath => KibanError::io(
            path,
            Error::new(
                ErrorKind::PermissionDenied,
                "lock path is not a user-owned regular file",
            ),
        ),
        LockError::AlreadyHeld => KibanError::io(
            path,
            Error::new(ErrorKind::WouldBlock, "lock is already held"),
        ),
        LockError::Io(io_err) => KibanError::io(path, io_err),
        other => KibanError::io(path, Error::other(other.to_string())),
    }
}

#[cfg(all(test, unix))]
mod tests;
