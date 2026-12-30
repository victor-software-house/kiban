//! Typed CLI results implementing [`serde::Serialize`] and
//! [`ctl_core::view::Present`].

use std::fmt::Write as _;

use ctl_core::{document::Document, shell::Script, view::Present};
use kiban_core::{
    diagnostic::{
        Diagnostic, OutputFormat, diagnostics_to_markdown_document,
        diagnostics_to_terminal_document, write_diagnostics,
    },
    plan::{EditPlan, Plan, Severity},
};
use kiban_engine::{engine::CheckReport, ide::IdeSetupReport};
use kiban_map::{MapReport, PreflightReport, render_map_text, render_preflight_text};
use serde::Serialize;

use super::size_budget::SizeBudgetOutcome;
use crate::commands::{
    ArchOutcome, AstOutcome, DsmOutcome, ExtractFileCliOutcome, LuauApiOutcome, McpServiceOutcome,
    RefactorCliOutcome, SearchOutcome, TestRuleOutcome,
};

/// Unified output returned by [`super::execute`] for every subcommand.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum CliOutput {
    /// Result of `kiban check`.
    Check(CheckOutcome),
    /// Diagnostics returned by `kiban commit-msg` or `kiban hook`.
    Diagnostics(DiagnosticsOutcome),
    /// Evaluated Phase 1 plan returned by `kiban plan`.
    Plan(Box<Plan>),
    /// Required tool list returned by `kiban plan --tools`.
    PlanTools(Vec<String>),
    /// Result of `kiban fix`.
    Fix(FixOutcome),
    /// Result of `kiban ide setup`.
    IdeSetup(IdeSetupReport),
    /// Result of `kiban trust`.
    Trust(TrustOutcome),
    /// Result of `kiban check-size`.
    SizeBudget(SizeBudgetOutcome),
    /// Result of `kiban map`.
    Map(Box<MapReport>),
    /// Result of `kiban preflight`.
    Preflight(Box<PreflightReport>),
    /// Result of `kiban search`.
    Search(Box<SearchOutcome>),
    /// Pure `EditPlan` returned by `--fix --dry-run` or `kiban rewrite`.
    EditPlan(Box<EditPlan>),
    /// Output of `kiban arch`.
    Arch(Box<ArchOutcome>),
    /// Output of `kiban arch dsm`.
    Dsm(Box<DsmOutcome>),
    /// Output of `kiban refactor`.
    Refactor(Box<RefactorCliOutcome>),
    /// Output of `kiban refactor extract-file`.
    ExtractFile(Box<ExtractFileCliOutcome>),
    /// Output of `kiban ast`.
    Ast(Box<AstOutcome>),
    /// Output of `kiban test-rule`.
    TestRule(Box<TestRuleOutcome>),
    /// Output of `kiban luau-api`.
    LuauApi(Box<LuauApiOutcome>),
    /// Shell completion script returned by `kiban completion <shell>`.
    Script(Script),
    /// Result of `kiban mcp --install-service` or `--uninstall-service`.
    McpService(McpServiceOutcome),
    /// Empty result for long-lived stdio servers (`kiban lsp`, `kiban mcp`).
    Empty(EmptyOutcome),
}

impl Present for CliOutput {
    fn present(&self) -> Document {
        match self {
            Self::Check(outcome) => outcome.present(),
            Self::Diagnostics(outcome) => outcome.present(),
            Self::Plan(plan) => present_plan(plan),
            Self::PlanTools(tools) => present_lines(tools),
            Self::Fix(outcome) => outcome.present(),
            Self::IdeSetup(report) => present_ide_setup(report),
            Self::Trust(outcome) => outcome.present(),
            Self::SizeBudget(outcome) => outcome.present(),
            Self::Map(report) => verbatim_lines(&render_map_text(report)),
            Self::Preflight(report) => verbatim_lines(&render_preflight_text(report)),
            Self::Search(outcome) => present_search(outcome),
            Self::EditPlan(plan) => present_edit_plan(plan),
            Self::Arch(outcome) => present_arch(outcome),
            Self::Dsm(outcome) => verbatim_lines(&outcome.rendered_text),
            Self::Refactor(outcome) => present_refactor(outcome),
            Self::ExtractFile(outcome) => present_extract_file(outcome),
            Self::Ast(outcome) => verbatim_lines(&outcome.tree_text),
            Self::TestRule(outcome) => present_test_rule(outcome),
            Self::LuauApi(outcome) => verbatim_lines(&outcome.text),
            Self::Script(script) => script.present(),
            Self::McpService(outcome) => outcome.present(),
            Self::Empty(empty) => empty.present(),
        }
    }

