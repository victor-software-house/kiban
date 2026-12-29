//! Layer-2 bridge calls for CLI commands.

use std::{collections::BTreeSet, fmt::Write as _, fs, path::Path};

use anyhow::Result;
use kiban_arch::{ArchitectureReport, ConfidenceStep};
use kiban_core::{
    diagnostic::sort_diagnostics,
    plan::{FileEditPlan, GrammarsCliOverrides, Plan},
    trust::TrustLevel,
};
use kiban_duplicates::refactor::TypeOracle;
use kiban_engine::engine::CheckReport;
use kiban_index::FileIndexEntry;
use kiban_lsp_client::{
    CallDirection, CliLspOverride, ExecutionSurface, LspBridge, LspBridgeConfig, SurfaceMode,
};
use kiban_syntax::lang::Language;

use crate::{cli::LspBridgeArgs, commands::refactor::RefactorCliOutcome};

/// [`TypeOracle`] backed by a live [`LspBridge`] (`hover` + `inlayHint`).
///
/// Queries the external language server lazily only when syntax-only analysis
/// cannot prove a concrete type annotation.
pub(crate) struct LspTypeOracle<'a> {
    bridge: &'a mut LspBridge,
}

impl<'a> LspTypeOracle<'a> {
    /// Wraps `bridge` as a [`TypeOracle`].
    pub(crate) const fn new(bridge: &'a mut LspBridge) -> Self {
        Self { bridge }
    }
}

impl TypeOracle for LspTypeOracle<'_> {
    fn resolve_type(
        &mut self,
        lang: Language,
        rel_path: &str,
        source: &str,
        byte_offset: usize,
    ) -> Option<String> {
        if self.bridge.mode() == SurfaceMode::Off {
            return None;
        }
        self.bridge
            .hover_signature(lang.as_str(), rel_path, source, byte_offset)
            .map(|hover| hover.text)
    }
}

/// Builds a lazy [`LspBridge`] for a manual CLI command.
///
/// Manual CLI runs never need workspace trust.
pub(crate) fn open_cli_bridge(
    repo_root: &Path,
    plan: &Plan,
    surface: ExecutionSurface,
    flags: LspBridgeArgs,
) -> Result<LspBridge> {
    let cli_override = CliLspOverride::from(flags);
    let cfg = if cli_override == CliLspOverride::ForceOff {
        LspBridgeConfig {
            enabled: false,
            ..LspBridgeConfig::default()
        }
    } else {
        LspBridgeConfig::from_plan(plan)?
    };
    Ok(LspBridge::new(
        repo_root.to_path_buf(),
        cfg,
        surface,
        cli_override,
        TrustLevel::Trusted,
    ))
}

/// Fills helper param types in `outcome` via `hover` and `inlayHint`.
pub(crate) fn enrich_refactor_outcome(
    repo_root: &Path,
    bridge: &mut LspBridge,
    outcome: &mut RefactorCliOutcome,
) {
    let Some(edit_plan) = outcome
        .edit_plan
        .as_mut()
        .filter(|_| bridge.mode() != SurfaceMode::Off)
    else {
        return;
    };

    let mut updated_files = Vec::with_capacity(edit_plan.files.len());
    for file_plan in &edit_plan.files {
        let rel = file_plan.file_path.to_string_lossy().into_owned();
        let Some(lang) = Language::from_path(&file_plan.file_path) else {
            updated_files.push(file_plan.clone());
            continue;
        };
        let Ok(source) = fs::read_to_string(repo_root.join(&rel)) else {
            updated_files.push(file_plan.clone());
            continue;
        };

        let mut new_edits = file_plan.edits.clone();
        for edit in &mut new_edits {
            if !edit.replacement.contains(": impl std::fmt::Display")
                && !edit.replacement.contains(": any")
                && !edit.replacement.contains(": unknown")
            {
                continue;
            }
            if let Some(concrete) =
                query_candidate_signature(bridge, lang.as_str(), &rel, &source, edit.start)
            {
                edit.replacement = edit
                    .replacement
                    .replace(": impl std::fmt::Display", &format!(": {concrete}"))
                    .replace(": unknown", &format!(": {concrete}"))
                    .replace(": any", &format!(": {concrete}"));
            }
        }

        if let Ok(rebuilt) = FileEditPlan::new(file_plan.file_path.clone(), &source, new_edits) {
            updated_files.push(rebuilt);
        } else {
            updated_files.push(file_plan.clone());
        }
    }

    edit_plan.files = updated_files;
}

