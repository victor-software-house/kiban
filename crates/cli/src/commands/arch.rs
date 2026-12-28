//! Handlers for `kiban arch`, `kiban arch dsm`, and shared `kiban check`
//! architecture integration.

use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
};

use anyhow::Result;
use kiban_arch::{
    ArchConfig, ArchitectureReport, AuditDiffContext, DsmMatrix, DsmOptions, EvidencePolicy,
    ModuleGraph, StubEdgeCache, build_dsm, render_dsm_ascii, render_dsm_html,
    run_architecture_audit,
};
use kiban_core::{
    diagnostic::{Diagnostic, Span, sort_diagnostics},
    plan::{Plan, Severity},
};
use kiban_engine::{
    checks::{Selector, rule_selected},
    engine::CheckReport,
    files::{FileScope, discover_files},
};
use kiban_index::{IndexConfig, extract_file_entry};
use kiban_lsp_client::ExecutionSurface;
use kiban_syntax::{Parser, lang::Language};
use serde::Serialize;

use crate::{
    cli::{ArchArgs, ArchSubcommand, CliOutput, resolve_root, usage_error},
    commands::{
        index_cache::{load_or_refresh_index, load_plan_or_default},
        lsp_bridge::{enrich_arch_report, open_cli_bridge},
    },
};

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
    /// True when `--explain` requested detailed confidence and health output.
    #[serde(skip_serializing)]
    pub explain: bool,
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
        let mut opts = DsmOptions {
            depth: dsm_args.depth,
            ..DsmOptions::default()
        };
        if let Some(focus) = dsm_args.focus {
            opts.focus = Some(focus);
        }
        if dsm_args.cycles_only {
            opts.cycles_only = true;
        }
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
    let resolved_base = diff_ref.and_then(|git_ref| resolve_merge_base(&repo_root, git_ref));
    let baseline_graph = resolved_base
        .as_deref()
        .and_then(|base| build_git_ref_graph(&repo_root, base));
    let unified_diff = resolved_base
        .as_deref()
        .and_then(|base| read_git_diff(&repo_root, base));
    let diff_ctx = AuditDiffContext {
        baseline_graph: baseline_graph.as_ref(),
        unified_diff: unified_diff.as_deref(),
    };

    let policy = if args.require_evidence {
        EvidencePolicy::RequireStrict
    } else {
        EvidencePolicy::FromConfig
    };
    let mut report = run_architecture_audit(
        &repo_root, &entries, &md_paths, &arch_cfg, &mut cache, &diff_ctx, policy,
    )?;
    let mut bridge = open_cli_bridge(&repo_root, &plan, ExecutionSurface::CliCheck, args.lsp)?;
    enrich_arch_report(&repo_root, &mut bridge, &mut report, &entries);

    Ok(CliOutput::Arch(Box::new(ArchOutcome {
        report,
        explain: args.explain,
    })))
}

/// Optional Git ref diff target passed from `kiban check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckDiffTarget<'a> {
    None,
    GitRef(&'a str),
}

const ARCH_CHECK_RULE_IDS: &[&str] = &[
    "arch/layer",
    "arch/forbidden",
    "arch/independence",
    "arch/protected",
    "arch/cycle",
    "arch/containment",
    "arch/evidence",
    "arch/drift/outlier-call",
    "arch/drift/axis-coverage",
    "arch/drift/sibling-omission",
    "arch/drift/paired-writes",
    "arch/drift/cache-symmetry",
    "arch/reachability/unused",
    "arch/reachability/used-only-by-tests",
    "arch/reachability/orphaned-module",
    "docs/line-anchor",
];

