//! Unix daemon OS primitives re-exported from [`unixd_os`] behind the
//! `mcp-daemon` Cargo feature.

use std::path::{Path, PathBuf};

pub use unixd_os::{
    events::{
        Event, EventKind, Interest, KernelSignal, MemoryPressureLevel, Poller, Token, WatchId,
        WatchOptions,
    },
    lock::{InstanceLock, LockError},
    memory::reclaim as reclaim_memory,
    private::{PathError, ensure_private_dir, remove_if_present},
    runtime::{MAX_SOCKET_PATH, RuntimeDir},
    shutdown::Shutdown,
    socket::{SocketProbe, bind_private_socket, probe_socket},
};

/// Resolves the default per-user Unix socket path for `<bin>-mcp.sock`.
#[must_use]
pub fn default_mcp_socket_path(bin: &str) -> PathBuf {
    RuntimeDir::from_process(bin).socket(&format!("{bin}-mcp.sock"))
}

/// Resolves an explicit Unix socket path override or falls back to
/// [`default_mcp_socket_path`].
#[must_use]
pub fn resolve_mcp_socket_path(bin: &str, explicit: Option<&Path>) -> PathBuf {
    explicit.map_or_else(|| default_mcp_socket_path(bin), Path::to_path_buf)
}