fn query_candidate_signature(
    bridge: &mut LspBridge,
    lang: &str,
    rel_path: &str,
    source: &str,
    byte_offset: usize,
) -> Option<String> {
    if let Some(hover) = bridge.hover_signature(lang, rel_path, source, byte_offset) {
        return Some(hover.text);
    }
    let line_idx = source
        .get(..byte_offset.min(source.len()))
        .map_or(0, |prefix| prefix.bytes().filter(|&b| b == b'\n').count());
    let line_u32 = u32::try_from(line_idx).unwrap_or(0);
    bridge
        .inlay_hints(lang, rel_path, source, line_u32, line_u32.saturating_add(5))
        .into_iter()
        .next()
        .map(|hint| hint.label)
}

/// Checks dead-code hits via references and pulls server diagnostics.
pub(crate) fn enrich_arch_report(
    repo_root: &Path,
    bridge: &mut LspBridge,
    report: &mut ArchitectureReport,
    entries: &[FileIndexEntry],
) {
    if bridge.mode() == SurfaceMode::Off {
        return;
    }

    let mut kept_findings = Vec::with_capacity(report.reachability.findings.len());
    let mut removed_symbols = BTreeSet::new();
    let mut boosted_symbols: Vec<(String, String, i32, i32)> = Vec::new();

    for mut finding in report.reachability.findings.drain(..) {
        let Some(lang) = Language::from_path(Path::new(&finding.path)) else {
            kept_findings.push(finding);
            continue;
        };
        let Ok(source) = fs::read_to_string(repo_root.join(&finding.path)) else {
            kept_findings.push(finding);
            continue;
        };

        let refs = bridge.references(
            lang.as_str(),
            &finding.path,
            &source,
            finding.span.byte_start,
        );
        let callers = bridge.call_hierarchy(
            lang.as_str(),
            &finding.path,
            &source,
            finding.span.byte_start,
            CallDirection::Incoming,
        );

        let has_live_ref = refs.as_ref().is_some_and(|r| !r.is_empty())
            || callers.as_ref().is_some_and(|c| !c.is_empty());
        if has_live_ref {
            removed_symbols.insert((finding.path.clone(), finding.symbol.clone()));
            continue;
        }
        if refs.is_some() && finding.confidence < 100 {
            let old = finding.confidence;
            let delta = 100 - old;
            finding.confidence = 100;
            finding.explain.push(ConfidenceStep {
                label: "lsp:zero_references".to_owned(),
                delta,
            });
            boosted_symbols.push((finding.path.clone(), finding.symbol.clone(), old, delta));
        }
        kept_findings.push(finding);
    }
    report.reachability.findings = kept_findings;

    if !removed_symbols.is_empty() {
        report.diagnostics.retain(|diag| {
            !(diag.rule_id.starts_with("arch/reachability/")
                && removed_symbols
                    .iter()
                    .any(|(p, sym)| &diag.path == p && diag.message.contains(&format!("`{sym}`"))))
        });
    }
    for (path, sym, old, delta) in boosted_symbols {
        let needle = format!("`{sym}`");
        let old_tag = format!("(confidence {old})");
        for diag in &mut report.diagnostics {
            if diag.rule_id.starts_with("arch/reachability/")
                && diag.path == path
                && diag.message.contains(&needle)
            {
                diag.message = diag.message.replace(&old_tag, "(confidence 100)");
                if let Some(note) = diag.note.as_mut() {
                    let _ = write!(note, " lsp:zero_references(+{delta})");
                }
            }
        }
    }

    pull_candidate_arch_diagnostics(repo_root, bridge, report, entries);
    sort_diagnostics(&mut report.diagnostics);
}

