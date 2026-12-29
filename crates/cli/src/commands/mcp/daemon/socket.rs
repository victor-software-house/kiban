//! Unix socket bind, lock, and signal setup for `kiban mcp --daemon`.

#[cfg(test)]
mod tests;

use std::{
    ffi::OsStr,
    io::{self, Error as IoError, ErrorKind},
    os::{
        fd::AsFd as _,
        unix::net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
};

use kiban_core::daemon_os::{
    InstanceLock, Interest, KernelSignal, LockError, MAX_SOCKET_PATH, PathError, Poller,
    SocketProbe, Token, bind_private_socket, ensure_private_dir, probe_socket, remove_if_present,
};
use unixd_service::{ActivationError, adopt_named_listeners};

use super::config::{McpDaemonConfig, McpDaemonError};

pub(super) const SHUTDOWN_WAKE_TOKEN: Token = Token::new(1);

struct SocketFileCleanup(PathBuf);

impl Drop for SocketFileCleanup {
    fn drop(&mut self) {
        let _ = remove_if_present(&self.0);
    }
}

pub(super) struct ManagedSocket {
    pub(super) listener: UnixListener,
    _cleanup: SocketFileCleanup,
    _lock: InstanceLock,
}

pub(super) fn try_adopt_activated_socket(
    config: &McpDaemonConfig,
) -> Result<Option<UnixListener>, McpDaemonError> {
    match adopt_named_listeners(&[config.socket_name()]) {
        Ok(mut listeners) => Ok(listeners.pop().map(|item| item.listener)),
        Err(ActivationError::NotActivated) => Ok(None),
        Err(source) => Err(McpDaemonError::Activation(source)),
    }
}

pub(super) fn bind_managed_socket(
    config: &McpDaemonConfig,
) -> Result<ManagedSocket, McpDaemonError> {
    let socket_path = config.resolve_socket_path("kiban");
    if socket_path.as_os_str().len() > MAX_SOCKET_PATH {
        return Err(McpDaemonError::SocketPathTooLong {
            path: socket_path,
            limit: MAX_SOCKET_PATH,
        });
    }
    let parent = socket_path.parent().ok_or_else(|| McpDaemonError::Io {
        context: "resolving MCP socket parent directory",
        source: IoError::new(
            ErrorKind::InvalidInput,
            format!(
                "socket path {} has no parent directory",
                socket_path.display()
            ),
        ),
    })?;
    ensure_private_dir(parent).map_err(|source| McpDaemonError::UnsafePath {
        path: parent.to_path_buf(),
        source,
    })?;

    let mut lock_name = socket_path
        .file_name()
        .unwrap_or_else(|| OsStr::new("kiban-mcp"))
        .to_os_string();
    lock_name.push(".lock");
    let lock_path = parent.join(lock_name);
    let lock = InstanceLock::try_acquire(&lock_path)
        .map_err(|error| map_lock_error(error, &socket_path, &lock_path))?;

    match probe_socket(&socket_path).map_err(|source| McpDaemonError::UnsafePath {
        path: socket_path.clone(),
        source,
    })? {
        SocketProbe::Live => {
            return Err(McpDaemonError::DaemonAlreadyRunning { path: socket_path });
        }
        SocketProbe::Stale => {
            remove_if_present(&socket_path).map_err(|source| McpDaemonError::Io {
                context: "removing stale MCP socket",
                source,
            })?;
        }
        SocketProbe::Absent => {}
    }

    let listener =
        bind_private_socket(&socket_path).map_err(|source| McpDaemonError::UnsafePath {
            path: socket_path.clone(),
            source,
        })?;
    Ok(ManagedSocket {
        listener,
        _cleanup: SocketFileCleanup(socket_path),
        _lock: lock,
    })
}

pub(super) fn setup_signal_poller(wake_read: &UnixStream) -> io::Result<Poller> {
    let mut poller = Poller::new()?;
    poller.register(wake_read.as_fd(), SHUTDOWN_WAKE_TOKEN, Interest::READ)?;
    poller.watch_signals(&[KernelSignal::Int, KernelSignal::Term])?;
    Ok(poller)
}

fn map_lock_error(error: LockError, socket_path: &Path, lock_path: &Path) -> McpDaemonError {
    match error {
        LockError::AlreadyHeld => McpDaemonError::DaemonAlreadyRunning {
            path: socket_path.to_path_buf(),
        },
        LockError::UnsafePath => McpDaemonError::UnsafePath {
            path: lock_path.to_path_buf(),
            source: PathError::UnsafePath,
        },
        LockError::Io(source) => McpDaemonError::Io {
            context: "acquiring MCP daemon instance lock",
            source,
        },
        other => McpDaemonError::Io {
            context: "acquiring MCP daemon instance lock",
            source: IoError::other(other),
        },
    }
}
