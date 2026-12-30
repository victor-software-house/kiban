//! Shared per-user MCP daemon over private `0600` Unix domain sockets backed
//! by `unixd-mcp`, `unixd-service`, and `kiban_core::daemon_os`.

#[cfg(unix)]
pub(crate) mod bridge;
mod config;
#[cfg(unix)]
pub(crate) mod service;
#[cfg(unix)]
mod socket;
#[cfg(unix)]
pub(crate) mod watch;

#[cfg(not(unix))]
use std::path::Path;
#[cfg(unix)]
use std::{
    io::{self, Error as IoError},
    mem::DropGuard,
    os::unix::net::{UnixListener, UnixStream},
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    thread::{self, Builder as ThreadBuilder},
    time::{Duration, Instant},
};

#[cfg(unix)]
use kiban_core::daemon_os::{Event, EventKind, Shutdown};
#[cfg(unix)]
use serde_json::Value;
#[cfg(unix)]
use unixd_mcp::{McpHandler, McpReply, McpRequestContext, McpServerConfig, McpUdsServer};

#[cfg(unix)]
pub(crate) use self::bridge::{bridge_stdio_confined, daemon_accepts_root};
#[cfg(unix)]
pub use self::bridge::{
    bridge_stdio_io_with_default_dir, bridge_stdio_with_default_dir, is_daemon_socket_live,
};
pub use self::config::{
    DEFAULT_BRIDGE_CONNECT_TIMEOUT, DEFAULT_MCP_SOCKET_NAME, McpDaemonConfig, McpDaemonError,
    ServeMode,
};
#[cfg(all(unix, target_os = "macos"))]
pub use self::service::render_launchd_plist;
#[cfg(all(unix, target_os = "linux"))]
pub use self::service::render_systemd_unit_set;
#[cfg(unix)]
pub use self::service::{install_mcp_service, uninstall_mcp_service};
#[cfg(unix)]
use self::{
    socket::{
        SHUTDOWN_WAKE_TOKEN, bind_managed_socket, setup_signal_poller, try_adopt_activated_socket,
    },
    watch::{PressureReclaim, WorkspaceWatcher},
};
use super::SymbolicMcpServer;

#[cfg(unix)]
struct IdleActivity {
    origin: Instant,
    in_flight: AtomicUsize,
    last_activity_ms: AtomicU64,
}

#[cfg(unix)]
impl IdleActivity {
    fn new() -> Self {
        Self {
            origin: Instant::now(),
            in_flight: AtomicUsize::new(0),
            last_activity_ms: AtomicU64::new(0),
        }
    }

    fn touch(&self) {
        let elapsed_ms = u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.last_activity_ms.store(elapsed_ms, Ordering::Release);
    }

    fn enter(&self) -> impl Drop + '_ {
        self.in_flight.fetch_add(1, Ordering::AcqRel);
        self.touch();
        DropGuard::new(self, |tracker| {
            tracker.touch();
            tracker.in_flight.fetch_sub(1, Ordering::AcqRel);
        })
    }

    fn next_wait(&self, idle: Duration) -> Option<Duration> {
        match (idle.is_zero(), self.in_flight.load(Ordering::Acquire) > 0) {
            (true, _) => None,
            (false, true) => Some(idle),
            (false, false) => {
                let now_ms = u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX);
                let last_ms = self.last_activity_ms.load(Ordering::Acquire);
                let elapsed = Duration::from_millis(now_ms.saturating_sub(last_ms));
                Some(idle.saturating_sub(elapsed))
            }
        }
    }
}

#[cfg(unix)]
struct DaemonMcpHandler {
    server: Arc<SymbolicMcpServer>,
    activity: Option<Arc<IdleActivity>>,
}

#[cfg(unix)]
impl McpHandler for DaemonMcpHandler {
    fn handle_message(&self, message: &Value, _context: &McpRequestContext) -> McpReply {
        let _active = self.activity.as_deref().map(IdleActivity::enter);
        self.server
            .handle_message(message)
            .map_or(McpReply::Accepted, McpReply::Json)
    }
}

#[cfg(unix)]
struct WatcherGuard(Arc<SymbolicMcpServer>);

#[cfg(unix)]
impl Drop for WatcherGuard {
    fn drop(&mut self) {
        self.0.detach_watcher();
    }
}