fn wants_arch_check(plan: &Plan, selectors: &[Selector]) -> bool {
    selectors.is_empty()
        || ARCH_CHECK_RULE_IDS
            .iter()
            .any(|id| rule_selected(plan, selectors, id))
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
        || plan.overrides.contains_key("docs/line-anchor")
        || plan.overrides.contains_key("intent_drift")
        || plan.overrides.contains_key("reachability")
        || plan.overrides.contains_key("health");
    let diff_ref = match diff_target {
        CheckDiffTarget::None => None,
        CheckDiffTarget::GitRef(r) => Some(r),
    };
    let has_diff_ref = diff_ref.is_some();
    if !wants_arch_check(plan, selectors) {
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
    let resolved_base = diff_ref.and_then(|git_ref| resolve_merge_base(repo_root, git_ref));
    let baseline_graph = resolved_base
        .as_deref()
        .and_then(|base| build_git_ref_graph(repo_root, base));
    let unified_diff = resolved_base
        .as_deref()
        .and_then(|base| read_git_diff(repo_root, base));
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

    if arch_report.evidence_failed && rule_selected(plan, selectors, "arch/evidence") {
        report.diagnostics.push(Diagnostic {
            rule_id: "arch/evidence".to_owned(),
            severity: Severity::Error,
            path: ".kiban/init.luau".to_owned(),
            span: Span {
                byte_start: 0,
                byte_end: 0,
                line: 1,
                column: 1,
                end_line: 1,
                end_column: 1,
            },
            message: format!(
                "architecture evidence incomplete ({} parse errors, {} unresolved dynamic imports)",
                arch_report.evidence.parse_errors.len(),
                arch_report.evidence.unresolved_dynamic_imports.len(),
            ),
            note: Some(
                "fix syntax errors or dynamic imports, or disable architecture.require_evidence"
                    .to_owned(),
            ),
            fix: None,
            related: Vec::new(),
        });
    }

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

fn resolve_merge_base(repo_root: &Path, git_ref: &str) -> Option<String> {
    if git_ref.starts_with('-') {
        return None;
    }
    let out = Command::new("git")
        .current_dir(repo_root)
        .args(["merge-base", "HEAD", git_ref])
        .output()
        .ok();
    match out {
        Some(o) if o.status.success() => {
            let sha = String::from_utf8(o.stdout).ok()?.trim().to_owned();
            if sha.is_empty() { Some(git_ref.to_owned()) } else { Some(sha) }
        }
        _ => Some(git_ref.to_owned()),
    }
}

fn read_git_diff(repo_root: &Path, base_ref: &str) -> Option<String> {
    if base_ref.starts_with('-') {
        return None;
    }
    let out = Command::new("git")
        .current_dir(repo_root)
        .args(["diff", "--unified=0", base_ref, "--"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

fn build_git_ref_graph(repo_root: &Path, base_ref: &str) -> Option<ModuleGraph> {
    let paths_text = (!base_ref.starts_with('-'))
        .then(|| {
            Command::new("git")
                .current_dir(repo_root)
                .args(["ls-tree", "-r", "--name-only", base_ref])
                .output()
                .ok()
        })
        .flatten()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())?;
    let selected: Vec<(String, Option<Language>)> = paths_text
        .lines()
        .filter_map(|rel| {
            let lang = Language::from_path(Path::new(rel));
            let is_manifest =
                rel == "Cargo.toml" || rel.ends_with("/Cargo.toml") || rel == "go.mod";
            (lang.is_some() || is_manifest).then(|| (rel.to_owned(), lang))
        })
        .collect();
    if selected.is_empty() {
        return Some(ModuleGraph::default());
    }

    let mut child = Command::new("git")
        .current_dir(repo_root)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;

    let mut stdin = child.stdin.take()?;
    let specs: Vec<String> = selected
        .iter()
        .map(|(rel, _)| format!("{base_ref}:{rel}\n"))
        .collect();
    let writer = thread::spawn(move || {
        for spec in specs {
            if stdin.write_all(spec.as_bytes()).is_err() {
                break;
            }
        }
    });

    let stdout = child.stdout.take()?;
    let mut reader = BufReader::new(stdout);
    let idx_cfg = IndexConfig::default();
    let mut sources = BTreeMap::new();
    let mut entries = Vec::new();
    let mut header = String::new();

    for (rel, lang_opt) in &selected {
        header.clear();
        if reader.read_line(&mut header).ok()? == 0 {
            break;
        }
        let parts: Vec<&str> = header.split_whitespace().collect();
        let Some(size) = parts.get(2).and_then(|s| s.parse::<usize>().ok()) else {
            continue;
        };
        let mut blob = vec![0u8; size];
        if reader.read_exact(&mut blob).is_err() {
            break;
        }
        let mut nl = [0u8; 1];
        let _ = reader.read_exact(&mut nl);

        if let Ok(text) = String::from_utf8(blob.clone()) {
            sources.insert(rel.clone(), text);
        }
        if let Some(lang) = *lang_opt {
            let mut parser = Parser::new();
            if parser.set_language(&lang.grammar()).is_err() {
                continue;
            }
            if let Some(tree) = parser.parse(&blob, None) {
                entries.push(extract_file_entry(rel, lang, &tree, &blob, &idx_cfg));
            }
        }
    }

    let _ = writer.join();
    let _ = child.wait();

    let mut cache = StubEdgeCache::default();
    Some(ModuleGraph::build_from_sources(
        &sources, &entries, &mut cache,
    ))
}
