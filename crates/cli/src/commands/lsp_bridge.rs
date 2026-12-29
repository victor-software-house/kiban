//! Layer-2 bridge calls for CLI commands.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    path::{Component, Path, PathBuf},
};

use anyhow::{Result, anyhow};
use kiban_arch::{ArchitectureReport, ConfidenceStep};
use kiban_core::{
    diagnostic::sort_diagnostics,
    plan::{ByteEdit, EditPlan, FileEditPlan, GrammarsCliOverrides, Plan},
    trust::TrustLevel,
};
use kiban_duplicates::refactor::TypeOracle;
use kiban_engine::engine::CheckReport;
use kiban_index::FileIndexEntry;
use kiban_lsp_client::{
    CallDirection, CliLspOverride, ExecutionSurface, LspBridge, LspBridgeConfig, PreparedRename,
    SurfaceMode, WorkspaceTextEdit, position_to_byte_offset,
};
use kiban_syntax::lang::Language;
use serde::Serialize;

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

/// Result of planning a cross-file LSP symbol rename without writing disk.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct RenameSymbolOutcome {
    /// Server-confirmed target range and placeholder, when available.
    pub(crate) prepared: Option<PreparedRename>,
    /// Pure multi-file [`EditPlan`] decoded from the server's `WorkspaceEdit`.
    pub(crate) edit_plan: Option<EditPlan>,
    /// Diagnostic notes recorded when the bridge degraded or skipped.
    pub(crate) evidence: Vec<String>,
}

/// Resolves `rel_path` inside `repo_root` and rejects escapes.
pub(crate) fn resolve_contained_file(repo_root: &Path, rel_path: &str) -> Result<PathBuf> {
    reject_escaping_components(rel_path)?;
    let canonical_root = fs::canonicalize(repo_root)?;
    let resolved = fs::canonicalize(repo_root.join(rel_path))
        .map_err(|err| anyhow!("cannot resolve `{rel_path}` inside repository: {err}"))?;
    if !resolved.starts_with(&canonical_root) {
        return Err(anyhow!(
            "path `{rel_path}` must reside inside the repository"
        ));
    }
    Ok(resolved)
}

/// Checks that `rel_path` stays inside `repo_root` even before creation.
pub(crate) fn validate_contained_target_path(repo_root: &Path, rel_path: &str) -> Result<()> {
    reject_escaping_components(rel_path)?;
    let canonical_root = fs::canonicalize(repo_root)?;
    let mut probe = repo_root.join(rel_path);
    loop {
        match (
            fs::canonicalize(&probe),
            fs::symlink_metadata(&probe).is_ok_and(|meta| meta.file_type().is_symlink()),
            probe.parent(),
        ) {
            (Ok(resolved), _, _) if resolved.starts_with(&canonical_root) => return Ok(()),
            (Ok(_), _, _) | (Err(_), true, _) | (Err(_), false, None) => {
                return Err(anyhow!(
                    "path `{rel_path}` must reside inside the repository"
                ));
            }
            (Err(_), false, Some(parent)) => probe = parent.to_path_buf(),
        }
    }
}

fn reject_escaping_components(rel_path: &str) -> Result<()> {
    let path = Path::new(rel_path);
    if path.is_absolute()
        || path.components().any(|comp| {
            matches!(
                comp,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(anyhow!(
            "path `{rel_path}` must reside inside the repository"
        ));
    }
    Ok(())
}

/// Plans a read-only cross-file rename via `prepareRename` and `rename`.
pub(crate) fn rename_symbol_edit_plan(
    repo_root: &Path,
    bridge: &mut LspBridge,
    rel_path: &str,
    byte_offset: usize,
    new_name: &str,
) -> Result<RenameSymbolOutcome> {
    let evidence_list = |b: &LspBridge| -> Vec<String> {
        b.evidence_notes()
            .iter()
            .map(|note| format!("{}: {}", note.language, note.reason))
            .collect()
    };
    let resolved_input = resolve_contained_file(repo_root, rel_path)?;
    let source = fs::read_to_string(&resolved_input)?;
    let (prepared, rename_res) = match Language::detect(Path::new(rel_path), source.as_bytes()) {
        Some(lang) => (
            bridge.prepare_rename(lang.as_str(), rel_path, &source, byte_offset),
            bridge.rename_symbol(lang.as_str(), rel_path, &source, byte_offset, new_name),
        ),
        None => {
            return Ok(RenameSymbolOutcome {
                prepared: None,
                edit_plan: None,
                evidence: vec![format!("unsupported language for {rel_path}")],
            });
        }
    };
    let Some((encoding, raw_edits)) = rename_res else {
        return Ok(RenameSymbolOutcome {
            prepared,
            edit_plan: None,
            evidence: evidence_list(bridge),
        });
    };
    let mut by_file: BTreeMap<String, Vec<WorkspaceTextEdit>> = BTreeMap::new();
    for edit in raw_edits {
        reject_escaping_components(&edit.path)?;
        by_file.entry(edit.path.clone()).or_default().push(edit);
    }

    let mut file_plans = Vec::with_capacity(by_file.len());
    for (file_rel, edits) in by_file {
        let resolved_file = resolve_contained_file(repo_root, &file_rel)?;
        let file_src = fs::read_to_string(&resolved_file)
            .map_err(|err| anyhow!("cannot read `{file_rel}` referenced by rename edits: {err}"))?;
        let byte_edits: Vec<ByteEdit> = edits
            .into_iter()
            .map(|edit| ByteEdit {
                start: position_to_byte_offset(
                    &file_src,
                    edit.start_line,
                    edit.start_char,
                    encoding,
                ),
                end: position_to_byte_offset(&file_src, edit.end_line, edit.end_char, encoding),
                replacement: edit.new_text,
            })
            .collect();
        if !byte_edits.is_empty() {
            file_plans.push(FileEditPlan::new(
                PathBuf::from(file_rel),
                &file_src,
                byte_edits,
            )?);
        }
    }

    let edit_plan = (!file_plans.is_empty()).then(|| EditPlan {
        id: format!("refactor/rename/{new_name}"),
        summary: format!(
            "rename symbol at {rel_path} to `{new_name}` across {} file(s)",
            file_plans.len()
        ),
        confidence: 0.98,
        files: file_plans,
        evidence: Some("lsp".to_owned()),
    });
    Ok(RenameSymbolOutcome {
        prepared,
        edit_plan,
        evidence: evidence_list(bridge),
    })
}

#[cfg(all(test, unix))]
mod tests;