/// Serves Streamable HTTP/1.1 and Server-Sent Events (SSE) MCP requests over
/// an existing `UnixListener` until `shutdown` fires or idle timeout elapses.
///
/// # Errors
///
/// Returns [`io::Error`] if configuring the listener or event poller fails.
#[cfg(unix)]
pub fn serve_unixd(
    server: SymbolicMcpServer,
    listener: &UnixListener,
    config: &McpServerConfig,
    shutdown: &Shutdown,
) -> io::Result<()> {
    serve_unixd_shared(Arc::new(server), listener, config, shutdown, None)
}

#[cfg(unix)]
fn serve_unixd_shared(
    server: Arc<SymbolicMcpServer>,
    listener: &UnixListener,
    config: &McpServerConfig,
    shutdown: &Shutdown,
    activity: Option<Arc<IdleActivity>>,
) -> io::Result<()> {
    McpUdsServer::new(DaemonMcpHandler { server, activity }, config.clone())
        .serve(listener, shutdown)
}

/// Serves the shared MCP daemon using socket activation ([`ServeMode::Auto`])
/// or a managed private `0600` Unix socket ([`ServeMode::Managed`]).
///
/// # Errors
///
/// Returns [`McpDaemonError`] if socket activation, lock acquisition, socket
/// binding, or serving fails.
#[cfg(unix)]
pub fn serve_daemon(
    server: SymbolicMcpServer,
    config: &McpDaemonConfig,
    mode: ServeMode,
    shutdown: &Shutdown,
) -> Result<(), McpDaemonError> {
    serve_daemon_with_activity(server, config, mode, shutdown, None)
}

#[cfg(unix)]
fn serve_daemon_with_activity(
    server: SymbolicMcpServer,
    config: &McpDaemonConfig,
    mode: ServeMode,
    shutdown: &Shutdown,
    activity: Option<Arc<IdleActivity>>,
) -> Result<(), McpDaemonError> {
    let shared = Arc::new(server);
    let _watcher_guard = start_workspace_watcher(&shared);

    if mode == ServeMode::Auto
        && let Some(activated) = try_adopt_activated_socket(config)?
    {
        return serve_unixd_shared(
            shared,
            &activated,
            config.server_config(),
            shutdown,
            activity,
        )
        .map_err(|source| McpDaemonError::Io {
            context: "serving activated MCP socket",
            source,
        });
    }

    let managed = bind_managed_socket(config)?;
    serve_unixd_shared(
        shared,
        &managed.listener,
        config.server_config(),
        shutdown,
        activity,
    )
    .map_err(|source| McpDaemonError::Io {
        context: "serving managed MCP socket",
        source,
    })
}

/// Runs [`serve_daemon`] until `SIGINT`, `SIGTERM`, or idle timeout.
///
/// # Errors
///
/// Returns [`McpDaemonError`] if signal registration or serving fails.
#[cfg(unix)]
pub fn serve_daemon_until_signal(
    server: SymbolicMcpServer,
    config: &McpDaemonConfig,
    mode: ServeMode,
) -> Result<(), McpDaemonError> {
    let shutdown = Shutdown::new();
    let activity = Arc::new(IdleActivity::new());
    let idle = config.server_config().limits.idle_timeout;
    let (wake_read, wake_write) = UnixStream::pair().map_err(|source| McpDaemonError::Io {
        context: "creating MCP signal wakeup pipe",
        source,
    })?;
    wake_read
        .set_nonblocking(true)
        .and_then(|()| wake_write.set_nonblocking(true))
        .map_err(|source| McpDaemonError::Io {
            context: "configuring MCP signal wakeup pipe",
            source,
        })?;
    let mut poller = setup_signal_poller(&wake_read).map_err(|source| McpDaemonError::Io {
        context: "watching termination signals",
        source,
    })?;
    let _wake_guard = shutdown.register_pipe(wake_write);

    thread::scope(|scope| {
        let server_shutdown = shutdown.clone();
        let server_activity = Arc::clone(&activity);
        let server_handle = ThreadBuilder::new()
            .name("kiban-mcp-server".to_owned())
            .spawn_scoped(scope, move || {
                let _signal_done = DropGuard::new(server_shutdown.clone(), |flag| {
                    flag.request();
                });
                serve_daemon_with_activity(
                    server,
                    config,
                    mode,
                    &server_shutdown,
                    Some(server_activity),
                )
            })
            .map_err(|source| McpDaemonError::Io {
                context: "spawning MCP daemon server thread",
                source,
            })?;

        let mut events: Vec<Event> = Vec::with_capacity(4);
        while !shutdown.is_requested() {
            let wait_for = activity.next_wait(idle);
            if wait_for == Some(Duration::ZERO) {
                shutdown.request();
                break;
            }
            events.clear();
            if poller.wait(&mut events, wait_for).is_err() {
                shutdown.request();
                break;
            }
            for event in &events {
                if event.token == SHUTDOWN_WAKE_TOKEN || matches!(event.kind, EventKind::Signal(_))
                {
                    shutdown.request();
                    break;
                }
            }
        }

        server_handle.join().unwrap_or_else(|_| {
            Err(McpDaemonError::Io {
                context: "joining MCP daemon server thread",
                source: IoError::other("MCP daemon server thread panicked"),
            })
        })
    })
}

