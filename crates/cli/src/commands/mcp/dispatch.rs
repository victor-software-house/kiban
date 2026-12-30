//! CLI mode routing for `kiban mcp`.

#[cfg(feature = "mcp-daemon")]
use std::{env, path};

use anyhow::{Result, anyhow};

#[cfg(feature = "mcp-daemon")]
use super::daemon::{
    McpDaemonConfig, ServeMode, bridge_stdio_confined, bridge_stdio_with_default_dir,
    daemon_accepts_root, install_mcp_service, is_daemon_socket_live, serve_daemon_until_signal,
    uninstall_mcp_service,
};
use super::{McpConfig, SymbolicMcpServer};
use crate::{
    cli::{CliOutput, EmptyOutcome, McpArgs, resolve_root},
    commands::index_cache::load_plan_or_default,
};

#[derive(Clone, Copy)]
enum McpCommandMode {
    InstallService,
    UninstallService,
    Daemon,
    StdioDirect,
    StdioAuto,
}

pub(crate) fn run_mcp_cmd(args: McpArgs) -> Result<CliOutput> {
    let mode = match (
        args.install_service,
        args.uninstall_service,
        args.daemon,
        args.no_daemon,
    ) {
        (true, _, _, _) => McpCommandMode::InstallService,
        (false, true, _, _) => McpCommandMode::UninstallService,
        (false, false, true, _) => McpCommandMode::Daemon,
        (false, false, false, true) => McpCommandMode::StdioDirect,
        (false, false, false, false) => McpCommandMode::StdioAuto,
    };
    dispatch_mcp_command(mode, args)
}

#[cfg(feature = "mcp-daemon")]
fn dispatch_mcp_command(mode: McpCommandMode, args: McpArgs) -> Result<CliOutput> {
    let explicit_dir = args.dir.is_some();
    let repo_root = resolve_root(args.dir)?;
    let plan = load_plan_or_default(&repo_root).unwrap_or_default();
    let mut cfg = McpConfig::from_plan(&plan);
    let explicit_tools = args.tools.clone();
    if let Some(mask) = args.tools {
        cfg.tool_mask = mask;
    }
    let restrictive_mask = cfg.tool_mask.trim() != "*";
    let explicit_socket = args.socket.is_some();
    let service_dir = explicit_dir
        .then(|| path::absolute(&repo_root))
        .transpose()?;
    let daemon_cfg = McpDaemonConfig::from_mcp_config(&cfg, args.socket, args.idle_timeout)
        .with_service_overrides(explicit_tools, service_dir);
    let serve_mode = if args.managed || explicit_socket {
        ServeMode::Managed
    } else {
        ServeMode::Auto
    };

    match mode {
        McpCommandMode::InstallService => {
            let program = env::current_exe()?;
            let outcome = install_mcp_service(&program, &daemon_cfg)?;
            Ok(CliOutput::McpService(outcome))
        }
        McpCommandMode::UninstallService => {
            let outcome = uninstall_mcp_service(&daemon_cfg)?;
            Ok(CliOutput::McpService(outcome))
        }
        McpCommandMode::Daemon => {
            let server = if explicit_dir {
                SymbolicMcpServer::new(repo_root, cfg)
            } else {
                SymbolicMcpServer::new_daemon(repo_root, cfg)
            };
            serve_daemon_until_signal(server, &daemon_cfg, serve_mode)?;
            Ok(CliOutput::Empty(EmptyOutcome::default()))
        }
        McpCommandMode::StdioDirect => {
            SymbolicMcpServer::new(repo_root, cfg).serve_stdio()?;
            Ok(CliOutput::Empty(EmptyOutcome::default()))
        }
        McpCommandMode::StdioAuto => {
            if explicit_socket && restrictive_mask {
                return Err(anyhow!(
                    "--socket cannot bridge while tool_mask ({:?}) restricts tools; pass --no-daemon or configure the daemon with --tools",
                    cfg.tool_mask
                ));
            }
            let socket_path = daemon_cfg.resolve_socket_path("kiban");
            let should_bridge = explicit_socket
                || (!restrictive_mask
                    && is_daemon_socket_live(&socket_path)
                    && daemon_accepts_root(&daemon_cfg, &repo_root));
            if should_bridge {
                if explicit_socket && !explicit_dir {
                    bridge_stdio_with_default_dir(&daemon_cfg, &repo_root)?;
                } else {
                    bridge_stdio_confined(&daemon_cfg, &repo_root)?;
                }
            } else {
                SymbolicMcpServer::new(repo_root, cfg).serve_stdio()?;
            }
            Ok(CliOutput::Empty(EmptyOutcome::default()))
        }
    }
}

#[cfg(not(feature = "mcp-daemon"))]
fn dispatch_mcp_command(mode: McpCommandMode, args: McpArgs) -> Result<CliOutput> {
    match mode {
        McpCommandMode::InstallService
        | McpCommandMode::UninstallService
        | McpCommandMode::Daemon => Err(anyhow!(
            "MCP daemon transport requires building kiban with `--features mcp-daemon`"
        )),
        McpCommandMode::StdioDirect | McpCommandMode::StdioAuto => {
            if matches!(mode, McpCommandMode::StdioAuto) && args.socket.is_some() {
                return Err(anyhow!(
                    "--socket requires building kiban with `--features mcp-daemon`"
                ));
            }
            let repo_root = resolve_root(args.dir)?;
            let plan = load_plan_or_default(&repo_root).unwrap_or_default();
            let mut cfg = McpConfig::from_plan(&plan);
            if let Some(mask) = args.tools {
                cfg.tool_mask = mask;
            }
            SymbolicMcpServer::new(repo_root, cfg).serve_stdio()?;
            Ok(CliOutput::Empty(EmptyOutcome::default()))
        }
    }
}