const MAX_CANDIDATE_DIAG_FILES: usize = 16;

fn pull_candidate_arch_diagnostics(
    repo_root: &Path,
    bridge: &mut LspBridge,
    report: &mut ArchitectureReport,
    entries: &[FileIndexEntry],
) {
    let mut candidate_paths: BTreeSet<&str> = report
        .diagnostics
        .iter()
        .map(|d| d.path.as_str())
        .chain(report.reachability.findings.iter().map(|f| f.path.as_str()))
        .collect();
    if candidate_paths.is_empty() {
        candidate_paths.extend(
            entries
                .iter()
                .take(MAX_CANDIDATE_DIAG_FILES)
                .map(|e| e.path.as_str()),
        );
    }

    let mut degraded_langs: BTreeSet<&str> = BTreeSet::new();
    let mut pulled = Vec::new();
    for entry in entries
        .iter()
        .filter(|e| candidate_paths.contains(e.path.as_str()))
        .take(MAX_CANDIDATE_DIAG_FILES)
    {
        let lang_key = entry.lang.as_key();
        if degraded_langs.contains(lang_key) {
            continue;
        }
        let Ok(source) = fs::read_to_string(repo_root.join(&entry.path)) else {
            continue;
        };
        let notes_before = bridge.evidence_notes().len();
        pulled.extend(bridge.pull_diagnostics(lang_key, &entry.path, &source));
        if bridge.evidence_notes().len() > notes_before {
            degraded_langs.insert(lang_key);
        }
    }
    report.diagnostics.extend(pulled);
}

/// Runs Layer-2 checks inside `kiban check` when sockets or `--lsp` are active.
pub(crate) fn enrich_check_report(
    repo_root: &Path,
    plan: &Plan,
    flags: LspBridgeArgs,
    report: &mut CheckReport,
) -> Result<()> {
    let mut bridge = open_cli_bridge(repo_root, plan, ExecutionSurface::CliCheck, flags)?;
    if bridge.mode() == SurfaceMode::Off {
        return Ok(());
    }

    let mut candidate_paths = BTreeSet::new();
    for diag in &report.diagnostics {
        candidate_paths.insert(diag.path.clone());
    }
    // Also inspect top-level configured languages when a warm socket or
    // explicit `--lsp` was requested, even on otherwise clean repos.
    if candidate_paths.is_empty()
        && let Ok(entries) = fs::read_dir(repo_root.join("src"))
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && let Ok(rel) = path.strip_prefix(repo_root)
            {
                candidate_paths.insert(rel.to_string_lossy().into_owned());
            }
        }
    }

    let effective_grammars = plan
        .resolve_grammars_config(&GrammarsCliOverrides::default())
        .ok()
        .filter(|cfg| !cfg.disable_dynamic);

    for rel in candidate_paths {
        let lang_key = Language::from_path(Path::new(&rel))
            .map(Language::as_str)
            .or_else(|| {
                effective_grammars
                    .as_ref()
                    .and_then(|cfg| cfg.find_by_path(Path::new(&rel)).map(|(id, _)| id))
            });
        let Some(lang_key) = lang_key else {
            continue;
        };
        let Ok(source) = fs::read_to_string(repo_root.join(&rel)) else {
            continue;
        };
        let _ = bridge.semantic_tokens(lang_key, &rel, &source);
        let diags = bridge.pull_diagnostics(lang_key, &rel, &source);
        report.diagnostics.extend(diags);
    }

    sort_diagnostics(&mut report.diagnostics);
    Ok(())
}

#[cfg(all(test, unix))]
mod tests;