#[cfg(unix)]
fn start_workspace_watcher(server: &Arc<SymbolicMcpServer>) -> Option<WatcherGuard> {
    let cfg = server.config();
    if cfg.max_watched_paths == 0 && !cfg.reclaim_on_pressure {
        return None;
    }
    let reclaim = if cfg.reclaim_on_pressure {
        PressureReclaim::Enabled
    } else {
        PressureReclaim::Disabled
    };
    let watcher = WorkspaceWatcher::spawn(
        server.shared_cache(),
        server.shared_call_sites(),
        cfg.max_watched_paths,
        reclaim,
        Duration::from_secs(cfg.daemon_idle_timeout_secs.max(60)),
    )
    .ok()?;
    server.attach_watcher(watcher);
    Some(WatcherGuard(Arc::clone(server)))
}

/// Returns [`McpDaemonError::UnsupportedPlatform`] on non-Unix hosts.
///
/// # Errors
///
/// Always returns [`McpDaemonError::UnsupportedPlatform`].
#[cfg(not(unix))]
pub fn install_mcp_service(
    _program: &Path,
    _config: &McpDaemonConfig,
) -> Result<super::McpServiceOutcome, McpDaemonError> {
    Err(McpDaemonError::UnsupportedPlatform)
}

/// Returns [`McpDaemonError::UnsupportedPlatform`] on non-Unix hosts.
///
/// # Errors
///
/// Always returns [`McpDaemonError::UnsupportedPlatform`].
#[cfg(not(unix))]
pub fn uninstall_mcp_service(
    _config: &McpDaemonConfig,
) -> Result<super::McpServiceOutcome, McpDaemonError> {
    Err(McpDaemonError::UnsupportedPlatform)
}

/// Returns [`McpDaemonError::UnsupportedPlatform`] on non-Unix hosts.
///
/// # Errors
///
/// Always returns [`McpDaemonError::UnsupportedPlatform`].
#[cfg(not(unix))]
pub fn serve_daemon_until_signal(
    _server: SymbolicMcpServer,
    _config: &McpDaemonConfig,
    _mode: ServeMode,
) -> Result<(), McpDaemonError> {
    Err(McpDaemonError::UnsupportedPlatform)
}

/// Always returns `false` on non-Unix hosts.
#[cfg(not(unix))]
#[must_use]
pub const fn is_daemon_socket_live(_socket_path: &Path) -> bool {
    false
}

/// Returns [`McpDaemonError::UnsupportedPlatform`] on non-Unix hosts.
///
/// # Errors
///
/// Always returns [`McpDaemonError::UnsupportedPlatform`].
#[cfg(not(unix))]
pub fn bridge_stdio_with_default_dir(
    _config: &McpDaemonConfig,
    _default_root: &Path,
) -> Result<(), McpDaemonError> {
    Err(McpDaemonError::UnsupportedPlatform)
}

#[cfg(not(unix))]
pub(crate) const fn daemon_accepts_root(_config: &McpDaemonConfig, _repo_root: &Path) -> bool {
    false
}

#[cfg(not(unix))]
pub(crate) fn bridge_stdio_confined(
    _config: &McpDaemonConfig,
    _confined_root: &Path,
) -> Result<(), McpDaemonError> {
    Err(McpDaemonError::UnsupportedPlatform)
}
