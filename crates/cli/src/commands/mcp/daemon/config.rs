//! Settings, serve mode, and errors for the shared MCP daemon.

#[cfg(unix)]
use std::ffi::OsString;
use std::{io, path::PathBuf, time::Duration};

#[cfg(unix)]
use bok::{Builder, Getter};
#[cfg(unix)]
use kiban_core::daemon_os::{PathError, resolve_mcp_socket_path};
use thiserror::Error;
#[cfg(unix)]
use unixd_mcp::{BridgeConfig, BridgeError, DEFAULT_BRIDGE_MAX_IN_FLIGHT, McpServerConfig};
#[cfg(unix)]
use unixd_service::{
    ActivationError, DEFAULT_SOCKET_NAME, InstallError, InstallOptions, Protocol, Service,
};

use crate::commands::mcp::McpConfig;

/// Default logical socket name adopted from `launchd` or `systemd --user`.
pub const DEFAULT_MCP_SOCKET_NAME: &str = "mcp";

/// Default connect timeout used by the stdio-to-Unix-socket bridge.
pub const DEFAULT_BRIDGE_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// How `serve_daemon` gets its listening Unix socket.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ServeMode {
    /// Adopt a service-manager socket first, or bind a managed socket.
    #[default]
    Auto,
    /// Bind a managed private `0600` socket under a kernel instance lock.
    Managed,
}

/// Configuration for the shared `unixd` MCP daemon and stdio bridge.
#[cfg(unix)]
#[derive(Clone, Debug, Eq, PartialEq, Builder, Getter)]
#[bok(builder(default), getter(only(socket_path, socket_name, server)))]
pub struct McpDaemonConfig {
    /// Explicit private Unix socket path overriding the per-user default.
    socket_path: Option<PathBuf>,
    /// Logical named socket adopted from `launchd` or `systemd --user`.
    #[bok(builder(default = String::from(DEFAULT_MCP_SOCKET_NAME)))]
    socket_name: String,
    /// Service name override (defaults to `<bin>-mcp`).
    service_name: Option<String>,
    /// Protocol version encoded in the service label.
    #[bok(builder(default = Protocol::new(1)))]
    protocol: Protocol,
    /// Underlying `unixd-mcp` server limits, peer policy, and idle timeout.
    #[bok(builder(default = McpServerConfig::new()), getter(rename = "server_config"))]
    server: McpServerConfig,
    /// Connect timeout used by the stdio bridge.
    #[bok(builder(default = DEFAULT_BRIDGE_CONNECT_TIMEOUT))]
    bridge_connect_timeout: Duration,
    /// Maximum concurrent in-flight bridged requests per stdio session.
    #[bok(builder(default = DEFAULT_BRIDGE_MAX_IN_FLIGHT))]
    bridge_max_in_flight: usize,
    /// `unixd-service` install options.
    #[bok(builder(default = InstallOptions::new()))]
    install_options: InstallOptions,
    /// Optional `--idle-timeout` passed to installed service args.
    service_idle_timeout_secs: Option<u64>,
    /// Optional `--tools` mask passed to installed service args.
    service_tool_mask: Option<String>,
    /// Optional `--dir` scope passed to installed service args.
    service_dir: Option<PathBuf>,
}

#[cfg(unix)]
impl McpDaemonConfig {
    /// Builds default daemon settings matching `kiban-mcp.sock`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a daemon configuration from [`McpConfig`] plus CLI overrides.
    #[must_use]
    pub fn from_mcp_config(
        cfg: &McpConfig,
        socket_path: Option<PathBuf>,
        idle_override_secs: Option<u64>,
    ) -> Self {
        let mut server = McpServerConfig::new();
        let idle_secs = idle_override_secs.unwrap_or(cfg.daemon_idle_timeout_secs);
        server.limits.idle_timeout = Duration::from_secs(idle_secs);
        if !cfg.reclaim_on_pressure {
            server = server.without_pressure_reclaim();
        }
        Self::builder()
            .maybe_socket_path(socket_path)
            .server(server)
            .maybe_service_idle_timeout_secs(idle_override_secs)
            .build()
    }

    /// Sets `--tools` and `--dir` args for installed services.
    #[must_use]
    pub fn with_service_overrides(
        mut self,
        tool_mask: Option<String>,
        confined_dir: Option<PathBuf>,
    ) -> Self {
        self.service_tool_mask = tool_mask;
        self.service_dir = confined_dir;
        self
    }

