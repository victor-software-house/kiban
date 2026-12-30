//! LSP server for `kiban lsp`.

mod bridge;
mod convert;
mod extract_action;
mod ignore;
mod proto;
mod session;
mod task_queue;
mod trust;
mod views;
mod workspace;

use std::path::PathBuf;

use bok::Builder;
use clap::Args;
use kiban_core::{
    error::KibanError,
    plan::{GrammarsCliOverrides, NestedIgnoreOverride, TaskQueueOverride},
    private_io,
};
use lsp_server::Connection;

pub use self::convert::edit_plan_to_workspace_edit_json;
use self::{
    convert::resolve_workspace_root,
    proto::{
        CODE_ACTION_KIND_ORGANIZE_IMPORTS, CODE_ACTION_KIND_QUICKFIX,
        CODE_ACTION_KIND_REFACTOR_EXTRACT, CodeActionOptions, InitializeParams, SYNC_KIND_FULL,
        SaveOptions, ServerCapabilities, TextDocumentSyncOptions,
    },
    session::LspSession,
};

/// Runtime policy flags shared between `kiban lsp` CLI args and `LspOptions`.
#[derive(Debug, Default, Clone, Args)]
pub struct LspSessionFlags {
    /// Debounce delay in milliseconds before cross-file peer refresh runs.
    #[arg(long, value_name = "MS")]
    pub debounce_ms: Option<u64>,
    /// Run cross-file peer checks even while the active buffer has syntax
    /// errors.
    #[arg(long)]
    pub no_skip_peers_on_syntax_error: bool,
    /// Disable attaching to external language servers.
    #[arg(long)]
    pub no_lsp: bool,
}

/// Options for one `kiban lsp` server run.
#[derive(Debug, Default, Clone, Builder)]
#[bok(on(_, default))]
pub struct LspOptions {
    /// Explicit repo root overriding LSP `workspaceFolders` or `rootUri`.
    pub root_override: Option<PathBuf>,
    /// Optional path to the trust file instead of the user state path.
    pub trust_file: Option<PathBuf>,
    /// Optional cache dir for hashed `--config` files.
    pub cfg_cache_dir: Option<PathBuf>,
    /// Shared CLI session behavior flags (debounce, peer errors, external LSP).
    pub flags: LspSessionFlags,
    /// Optional CLI overrides for nested ignore file walking.
    pub nested_ignore: NestedIgnoreOverride,
    /// Optional CLI overrides for task-queue suppression validation.
    pub task_queue: TaskQueueOverride,
    /// Optional CLI overrides for dynamic Tree-sitter grammar loading.
    pub grammars: GrammarsCliOverrides,
}

/// Starts `kiban lsp` over standard input and output.
///
/// # Errors
///
/// Returns [`KibanError`] if the server loop or I/O threads fail.
pub fn run_stdio(options: &LspOptions) -> Result<(), KibanError> {
    private_io::harden_server_process();
    let (connection, io_threads) = Connection::stdio();
    let result = serve_connection(&connection, options);
    drop(connection);
    result?;
    io_threads
        .join()
        .map_err(|err| KibanError::operation("LSP I/O thread failed", err))
}

/// Runs the LSP server loop over any `lsp_server::Connection` (stdio or
/// memory).
///
/// # Errors
///
/// Returns [`KibanError`] if the initialize handshake or main loop fails.
pub fn serve_connection(connection: &Connection, options: &LspOptions) -> Result<(), KibanError> {
    let capabilities = server_capabilities();
    let encoded_caps = serde_json::to_value(&capabilities)
        .map_err(|err| KibanError::serialization("LSP capabilities", err))?;
    let init_value = connection
        .initialize(encoded_caps)
        .map_err(|err| KibanError::lsp("initialize", err))?;
    let init_params: InitializeParams = serde_json::from_value(init_value)
        .map_err(|err| KibanError::parse("LSP InitializeParams", err))?;

    let root = resolve_workspace_root(&init_params, options.root_override.as_deref())?;
    let file_create_support = init_params.file_create_support();
    let mut session = LspSession::new(root, options, file_create_support)?;
    session.run(connection)
}

fn server_capabilities() -> ServerCapabilities {
    ServerCapabilities {
        text_document_sync: TextDocumentSyncOptions {
            open_close: true,
            change: SYNC_KIND_FULL,
            save: SaveOptions { include_text: true },
        },
        code_action_provider: CodeActionOptions {
            supported_categories: vec![
                CODE_ACTION_KIND_QUICKFIX.to_owned(),
                CODE_ACTION_KIND_REFACTOR_EXTRACT.to_owned(),
                CODE_ACTION_KIND_ORGANIZE_IMPORTS.to_owned(),
            ],
            resolve_provider: true,
        },
        document_formatting_provider: true,
    }
}