    fn exit_code(&self) -> u8 {
        match self {
            Self::Check(outcome) => outcome.exit_code(),
            Self::Diagnostics(outcome) => outcome.exit_code(),
            Self::Fix(outcome) => outcome.exit_code(),
            Self::SizeBudget(outcome) => outcome.exit_code(),
            Self::Arch(outcome) => u8::from(
                outcome.report.evidence_failed
                    || outcome
                        .report
                        .diagnostics
                        .iter()
                        .any(|d| d.severity == Severity::Error),
            ),
            Self::TestRule(outcome) => u8::from(!outcome.passed),
            Self::ExtractFile(outcome) => u8::from(!outcome.plan_result.applicable),
            Self::Plan(_)
            | Self::PlanTools(_)
            | Self::IdeSetup(_)
            | Self::Trust(_)
            | Self::Map(_)
            | Self::Preflight(_)
            | Self::Search(_)
            | Self::EditPlan(_)
            | Self::Dsm(_)
            | Self::Refactor(_)
            | Self::Ast(_)
            | Self::LuauApi(_)
            | Self::Script(_)
            | Self::McpService(_)
            | Self::Empty(_) => 0,
        }
    }
}

/// Output of `kiban check`.
#[derive(Debug)]
pub struct CheckOutcome {
    /// Full evaluation report serialized directly under `--format json` /
    /// `--json`.
    pub report: CheckReport,
    /// True when one or more `--fix` file writes failed.
    pub fix_failed: bool,
    /// Format used by [`Present::present`] when no explicit `--format` flag was
    /// supplied (for example when a profile selects `format = "github"`).
    pub fallback_format: OutputFormat,
}

impl Serialize for CheckOutcome {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.report.serialize(serializer)
    }
}

impl Present for CheckOutcome {
    fn present(&self) -> Document {
        match self.fallback_format {
            OutputFormat::Json => serde_json::to_string_pretty(&self.report)
                .map_or_else(|_| Document::new(), |json| verbatim_lines(&json)),
            OutputFormat::Terminal
            | OutputFormat::Markdown
            | OutputFormat::Github
            | OutputFormat::Sarif => {
                present_diagnostics(&self.report.diagnostics, self.fallback_format)
            }
        }
    }

    fn exit_code(&self) -> u8 {
        u8::from(self.fix_failed || self.report.has_errors())
    }
}

/// Output of `kiban commit-msg` and `kiban hook`.
#[derive(Debug)]
pub struct DiagnosticsOutcome {
    /// Diagnostics emitted by the hook or commit-message check.
    pub diagnostics: Vec<Diagnostic>,
}

impl Serialize for DiagnosticsOutcome {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.diagnostics.serialize(serializer)
    }
}

impl Present for DiagnosticsOutcome {
    fn present(&self) -> Document {
        present_diagnostics(&self.diagnostics, OutputFormat::Terminal)
    }

    fn exit_code(&self) -> u8 {
        u8::from(
            self.diagnostics
                .iter()
                .any(|diag| diag.severity == Severity::Error),
        )
    }
}

/// Output of `kiban fix`.
#[derive(Debug, Serialize)]
pub struct FixOutcome {
    /// Number of files modified by formatters or autofixes.
    pub files_modified: usize,
    /// Per-file errors collected while formatting.
    pub errors: Vec<String>,
}

impl FixOutcome {
    /// Creates a [`FixOutcome`] from the modified count and per-file errors.
    #[must_use]
    pub const fn new(files_modified: usize, errors: Vec<String>) -> Self {
        Self {
            files_modified,
            errors,
        }
    }
}

impl Present for FixOutcome {
    fn present(&self) -> Document {
        Document::new()
    }

