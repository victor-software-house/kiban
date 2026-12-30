//! CLI flags for workspace plans, trust, size checks, IDE, LSP, and MCP.

use std::path::PathBuf;

use clap::{Args, Subcommand, ValueHint};

use super::{DynamicGrammarArgs, NestedIgnoreArgs, TaskQueueArgs};
use crate::lsp::LspSessionFlags;

/// Arguments for `kiban ide`.
#[derive(Debug, Args)]
pub struct IdeArgs {
    /// IDE setup subcommand.
    #[command(subcommand)]
    pub command: IdeCommand,
}

/// Subcommands under `kiban ide`.
#[derive(Debug, Subcommand)]
pub enum IdeCommand {
    /// Write merged Luau types, baseline schema, and user tombi config.
    Setup(IdeSetupArgs),
}

/// Arguments for `kiban ide setup`.
#[derive(Debug, Args)]
pub struct IdeSetupArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
}

/// Arguments for `kiban lsp`.
#[derive(Debug, Args)]
pub struct LspArgs {
    /// Repo root overriding LSP `workspaceFolders` or `rootUri`.
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Runtime session behavior flags.
    #[command(flatten)]
    pub flags: LspSessionFlags,
    /// Nested per-folder ignore file flags.
    #[command(flatten)]
    pub nested_ignore: NestedIgnoreArgs,
    /// Task-queue suppression validation flags.
    #[command(flatten)]
    pub task_queue: TaskQueueArgs,
    /// Dynamic Tree-sitter grammar loading flags.
    #[command(flatten)]
    pub grammars: DynamicGrammarArgs,
}

/// Arguments for `kiban plan`.
#[derive(Debug, Args)]
pub struct PlanArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Print only the sorted list of tools needed for this filter.
    #[arg(long)]
    pub tools: bool,
    /// Named profile to filter active checks and tools.
    #[arg(long, value_name = "NAME")]
    pub profile: Option<String>,
    /// Named component to filter active checks and tools.
    #[arg(long, value_name = "NAME")]
    pub component: Option<String>,
    /// Named overlay merged on top of the selected profile.
    #[arg(long, value_name = "NAME")]
    pub overlay: Option<String>,
}

/// Arguments for `kiban check-size`.
#[derive(Debug, Args)]
pub struct CheckSizeArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Override maximum compressed archive size in bytes.
    #[arg(long, value_name = "BYTES")]
    pub compressed_max_bytes: Option<u64>,
    /// Override maximum unpacked binary size in bytes.
    #[arg(long, value_name = "BYTES")]
    pub unpacked_max_bytes: Option<u64>,
    /// Override gzip compression level (`1` through `9`).
    #[arg(long, value_name = "LEVEL")]
    pub compression_level: Option<u8>,
    /// Override headroom warning ratio (`0.0 < ratio <= 1.0`).
    #[arg(long, value_name = "RATIO")]
    pub warn_ratio: Option<f64>,
    /// Path to the stripped release binary (defaults to
    /// `target/release/kiban`).
    #[arg(value_name = "BINARY", value_hint = ValueHint::FilePath)]
    pub binary: Option<PathBuf>,
}

/// Arguments for `kiban trust`.
#[derive(Debug, Args)]
pub struct TrustArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Revoke trust for the repo.
    #[arg(long, conflicts_with_all = ["status", "list"])]
    pub revoke: bool,
    /// Print whether the repo is trusted or untrusted.
    #[arg(long, conflicts_with_all = ["revoke", "list"])]
    pub status: bool,
    /// List all trusted repo paths.
    #[arg(long, conflicts_with_all = ["revoke", "status"])]
    pub list: bool,
}

/// Arguments for `kiban mcp`.
#[derive(Debug, Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Clap boolean flags select daemon, direct stdio, and service install modes"
)]
pub struct McpArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Comma-separated deny-first tool mask (for example
    /// `"-*,kiban_preflight,kiban_symbols"`).
    #[arg(long, value_name = "MASK")]
    pub tools: Option<String>,
    /// Run the shared MCP daemon over a private `0600` Unix domain socket.
    #[arg(long, conflicts_with_all = ["no_daemon", "install_service", "uninstall_service"])]
    pub daemon: bool,
    /// Run MCP directly in-process over stdio without bridging to a daemon.
    #[arg(long, conflicts_with_all = ["daemon", "managed", "install_service", "uninstall_service"])]
    pub no_daemon: bool,
    /// Explicit private Unix socket path for daemon or bridge mode.
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub socket: Option<PathBuf>,
    /// Exit the daemon after N seconds with no active requests (`0` disables).
    #[arg(long, value_name = "SECS")]
    pub idle_timeout: Option<u64>,
    /// Bind a managed private socket instead of adopting a service-manager fd.
    #[arg(long, requires = "daemon")]
    pub managed: bool,
    /// Install the socket-activated MCP daemon service (`launchd` or `systemd
    /// --user`).
    #[arg(long, conflicts_with_all = ["daemon", "no_daemon", "uninstall_service"])]
    pub install_service: bool,
    /// Remove the socket-activated MCP daemon service and clean up its socket.
    #[arg(long, conflicts_with_all = ["daemon", "no_daemon", "install_service"])]
    pub uninstall_service: bool,
}
