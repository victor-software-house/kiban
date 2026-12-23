//! Handlers for `kiban arch`, `kiban arch dsm`, and shared `kiban check`
//! architecture integration.

use std::path::Path;
use std::process::Command;
use std::{env, fs, process};

use anyhow::Result;
use kiban_arch::{
    ArchConfig, ArchitectureReport, AuditDiffContext, DsmMatrix, DsmOptions, EvidencePolicy,
    ModuleGraph, StubEdgeCache, build_dsm, render_dsm_ascii, render_dsm_html,
    run_architecture_audit,
};
use kiban_core::diagnostic::sort_diagnostics;
use kiban_core::plan::{Plan, Severity};
use kiban_engine::checks::{Selector, rule_selected};
use kiban_engine::engine::CheckReport;
use kiban_engine::files::{FileScope, discover_files};
use kiban_index::{IndexConfig, extract_file_entry};
use kiban_syntax::Parser;
use kiban_syntax::lang::Language;
use serde::Serialize;

use crate::cli::{ArchArgs, ArchSubcommand, CliOutput, resolve_root, usage_error};
use crate::commands::index_cache::{load_or_refresh_index, load_plan_or_default};

/// Output format for `kiban arch dsm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DsmFormat {
    /// Structured JSON matrix.
    Json,
    /// Deterministic ASCII grid.
    Ascii,
    /// Self-contained offline HTML table.
    Html,
}

/// Output returned by `kiban arch`.
#[derive(Debug, Serialize)]
pub struct ArchOutcome {
    /// Full architecture audit report.
    pub report: ArchitectureReport,
}

/// Output returned by `kiban arch dsm`.
#[derive(Debug, Serialize)]
pub struct DsmOutcome {
    /// Rendered matrix structure.
    pub matrix: DsmMatrix,
    /// Requested output format.
    pub format: DsmFormat,
    /// Pre-rendered text payload for ASCII or HTML formats.
    #[serde(skip_serializing)]
    pub rendered_text: String,
}

pub(crate) fn run_arch_cmd(args: ArchArgs) -> Result<CliOutput> {
    if let Some(ArchSubcommand::Dsm(dsm_args)) = args.subcommand {
        let repo_root = resolve_root(dsm_args.dir.or(args.dir))?;
        let plan = load_plan_or_default(&repo_root)?;
        let (index, _) = load_or_refresh_index(&repo_root, &plan)?;
        let entries: Vec<_> = index.entries().cloned().collect();
        let mut cache = StubEdgeCache::default();
        let graph = ModuleGraph::build(&repo_root, &entries, &mut cache);
        let opts = DsmOptions {
            depth: dsm_args.depth,
            focus: dsm_args.focus,
            cycles_only: dsm_args.cycles_only,
        };
        let matrix = build_dsm(&graph, &opts);
        let format = match dsm_args.render.as_str() {
            "json" => DsmFormat::Json,
            "ascii" => DsmFormat::Ascii,
            "html" => DsmFormat::Html,
            other => {
                return Err(usage_error(format!(
                    "invalid --render {other:?} (expected json, ascii, or html)"
                )));
            }
        };
        let rendered_text = match format {
            DsmFormat::Json => serde_json::to_string_pretty(&matrix)?,
            DsmFormat::Ascii => render_dsm_ascii(&matrix),
            DsmFormat::Html => render_dsm_html(&matrix),
        };
        return Ok(CliOutput::Dsm(Box::new(DsmOutcome {
            matrix,
            format,
            rendered_text,
        })));
    }

    let repo_root = resolve_root(args.dir)?;
    let plan = load_plan_or_default(&repo_root)?;
    let arch_cfg = ArchConfig::from_plan(&plan)?;
    let (index, _) = load_or_refresh_index(&repo_root, &plan)?;
    let entries: Vec<_> = index.entries().cloned().collect();
    let md_paths = discover_markdown_files(&repo_root, &plan)?;
    let mut cache = StubEdgeCache::default();

    let diff_ref = args.baseline_from_ref.as_deref().or_else(|| {
        args.changed
            .then(|| plan.repo.default_branch.as_deref().unwrap_or("main"))
    });
    let baseline_graph = diff_ref.and_then(|git_ref| build_git_ref_graph(&repo_root, git_ref));
    let unified_diff = diff_ref.and_then(|git_ref| read_git_diff(&repo_root, git_ref));
    let diff_ctx = AuditDiffContext {
        baseline_graph: baseline_graph.as_ref(),
        unified_diff: unified_diff.as_deref(),
    };

    let policy = if args.require_evidence {
        EvidencePolicy::RequireStrict
    } else {
        EvidencePolicy::FromConfig
    };
    let report = run_architecture_audit(
        &repo_root, &entries, &md_paths, &arch_cfg, &mut cache, &diff_ctx, policy,
    )?;

    Ok(CliOutput::Arch(Box::new(ArchOutcome { report })))
}

/// Optional Git ref diff target passed from `kiban check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckDiffTarget<'a> {
    None,
    GitRef(&'a str),
}