    fn exit_code(&self) -> u8 {
        u8::from(!self.errors.is_empty())
    }
}

/// Output of `kiban trust`.
#[derive(Debug, Serialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum TrustOutcome {
    /// Listed all trusted roots (`kiban trust --list`).
    List {
        /// Sorted canonical paths of trusted repositories.
        roots: Vec<String>,
    },
    /// Queried trust state (`kiban trust --status`).
    Status {
        /// Canonical or display path of the queried repository.
        root: String,
        /// True when the repository is trusted.
        trusted: bool,
    },
    /// Granted trust (`kiban trust`).
    Grant {
        /// Canonical path added to the trust store.
        root: String,
    },
    /// Revoked trust (`kiban trust --revoke`).
    Revoke {
        /// Repository path passed to revoke.
        root: String,
        /// True when the repo was trusted before this call.
        removed: bool,
    },
}

impl Present for TrustOutcome {
    fn present(&self) -> Document {
        match self {
            Self::List { roots } => present_lines(roots),
            Self::Status { root: _, trusted } => {
                let label = if *trusted { "trusted" } else { "untrusted" };
                verbatim_lines(label)
            }
            Self::Grant { root } => verbatim_lines(&format!("trusted {root}")),
            Self::Revoke { root, removed } => {
                let status = if *removed { "revoked" } else { "not trusted" };
                verbatim_lines(&format!("{status} {root}"))
            }
        }
    }
}

/// Empty serializable result returned after stdio servers shut down cleanly.
#[derive(Debug, Default, Serialize)]
pub struct EmptyOutcome {}

impl Present for EmptyOutcome {
    fn present(&self) -> Document {
        Document::new()
    }
}

fn present_plan(plan: &Plan) -> Document {
    verbatim_lines(&format!(
        "plan: {} sources, {} packs, {} rules, {} checks, {} tools ({} us)",
        plan.sources.len(),
        plan.packs.len(),
        plan.rules.len(),
        plan.checks.len(),
        plan.tools.len(),
        plan.elapsed_micros
    ))
}

fn present_ide_setup(report: &IdeSetupReport) -> Document {
    let mut text = String::new();
    let _ = writeln!(text, "luau types: {}", report.types_path.display());
    let _ = writeln!(text, "baseline schema: {}", report.schema_path.display());
    let _ = writeln!(text, "tombi config: {}", report.tombi_config_path.display());
    verbatim_lines(&text)
}

fn present_diagnostics(diagnostics: &[Diagnostic], format: OutputFormat) -> Document {
    match format {
        OutputFormat::Terminal => diagnostics_to_terminal_document(diagnostics),
        OutputFormat::Markdown => diagnostics_to_markdown_document(diagnostics),
        OutputFormat::Github | OutputFormat::Json | OutputFormat::Sarif => {
            let mut buf = Vec::new();
            let _ = write_diagnostics(diagnostics, format, &mut buf);
            if buf.is_empty() {
                return Document::new();
            }
            let rendered = String::from_utf8_lossy(&buf);
            verbatim_lines(&rendered)
        }
    }
}

fn present_lines(lines: &[String]) -> Document {
    if lines.is_empty() {
        return Document::new();
    }
    verbatim_lines(&lines.join("\n"))
}

fn present_search(outcome: &SearchOutcome) -> Document {
    let mut text = String::new();
    for file in &outcome.hits {
        for matched in &file.matches {
            let _ = writeln!(text, "{}:{}:{}", file.path, matched.line, matched.column);
        }
    }
    verbatim_lines(&text)
}

fn present_edit_plan(plan: &EditPlan) -> Document {
    let diff = plan.combined_diff();
    if diff.is_empty() {
        return verbatim_lines(&format!("{} (no changes)", plan.summary));
    }
    verbatim_lines(&diff)
}

