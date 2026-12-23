//! GitHub Actions workflow policy checks (`workflow/*`).

mod config;
mod drafts;
mod mise_env;
mod policy;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::pack::WORKFLOW_PACKS;
use kiban_core::plan::{Plan, Severity};
use kiban_core::yaml::parse_yaml_to_json;

use self::config::{WorkflowConfig, WorkflowException};
use super::{Selector, file_diag, line_span, pack_or_selector_active, rule_selected};
use crate::files::DiscoveredFile;

#[derive(Debug, Clone)]
pub(super) struct WorkflowFinding {
    pub(super) rule_short: &'static str,
    pub(super) rule_id: &'static str,
    pub(super) line: usize,
    pub(super) message: String,
    pub(super) job: Option<String>,
    pub(super) step_id: Option<String>,
    pub(super) step_name: Option<String>,
}

/// Runs active `workflow/*` rules over workflow and action YAML files.
///
/// # Errors
///
/// Returns [`KibanError`] if a regex fails to compile or a file read fails.
pub fn evaluate_workflows(
    repo_root: &Path,
    plan: &Plan,
    discovered: &[DiscoveredFile],
    selectors: &[Selector],
) -> Result<Vec<Diagnostic>, KibanError> {
    if !pack_or_selector_active(plan, selectors, WORKFLOW_PACKS, "workflow") {
        return Ok(Vec::new());
    }
    let config = WorkflowConfig::load(repo_root, plan)?;
    let mut out = Vec::new();
    for file in discovered {
        if !is_workflow_or_action_path(&file.display_path) {
            continue;
        }
        let source =
            fs::read_to_string(&file.path).map_err(|err| KibanError::io(&file.path, err))?;
        out.extend(evaluate_one_workflow(
            &config,
            plan,
            selectors,
            &file.display_path,
            &source,
        ));
    }
    Ok(out)
}

/// Runs `workflow/*` rules on one in-memory YAML buffer for `kiban lsp`.
///
/// # Errors
///
/// Returns [`KibanError`] if a workflow regex fails to compile.
pub fn evaluate_workflow_buffer(
    repo_root: &Path,
    plan: &Plan,
    rel_path: &str,
    source: &str,
) -> Result<Vec<Diagnostic>, KibanError> {
    if !is_workflow_or_action_path(rel_path)
        || !pack_or_selector_active(plan, &[], WORKFLOW_PACKS, "workflow")
    {
        return Ok(Vec::new());
    }
    let config = WorkflowConfig::load(repo_root, plan)?;
    Ok(evaluate_one_workflow(&config, plan, &[], rel_path, source))
}

/// Returns true if `rel_path` is a workflow or action YAML file.
#[must_use]
pub fn is_workflow_or_action_path(rel_path: &str) -> bool {
    let is_yaml = Path::new(rel_path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("yml") || ext.eq_ignore_ascii_case("yaml"));
    if !is_yaml {
        return false;
    }
    if let Some(rest) = rel_path.strip_prefix(".github/workflows/") {
        return !rest.contains('/');
    }
    rel_path == "action.yml"
        || rel_path == "action.yaml"
        || rel_path.ends_with("/action.yml")
        || rel_path.ends_with("/action.yaml")
}

fn evaluate_one_workflow(
    config: &WorkflowConfig,
    plan: &Plan,
    selectors: &[Selector],
    rel_path: &str,
    source: &str,
) -> Vec<Diagnostic> {
    let Ok(doc) = parse_yaml_to_json(source) else {
        return vec![file_diag(
            "workflow/parse",
            rel_path,
            Severity::Error,
            "failed to parse workflow YAML".to_owned(),
            None,
        )];
    };

    let file_name = rel_path.rsplit_once('/').map_or(rel_path, |(_, name)| name);
    let mut findings = Vec::new();

    if rule_selected(plan, selectors, "workflow/concurrency") {
        drafts::check_concurrency(&doc, source, config, &mut findings);
    }
    if rule_selected(plan, selectors, "workflow/drafts") {
        drafts::check_drafts(&doc, source, config, &mut findings);
    }
    if rule_selected(plan, selectors, "workflow/labels") {
        policy::check_labels(&doc, source, config, &mut findings);
    }
    if rule_selected(plan, selectors, "workflow/mise-env") {
        mise_env::check_mise_env(&doc, source, file_name, config, &mut findings);
    }
    if rule_selected(plan, selectors, "workflow/permissions") {
        policy::check_permissions(&doc, source, config, &mut findings);
    }
    if rule_selected(plan, selectors, "workflow/pins") {
        policy::check_pins(&doc, source, config, &mut findings);
    }
    if rule_selected(plan, selectors, "workflow/scripts") {
        policy::check_scripts(&doc, source, config, &mut findings);
    }

    findings
        .into_iter()
        .map(|finding| apply_exceptions(rel_path, file_name, source, config, finding))
        .collect()
}

fn apply_exceptions(
    rel_path: &str,
    file_name: &str,
    source: &str,
    config: &WorkflowConfig,
    finding: WorkflowFinding,
) -> Diagnostic {
    let mut reasons = BTreeSet::new();
    for entry in &config.exceptions {
        let rule_matches = entry.rule == finding.rule_short || entry.rule == finding.rule_id;
        let file_matches = entry.file == file_name || entry.file == rel_path;
        let reason = entry.reason.trim();
        if rule_matches && file_matches && !reason.is_empty() && exception_covers(entry, &finding) {
            reasons.insert(reason.to_owned());
        }
    }

    let span = line_span(source, finding.line);
    if reasons.is_empty() {
        Diagnostic {
            rule_id: finding.rule_id.to_owned(),
            path: rel_path.to_owned(),
            span,
            severity: Severity::Error,
            message: finding.message,
            note: None,
            fix: None,
            related: Vec::new(),
        }
    } else {
        let joined: Vec<String> = reasons.into_iter().collect();
        Diagnostic {
            rule_id: finding.rule_id.to_owned(),
            path: rel_path.to_owned(),
            span,
            severity: Severity::Warn,
            message: format!("excepted ({}): {}", joined.join("; "), finding.message),
            note: None,
            fix: None,
            related: Vec::new(),
        }
    }
}

fn exception_covers(entry: &WorkflowException, finding: &WorkflowFinding) -> bool {
    match (&entry.job, &entry.step) {
        (None, None) => true,
        (None, Some(_)) => false,
        (Some(job), None) => finding.job.as_deref() == Some(job.as_str()),
        (Some(job), Some(step)) => {
            finding.job.as_deref() == Some(job.as_str())
                && (finding.step_id.as_deref() == Some(step.as_str())
                    || finding.step_name.as_deref() == Some(step.as_str()))
        }
    }
}
