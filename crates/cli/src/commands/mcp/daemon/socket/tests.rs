use std::{
    io::Error as IoError,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
};

use kiban_core::daemon_os::{LockError, MAX_SOCKET_PATH};

use super::{bind_managed_socket, map_lock_error, setup_signal_poller, try_adopt_activated_socket};
use crate::commands::mcp::daemon::{McpDaemonConfig, McpDaemonError};

#[test]
fn socket_helpers_validate_length_activation_and_lock_errors() {
    let long_name = "a".repeat(MAX_SOCKET_PATH + 8);
    let long_cfg = McpDaemonConfig::builder()
        .socket_path(PathBuf::from(format!("/tmp/{long_name}.sock")))
        .build();
    let err = bind_managed_socket(&long_cfg).err().expect("too long");
    assert!(matches!(
        err,
        McpDaemonError::SocketPathTooLong { path: _, limit: _ }
    ));

    let default_cfg = McpDaemonConfig::new();
    let adopted = try_adopt_activated_socket(&default_cfg).expect("not activated is ok");
    assert!(adopted.is_none());

    let (read_end, _write_end) = UnixStream::pair().expect("pair");
    let _poller = setup_signal_poller(&read_end).expect("signal poller");

    let sock = Path::new("/tmp/a.sock");
    let lock = Path::new("/tmp/a.sock.lock");
    assert!(matches!(
        map_lock_error(LockError::AlreadyHeld, sock, lock),
        McpDaemonError::DaemonAlreadyRunning { path: _ }
    ));
    assert!(matches!(
        map_lock_error(LockError::UnsafePath, sock, lock),
        McpDaemonError::UnsafePath { path: _, source: _ }
    ));
    assert!(matches!(
        map_lock_error(LockError::Io(IoError::other("io")), sock, lock),
        McpDaemonError::Io {
            context: _,
            source: _
        }
    ));
}
