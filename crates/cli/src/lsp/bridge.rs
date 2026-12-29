//! Trust-gated, session-scoped bridge wrapper for `kiban lsp`.

use std::path::Path;

use kiban_core::{
    diagnostic::Diagnostic,
    plan::{GrammarsCliOverrides, Plan},
    trust::TrustLevel,
};
use kiban_lsp_client::{CliLspOverride, ExecutionSurface, LspBridge, LspBridgeConfig};
use kiban_syntax::lang::Language;

/// Whether external language servers may attach during an LSP session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExternalBridgePolicy {
    Enabled,
    Disabled,
}

/// Long-lived bridge handle reused across `kiban lsp` evaluations.
#[derive(Default)]
pub(super) struct SessionLspBridge {
    active: Option<(TrustLevel, LspBridge)>,
}

impl SessionLspBridge {
    /// Drops any cached bridge when the workspace plan reloads.
    pub(super) fn reset(&mut self) {
        self.active = None;
    }

    /// Pulls Layer-2 diagnostics for one open buffer inside `kiban lsp`.
    ///
    /// Untrusted repos never spawn external servers and keep Layer-1 checks
    /// only.
    pub(super) fn pull_diagnostics(
        &mut self,
        repo_root: &Path,
        plan: &Plan,
        trust_level: TrustLevel,
        policy: ExternalBridgePolicy,
        rel_path: &str,
        source: &str,
    ) -> Vec<Diagnostic> {
        let Some(lang_key) = (policy == ExternalBridgePolicy::Enabled)
            .then(|| {
                Language::from_path(Path::new(rel_path))
                    .map(|lang| lang.as_str().to_owned())
                    .or_else(|| {
                        plan.resolve_grammars_config(&GrammarsCliOverrides::default())
                            .ok()
                            .filter(|cfg| !cfg.disable_dynamic)
                            .and_then(|cfg| {
                                cfg.find_by_path(Path::new(rel_path))
                                    .map(|(id, _)| id.to_owned())
                            })
                    })
            })
            .flatten()
        else {
            return Vec::new();
        };
        let needs_rebuild = !matches!(self.active, Some((cached, _)) if cached == trust_level);
        if needs_rebuild {
            self.active = LspBridgeConfig::from_plan(plan).ok().map(|cfg| {
                let bridge = LspBridge::new(
                    repo_root.to_path_buf(),
                    cfg,
                    ExecutionSurface::LspServer,
                    CliLspOverride::Inherit,
                    trust_level,
                );
                (trust_level, bridge)
            });
        }
        self.active.as_mut().map_or_else(Vec::new, |(_, bridge)| {
            bridge.pull_diagnostics(&lang_key, rel_path, source)
        })
    }
}