/// Runs `kiban-arch` checks inside `kiban check` when configured or when diff
/// mode / selectors request architecture or line-anchor validation.
pub(crate) fn run_arch_for_check(
    repo_root: &Path,
    plan: &Plan,
    selectors: &[Selector],
    diff_target: CheckDiffTarget<'_>,
    report: &mut CheckReport,
) -> Result<()> {
    let has_explicit_cfg = plan.overrides.contains_key("architecture")
        || plan.overrides.contains_key("containment")
        || plan.overrides.contains_key("docs/line-anchor");
    let diff_ref = match diff_target {
        CheckDiffTarget::None => None,
        CheckDiffTarget::GitRef(r) => Some(r),
    };
    let has_diff_ref = diff_ref.is_some();
    let wants_arch = selectors.is_empty()
        || rule_selected(plan, selectors, "arch/layer")
        || rule_selected(plan, selectors, "docs/line-anchor");
    if !wants_arch {
        return Ok(());
    }

    let md_paths = discover_markdown_files(repo_root, plan)?;
    if !has_explicit_cfg && !has_diff_ref && md_paths.is_empty() {
        return Ok(());
    }

    let mut arch_cfg = ArchConfig::from_plan(plan)?;
    if !has_explicit_cfg {
        // Keep unconfigured repos noise-free for cycles unless explicitly
        // enabled; still run observed boundaries, diff guards, and #L
        // line-anchor checks.
        arch_cfg.detect_cycles = false;
        arch_cfg.cargo_features.severity = Severity::Off;
    }

    let entries: Vec<_> = if has_explicit_cfg || has_diff_ref {
        load_or_refresh_index(repo_root, plan)?
            .0
            .entries()
            .cloned()
            .collect()
    } else {
        Vec::new()
    };

    let mut cache = StubEdgeCache::default();
    let baseline_graph = diff_ref.and_then(|git_ref| build_git_ref_graph(repo_root, git_ref));
    let unified_diff = diff_ref.and_then(|git_ref| read_git_diff(repo_root, git_ref));
    let diff_ctx = AuditDiffContext {
        baseline_graph: baseline_graph.as_ref(),
        unified_diff: unified_diff.as_deref(),
    };

    let arch_report = run_architecture_audit(
        repo_root,
        &entries,
        &md_paths,
        &arch_cfg,
        &mut cache,
        &diff_ctx,
        EvidencePolicy::FromConfig,
    )?;

    for diag in arch_report.diagnostics {
        if rule_selected(plan, selectors, &diag.rule_id) {
            report.diagnostics.push(diag);
        }
    }
    sort_diagnostics(&mut report.diagnostics);
    Ok(())
}

fn discover_markdown_files(repo_root: &Path, plan: &Plan) -> Result<Vec<String>> {
    let files = discover_files(repo_root, &plan.repo.generated, &FileScope::All)?;
    let mut out = Vec::new();
    for file in files {
        if Path::new(&file.display_path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            out.push(file.display_path);
        }
    }
    out.sort();
    Ok(out)
}

fn read_git_diff(repo_root: &Path, git_ref: &str) -> Option<String> {
    if git_ref.starts_with('-') {
        return None;
    }
    let out = Command::new("git")
        .current_dir(repo_root)
        .args(["diff", "--unified=0", git_ref, "--"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

fn build_git_ref_graph(repo_root: &Path, git_ref: &str) -> Option<ModuleGraph> {
    if git_ref.starts_with('-') {
        return None;
    }
    let ls = Command::new("git")
        .current_dir(repo_root)
        .args(["ls-tree", "-r", "--name-only", git_ref])
        .output()
        .ok()?;
    if !ls.status.success() {
        return None;
    }
    let paths_text = String::from_utf8(ls.stdout).ok()?;
    let idx_cfg = IndexConfig::default();
    let mut entries = Vec::new();

    // Stage ref files in a small in-memory parse pass so ModuleGraph sees exact
    // baseline imports without spawning a worktree.
    let tmp_base = env::temp_dir().join(format!(
        "kiban-arch-ref-{}-{}",
        process::id(),
        blake3::hash(git_ref.as_bytes()).to_hex()
    ));
    let _ = fs::create_dir_all(&tmp_base);

    for rel in paths_text.lines() {
        let Some(lang) = Language::from_path(Path::new(rel)) else {
            continue;
        };
        let spec = format!("{git_ref}:{rel}");
        let show = Command::new("git")
            .current_dir(repo_root)
            .args(["show", &spec])
            .output()
            .ok()?;
        if !show.status.success() {
            continue;
        }
        let target_path = tmp_base.join(rel);
        if let Some(parent) = target_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&target_path, &show.stdout);
        let mut parser = Parser::new();
        if parser.set_language(&lang.grammar()).is_err() {
            continue;
        }
        if let Some(tree) = parser.parse(&show.stdout, None) {
            entries.push(extract_file_entry(rel, lang, &tree, &show.stdout, &idx_cfg));
        }
    }

    let mut cache = StubEdgeCache::default();
    let graph = ModuleGraph::build(&tmp_base, &entries, &mut cache);
    let _ = fs::remove_dir_all(&tmp_base);
    Some(graph)
}
