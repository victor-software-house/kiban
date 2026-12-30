//! CLI output for `kiban mcp --install-service` and `--uninstall-service`.

use std::path::PathBuf;

use bok::EnumStr;
use ctl_core::{
    document::{Document, doc},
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
            } => doc! {
                fields {
                    "action" => "installed",
                    "label" => label.as_str(),
                    "mechanism" => mechanism.as_str(),
                    "status" => status.as_str(),
                    "socket_name" => socket_name.as_str(),
                    "socket_path" => { #(socket_path.display()) },
                }
            },
            Self::Uninstalled {
                label,
                socket_path,
                mechanism,
            } => doc! {
                fields {
                    "action" => "uninstalled",
                    "label" => label.as_str(),
                    "mechanism" => mechanism.as_str(),
                    "socket_path" => { #(socket_path.display()) },
                }
            },
        }
    }
}
