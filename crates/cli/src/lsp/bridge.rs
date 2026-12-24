//! Trust-gated bridge calls for `kiban lsp`.

use std::path::Path;

use kiban_core::diagnostic::Diagnostic;
use kiban_core::plan::Plan;
use kiban_core::trust::TrustLevel;
use kiban_lsp_client::{CliLspOverride, ExecutionSurface, LspBridge, LspBridgeConfig};
use kiban_syntax::lang::Language;

/// Pulls Layer-2 diagnostics for one open buffer inside `kiban lsp`.
///
/// Untrusted repos never spawn external servers and keep Layer-1 checks only.
#[must_use]
pub(super) fn pull_lsp_bridge_diagnostics(
    repo_root: &Path,
    plan: &Plan,
    trust_level: TrustLevel,
    rel_path: &str,
    source: &str,
) -> Vec<Diagnostic> {
    let Ok(cfg) = LspBridgeConfig::from_plan(plan) else {
        return Vec::new();
    };
    let Some(lang) = Language::from_path(Path::new(rel_path)) else {
        return Vec::new();
    };
    let mut bridge = LspBridge::new(
        repo_root.to_path_buf(),
        cfg,
        ExecutionSurface::LspServer,
        CliLspOverride::Inherit,
        trust_level,
    );
    bridge.pull_diagnostics(lang.as_key(), rel_path, source)
}
