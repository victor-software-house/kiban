//! Service install, removal, and unit rendering for `kiban mcp --daemon`.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use kiban_core::daemon_os::remove_if_present;
use unixd_service::{self as service, Service};

use super::{McpDaemonConfig, McpDaemonError};
use crate::commands::mcp::{McpServiceOutcome, ServiceMechanism};

/// Installs the user service that runs `<program> mcp --daemon`.
///
/// # Errors
///
/// Returns [`McpDaemonError::Service`] if writing or loading units fails.
pub fn install_mcp_service(
    program: &Path,
    config: &McpDaemonConfig,
) -> Result<McpServiceOutcome, McpDaemonError> {
    let socket_path = config.resolve_socket_path("kiban");
    let svc = config.service("kiban");
    let options = config.resolved_install_options("kiban");
    let args = service_exec_args();
    service::install(&svc, program, &args, &options)?;
    Ok(McpServiceOutcome::Installed {
        label: svc.label(),
        socket_path,
        socket_name: config.socket_name().to_owned(),
        mechanism: default_platform_mechanism(),
        status: "installed".to_owned(),
    })
}

/// Removes the user service and any leftover socket file.
///
/// # Errors
///
/// Returns [`McpDaemonError::Service`] or [`McpDaemonError::Io`] if removal
/// fails.
pub fn uninstall_mcp_service(
    config: &McpDaemonConfig,
) -> Result<McpServiceOutcome, McpDaemonError> {
    let socket_path = config.resolve_socket_path("kiban");
    let svc = config.service("kiban");
    service::uninstall(&svc)?;
    remove_if_present(&socket_path).map_err(|source| McpDaemonError::Io {
        context: "removing MCP socket",
        source,
    })?;
    Ok(McpServiceOutcome::Uninstalled {
        label: svc.label(),
        socket_path,
        mechanism: default_platform_mechanism(),
    })
}

/// Renders Linux `systemd --user` units without calling `systemctl`.
///
/// # Errors
///
/// Returns [`McpDaemonError::Service`] if rendering fails.
#[cfg(target_os = "linux")]
#[cfg_attr(docsrs, doc(cfg(target_os = "linux")))]
pub fn render_systemd_unit_set(
    program: &Path,
    config: &McpDaemonConfig,
) -> Result<(Vec<(String, String)>, String), McpDaemonError> {
    let svc = config.service("kiban");
    let primary = render_primary_socket(&svc, config);
    let options = config.resolved_install_options("kiban");
    let args = service_exec_args();
    Ok(service::render_systemd_unit_set(
        &svc, &primary, program, &args, &options,
    )?)
}

/// Renders the macOS `LaunchAgent` XML plist without calling `launchctl`.
///
/// # Errors
///
/// Returns [`McpDaemonError::Service`] if encoding fails.
#[cfg(target_os = "macos")]
#[cfg_attr(docsrs, doc(cfg(target_os = "macos")))]
pub fn render_launchd_plist(
    program: &Path,
    config: &McpDaemonConfig,
) -> Result<String, McpDaemonError> {
    let svc = config.service("kiban");
    let primary = render_primary_socket(&svc, config);
    let options = config.resolved_install_options("kiban");
    let args = service_exec_args();
    Ok(service::render_launchd_plist(
        &svc, &primary, program, &args, &options,
    )?)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn render_primary_socket(svc: &Service, config: &McpDaemonConfig) -> PathBuf {
    let mcp_socket = config.resolve_socket_path("kiban");
    svc.socket_path().unwrap_or_else(|_| {
        mcp_socket.parent().map_or_else(
            || PathBuf::from(format!("{}.sock", svc.label())),
            |dir| dir.join(format!("{}.sock", svc.label())),
        )
    })
}

fn service_exec_args() -> [OsString; 2] {
    [OsString::from("mcp"), OsString::from("--daemon")]
}

const fn default_platform_mechanism() -> ServiceMechanism {
    if cfg!(target_os = "macos") {
        ServiceMechanism::LaunchAgent
    } else {
        ServiceMechanism::SystemdUser
    }
}
