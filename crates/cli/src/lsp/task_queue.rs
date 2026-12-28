//! Live content-hash [`TaskManifestCache`] and `TrustStore`-gated Phase-2
//! resolver state for `kiban lsp`.

use std::path::Path;

use kiban_core::{
    diagnostic::Diagnostic as KibanDiagnostic,
    pack::PackSource,
    plan::{Plan, ResolvedTaskRow, TaskQueueConfig, TaskQueueOverride},
    trust::TrustLevel,
};
use kiban_engine::{
    engine::effective_disable_from_plan,
    task_queue::{
        ResolverTrustMode, SuppressionSite, TaskIndexLoadResult, TaskManifestCache,
        audit_suppression_sites, collect_buffer_inline_sites,
    },
};
use kiban_luau::worker::{Phase2Budget, TaskResolverRequest, run_task_queue_resolvers};

/// Owns the LSP session's [`TaskManifestCache`] and trusted Phase-2 task
/// resolver rows.
pub(super) struct LspTaskQueueState {
    cli_override: TaskQueueOverride,
    config: TaskQueueConfig,
    cache: TaskManifestCache,
    resolved_rows: Vec<ResolvedTaskRow>,
    resolved_for_trusted: bool,
}

impl LspTaskQueueState {
    /// Builds an [`LspTaskQueueState`] from the loaded workspace plan and CLI
    /// overrides.
    pub(super) fn from_plan(plan: &Plan, cli_override: TaskQueueOverride) -> Self {
        let config = resolve_config(plan, &cli_override);
        Self {
            cli_override,
            config,
            cache: TaskManifestCache::new(),
            resolved_rows: Vec::new(),
            resolved_for_trusted: false,
        }
    }

    /// Rebuilds the active config after a `.kiban/init.luau` reload while
    /// preserving unchanged BLAKE3 manifest cache entries.
    pub(super) fn rebuild(&mut self, plan: &Plan) {
        self.config = resolve_config(plan, &self.cli_override);
        self.resolved_rows.clear();
        self.resolved_for_trusted = false;
    }

    /// Clears cached Phase-2 resolver rows so the next check re-runs the hook
    /// if trusted.
    pub(super) fn reset_resolver_cache(&mut self) {
        self.resolved_rows.clear();
        self.resolved_for_trusted = false;
    }

    /// Returns `true` when `rel_path` matches any configured local task
    /// manifest source while task-queue validation is active.
    pub(super) fn is_task_source_path(&self, rel_path: &str) -> bool {
        if !self.config.is_enabled() {
            return false;
        }
        let target = normalize_rel(rel_path);
        self.config
            .effective_sources()
            .iter()
            .any(|src| normalize_rel(src) == target)
    }

    /// Applies a live edit (or clears an override on close) to a task manifest
    /// source and returns any parse diagnostics for that manifest.
    pub(super) fn on_source_edit(
        &mut self,
        repo_root: &Path,
        rel_path: &str,
        live_text: Option<String>,
        plan: &Plan,
        pack_source: &dyn PackSource,
        trust: TrustLevel,
    ) -> Vec<KibanDiagnostic> {
        self.cache.set_live_override(rel_path, live_text);
        self.cache.invalidate(rel_path);
        let loaded = self.load_index(repo_root, plan, pack_source, trust);
        let target = normalize_rel(rel_path);
        loaded
            .diagnostics
            .into_iter()
            .filter(|diag| normalize_rel(&diag.path) == target)
            .collect()
    }

    /// Audits inline `kiban-disable` suppressions in one open source buffer
    /// against the cached [`TaskIndex`].
    pub(super) fn audit_buffer(
        &mut self,
        repo_root: &Path,
        plan: &Plan,
        pack_source: &dyn PackSource,
        trust: TrustLevel,
        rel_path: &str,
        source: &str,
    ) -> Vec<KibanDiagnostic> {
        if !self.config.is_enabled() {
            return Vec::new();
        }
        let disable_cfg = effective_disable_from_plan(plan);
        let sites = collect_buffer_inline_sites(rel_path, source, &disable_cfg);
        self.audit_sites(repo_root, plan, pack_source, trust, &sites)
    }

    /// Audits `# task:` links in a single nested `.kibanignore` file.
    pub(super) fn audit_sites(
        &mut self,
        repo_root: &Path,
        plan: &Plan,
        pack_source: &dyn PackSource,
        trust: TrustLevel,
        sites: &[SuppressionSite],
    ) -> Vec<KibanDiagnostic> {
        if !self.config.is_enabled() || sites.is_empty() {
            return Vec::new();
        }
        let trust_mode = self.resolver_trust_mode(trust);
        if trust_mode == ResolverTrustMode::ResolverBlocked
            && self.config.effective_sources().is_empty()
        {
            return Vec::new();
        }
        let loaded = self.load_index(repo_root, plan, pack_source, trust);
        audit_suppression_sites(&self.config, &loaded.index, sites, trust_mode).unwrap_or_default()
    }

    fn load_index(
        &mut self,
        repo_root: &Path,
        plan: &Plan,
        pack_source: &dyn PackSource,
        trust: TrustLevel,
    ) -> TaskIndexLoadResult {
        self.refresh_resolver_rows(repo_root, plan, pack_source, trust);
        self.cache
            .load_index(repo_root, &self.config, &self.resolved_rows)
    }

    fn refresh_resolver_rows(
        &mut self,
        repo_root: &Path,
        plan: &Plan,
        pack_source: &dyn PackSource,
        trust: TrustLevel,
    ) {
        if !self.config.has_resolver || trust != TrustLevel::Trusted {
            self.resolved_rows.clear();
            self.resolved_for_trusted = false;
            return;
        }
        if self.resolved_for_trusted {
            return;
        }
        let sources = self.config.effective_sources();
        if let Ok(rows) = run_task_queue_resolvers(&TaskResolverRequest {
            repo_root,
            plan,
            pack_source,
            sources: &sources,
            budget: Phase2Budget::default(),
        }) {
            self.resolved_rows = rows;
            self.resolved_for_trusted = true;
        }
    }

    const fn resolver_trust_mode(&self, trust: TrustLevel) -> ResolverTrustMode {
        if self.config.has_resolver && !matches!(trust, TrustLevel::Trusted) {
            ResolverTrustMode::ResolverBlocked
        } else {
            ResolverTrustMode::Complete
        }
    }
}

fn resolve_config(plan: &Plan, cli_override: &TaskQueueOverride) -> TaskQueueConfig {
    let mut cfg = plan.task_queue.clone();
    let _ = cfg.apply_cli_override(cli_override);
    cfg
}

fn normalize_rel(raw: &str) -> String {
    let posix = raw.replace('\\', "/");
    let mut trimmed = posix.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed.trim_start_matches('/').to_owned()
}