fn present_arch(outcome: &ArchOutcome) -> Document {
    let mut text = String::new();
    let mut buf = Vec::new();
    let _ = write_diagnostics(
        &outcome.report.diagnostics,
        OutputFormat::Terminal,
        &mut buf,
    );
    if !buf.is_empty() {
        text.push_str(&String::from_utf8_lossy(&buf));
    }
    if outcome.report.evidence.is_degraded() {
        let _ = writeln!(
            text,
            "evidence: parsed={} parse_errors={} dynamic_imports={} degraded={}",
            outcome.report.evidence.parsed_files,
            outcome.report.evidence.parse_errors.len(),
            outcome.report.evidence.unresolved_dynamic_imports.len(),
            outcome.report.evidence.degraded_checks.join(",")
        );
    }
    if outcome.explain {
        let _ = writeln!(
            text,
            "health: score={:.2} prior_lines={:.0}",
            outcome.report.health.overall_score, outcome.report.health.prior_lines
        );
        for finding in &outcome.report.reachability.findings {
            let steps: Vec<String> = finding
                .explain
                .iter()
                .map(|s| format!("{}({:+})", s.label, s.delta))
                .collect();
            if finding.symbol == finding.path {
                let _ = writeln!(
                    text,
                    "explain: {} confidence={} [{}]",
                    finding.path,
                    finding.confidence,
                    steps.join(" ")
                );
            } else {
                let _ = writeln!(
                    text,
                    "explain: {} {} confidence={} [{}]",
                    finding.path,
                    finding.symbol,
                    finding.confidence,
                    steps.join(" ")
                );
            }
        }
    }
    if text.is_empty() {
        let _ = writeln!(
            text,
            "architecture ok ({} files parsed, 0 violations, health {:.2})",
            outcome.report.evidence.parsed_files, outcome.report.health.overall_score
        );
    }
    verbatim_lines(&text)
}

fn present_refactor(outcome: &RefactorCliOutcome) -> Document {
    if let Some(plan) = &outcome.edit_plan {
        let diff = plan.combined_diff();
        if !diff.is_empty() {
            return verbatim_lines(&diff);
        }
    }
    let mut text = String::new();
    for item in &outcome.outcomes {
        if let Some(reason) = &item.not_applicable_reason {
            let _ = writeln!(text, "skipped ({reason:?}): {}", item.message);
        } else {
            let _ = writeln!(text, "{}", item.message);
        }
    }
    if text.is_empty() {
        text.push_str("no extractable clones found\n");
    }
    verbatim_lines(&text)
}

fn present_extract_file(outcome: &ExtractFileCliOutcome) -> Document {
    let mut text = String::new();
    for warning in &outcome.plan_result.warnings {
        let _ = writeln!(text, "warning: {warning}");
    }
    if !outcome.plan_result.applicable {
        let reason = outcome
            .plan_result
            .blocked_reason
            .as_deref()
            .unwrap_or("extract-to-file blocked");
        let _ = writeln!(text, "blocked: {reason}");
        return verbatim_lines(&text);
    }
    if let Some(plan) = &outcome.plan_result.edit_plan {
        let diff = plan.combined_diff();
        if !diff.is_empty() {
            text.push_str(&diff);
        }
    }
    if text.is_empty() {
        let _ = writeln!(text, "no changes");
    }
    verbatim_lines(&text)
}

fn present_test_rule(outcome: &TestRuleOutcome) -> Document {
    let mut text = String::new();
    let _ = writeln!(
        text,
        "test-rule {} ({} rule(s), {} us): {}",
        outcome.rule_path,
        outcome.rule_count,
        outcome.elapsed_micros,
        if outcome.passed { "PASS" } else { "FAIL" }
    );
    for case in &outcome.cases {
        let status = if case.passed { "ok" } else { "FAIL" };
        let _ = writeln!(
            text,
            "  [{status}] {} (expect={} hits={})",
            case.name,
            case.expectation,
            case.hits.len()
        );
        for hit in &case.hits {
            let (line, column, byte_start, byte_end) = hit.location();
            let _ = writeln!(
                text,
                "    {line}:{column} [{byte_start}..{byte_end}] {} {}",
                hit.rule_id, hit.message
            );
        }
    }
    verbatim_lines(&text)
}

fn verbatim_lines(text: &str) -> Document {
    if text.is_empty() {
        return Document::new();
    }
    let with_newline = if text.ends_with('\n') { text.to_owned() } else { format!("{text}\n") };
    Document::new().verbatim(with_newline)
}