    pub(super) fn service_launch_args(&self) -> Vec<OsString> {
        let mut args = vec![OsString::from("mcp"), OsString::from("--daemon")];
        if let Some(idle) = self.service_idle_timeout_secs {
            args.push(OsString::from("--idle-timeout"));
            args.push(OsString::from(idle.to_string()));
        }
        if let Some(mask) = self.service_tool_mask.as_deref() {
            args.push(OsString::from("--tools"));
            args.push(OsString::from(mask));
        }
        if let Some(dir) = self.service_dir.as_deref() {
            args.push(OsString::from("--dir"));
            args.push(dir.as_os_str().to_os_string());
        }
        args
    }

    /// Resolves the private Unix socket path for `bin`.
    #[must_use]
    pub fn resolve_socket_path(&self, bin: &str) -> PathBuf {
        resolve_mcp_socket_path(bin, self.socket_path.as_deref())
    }

    /// Builds the [`Service`] identity for `bin`.
    #[must_use]
    pub fn service(&self, bin: &str) -> Service {
        let name = self
            .service_name
            .clone()
            .unwrap_or_else(|| format!("{bin}-mcp"));
        Service::new(name, self.protocol)
    }

    /// Builds the [`BridgeConfig`] targeting `bin`'s daemon socket.
    #[must_use]
    pub fn bridge_config(&self, bin: &str) -> BridgeConfig {
        BridgeConfig::new(self.resolve_socket_path(bin))
            .with_limits(self.server.limits)
            .with_connect_timeout(self.bridge_connect_timeout)
            .with_max_in_flight(self.bridge_max_in_flight.max(1))
    }

    pub(super) fn resolved_install_options(&self, bin: &str) -> InstallOptions {
        let mut options = self.install_options.clone();
        let mcp_socket = self.resolve_socket_path(bin);
        if options.socket_name == self.socket_name {
            options.socket_name = if self.socket_name == DEFAULT_SOCKET_NAME {
                "primary".to_owned()
            } else {
                DEFAULT_SOCKET_NAME.to_owned()
            };
        }
        options
            .extra_sockets
            .insert(self.socket_name.clone(), mcp_socket);
        options
    }
}

/// Placeholder daemon config on non-Unix platforms.
#[cfg(not(unix))]
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct McpDaemonConfig;

#[cfg(not(unix))]
impl McpDaemonConfig {
    /// Builds a placeholder config on non-Unix platforms.
    #[must_use]
    pub const fn from_mcp_config(
        _cfg: &McpConfig,
        _socket_path: Option<PathBuf>,
        _idle_override_secs: Option<u64>,
    ) -> Self {
        Self
    }

    /// Returns an empty path placeholder on non-Unix platforms.
    #[must_use]
    pub fn resolve_socket_path(&self, _bin: &str) -> PathBuf {
        PathBuf::new()
    }

    /// No-op on non-Unix platforms.
    #[must_use]
    pub fn with_service_overrides(
        self,
        _tool_mask: Option<String>,
        _confined_dir: Option<PathBuf>,
    ) -> Self {
        self
    }
}

/// Failure returned by `kiban` MCP daemon, bridge, and service operations.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum McpDaemonError {
    /// Resolved socket path exceeds the platform `sun_path` byte limit.
    #[error("socket path {} exceeds {limit} bytes", .path.display())]
    SocketPathTooLong {
        /// Path that exceeded the limit.
        path: PathBuf,
        /// Platform `sun_path` byte limit.
        limit: usize,
    },
    /// Socket or lock path failed private `0700` / `0600` ownership checks.
    #[cfg(unix)]
    #[error("unsafe MCP path {}: {source}", .path.display())]
    UnsafePath {
        /// Path that failed validation.
        path: PathBuf,
        /// Underlying path validation failure.
        #[source]
        source: PathError,
    },
    /// Another daemon already holds the instance lock or live socket.
    #[error("MCP daemon is already running at {}", .path.display())]
    DaemonAlreadyRunning {
        /// Socket path owned by the active daemon.
        path: PathBuf,
    },
    /// Adopting a socket-activated listener failed.
    #[cfg(unix)]
    #[error("socket activation failed: {0}")]
    Activation(#[from] ActivationError),
    /// Bridging stdio JSON-RPC frames to the daemon socket failed.
    #[cfg(unix)]
    #[error("MCP stdio bridge failed: {0}")]
    Bridge(#[from] BridgeError),
    /// Installing, uninstalling, or rendering the platform service failed.
    #[cfg(unix)]
    #[error("MCP service operation failed: {0}")]
    Service(#[from] InstallError),
    /// MCP daemon transport is unavailable on this operating system.
    #[error("MCP Unix domain socket daemon is only supported on Unix platforms")]
    UnsupportedPlatform,
    /// Underlying OS I/O error.
    #[error("{context}: {source}")]
    Io {
        /// Short operation context.
        context: &'static str,
        /// Underlying OS I/O error.
        #[source]
        source: io::Error,
    },
}
