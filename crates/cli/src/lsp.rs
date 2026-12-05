//! LSP server for `kiban lsp`.

mod convert;
mod session;

use std::path::PathBuf;

use kiban_core::error::KibanError;
use kiban_core::private_io;
use lsp_server::Connection;
use lsp_types::{
    CodeActionProviderCapability, InitializeParams, OneOf, SaveOptions, ServerCapabilities,
    TextDocumentSyncCapability, TextDocumentSyncKind, TextDocumentSyncOptions,
    TextDocumentSyncSaveOptions,
};

use self::convert::resolve_workspace_root;
use self::session::LspSession;

/// Options for one `kiban lsp` server run.
#[derive(Debug, Default, Clone)]
pub struct LspOptions {
    /// Explicit repo root overriding LSP `workspaceFolders` or `rootUri`.
    pub root_override: Option<PathBuf>,
    /// Optional path to the trust file instead of the user state path.
    pub trust_file: Option<PathBuf>,
    /// Optional cache dir for hashed `--config` files.
    pub cfg_cache_dir: Option<PathBuf>,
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
        .map_err(|err| KibanError::Eval(format!("LSP I/O thread failed: {err}")))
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
        .map_err(|err| KibanError::Eval(format!("failed to encode LSP capabilities: {err}")))?;
    let init_value = connection
        .initialize(encoded_caps)
        .map_err(|err| KibanError::Eval(format!("LSP initialize failed: {err}")))?;
    let init_params: InitializeParams = serde_json::from_value(init_value)
        .map_err(|err| KibanError::Eval(format!("invalid LSP InitializeParams: {err}")))?;

    let root = resolve_workspace_root(&init_params, options.root_override.as_deref())?;
    let mut session = LspSession::new(
        root,
        options.trust_file.clone(),
        options.cfg_cache_dir.clone(),
    )?;
    session.run(connection)
}

fn server_capabilities() -> ServerCapabilities {
    ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Options(
            TextDocumentSyncOptions {
                open_close: Some(true),
                change: Some(TextDocumentSyncKind::FULL),
                save: Some(TextDocumentSyncSaveOptions::SaveOptions(SaveOptions {
                    include_text: Some(true),
                })),
                ..TextDocumentSyncOptions::default()
            },
        )),
        code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
        document_formatting_provider: Some(OneOf::Left(true)),
        ..ServerCapabilities::default()
    }
}
