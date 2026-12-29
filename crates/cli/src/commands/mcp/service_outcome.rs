//! CLI output for `kiban mcp --install-service` and `--uninstall-service`.

use std::path::PathBuf;

use bok::EnumStr;
use ctl_core::{
    document::{Document, Fields},
    view::Present,
};
use serde::Serialize;

/// Service manager used for the MCP daemon.
#[derive(Clone, Copy, Debug, Eq, PartialEq, EnumStr)]
#[bok(serialize)]
pub enum ServiceMechanism {
    /// macOS `LaunchAgent` plist.
    #[bok(rename = "launchd")]
    LaunchAgent,
    /// Linux `systemd --user` units.
    #[bok(rename = "systemd-user")]
    SystemdUser,
}

/// Output of `kiban mcp --install-service` and `--uninstall-service`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum McpServiceOutcome {
    /// Service was installed.
    Installed {
        /// Installed service label.
        label: String,
        /// Private Unix socket path.
        socket_path: PathBuf,
        /// Named socket passed on activation.
        socket_name: String,
        /// Service manager used.
        mechanism: ServiceMechanism,
        /// Install status label.
        status: String,
    },
    /// Service and socket file removed.
    Uninstalled {
        /// Removed service label.
        label: String,
        /// Cleaned-up Unix socket path.
        socket_path: PathBuf,
        /// Service manager used.
        mechanism: ServiceMechanism,
    },
}

impl Present for McpServiceOutcome {
    fn present(&self) -> Document {
        match self {
            Self::Installed {
                label,
                socket_path,
                socket_name,
                mechanism,
                status,
            } => Document::new().fields(
                Fields::new()
                    .row("action", "installed")
                    .row("label", label.clone())
                    .row("mechanism", mechanism.as_str())
                    .row("status", status.clone())
                    .row("socket_name", socket_name.clone())
                    .row("socket_path", socket_path.display().to_string()),
            ),
            Self::Uninstalled {
                label,
                socket_path,
                mechanism,
            } => Document::new().fields(
                Fields::new()
                    .row("action", "uninstalled")
                    .row("label", label.clone())
                    .row("mechanism", mechanism.as_str())
                    .row("socket_path", socket_path.display().to_string()),
            ),
        }
    }
}
