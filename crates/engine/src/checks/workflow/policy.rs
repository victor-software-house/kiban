//! Workflow label, permission, pin, and script checks.

use std::collections::BTreeSet;

use serde_json::Value;

use super::WorkflowFinding;
use super::config::{
    WorkflowConfig, find_job_line, find_top_key_line, json_scalar_to_string, workflow_jobs,
};

pub(super) fn check_labels(
    doc: &Value,
    source: &str,
    config: &WorkflowConfig,
    out: &mut Vec<WorkflowFinding>,
) {
    for (name, job) in workflow_jobs(doc) {
        let mut labels = BTreeSet::new();
        for val in runner_entries(job) {
            for label in extract_labels(val) {
                if !label.contains("${{") {
                    labels.insert(label);
                }
            }
        }
        let line = find_job_line(source, name);
        for label in labels {
            if config.hosted_runners.contains(&label)
                || config.allowed_runners.contains(&label)
                || config.actionlint_runners.contains(&label)
            {
                continue;
            }
            let message = if config.superseded_re.is_match(&label) {
                format!(
                    "job {name} runs on {label}; GitHub-hosted Ubuntu runners must be ubuntu-26.04 or ubuntu-26.04-arm"
                )
            } else {
                format!(
                    "job {name} runs on {label}, which is not a GitHub-hosted runner and .github/actionlint.yaml does not list"
                )
            };
            out.push(WorkflowFinding {
                rule_short: "labels",
                rule_id: "workflow/labels",
                line,
                message,
                job: Some(name.to_owned()),
                step_id: None,
                step_name: None,
            });
        }
    }
}

fn runner_entries(job: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    if let Some(runs_on) = job.get("runs-on") {
        out.push(runs_on);
    }
    if job.get("uses").is_some()
        && let Some(with_map) = job.get("with").and_then(Value::as_object)
    {
        for (key, val) in with_map {
            if key == "runner" || key.ends_with("-runner") {
                out.push(val);
            }
        }
    }
    out
}

fn extract_labels(val: &Value) -> Vec<String> {
    match val {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.starts_with('[')
                && let Ok(Value::Array(items)) = serde_json::from_str::<Value>(trimmed)
            {
                return items
                    .into_iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect();
            }
            vec![text.clone()]
        }
        Value::Array(items) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
        Value::Object(map) => match map.get("labels") {
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect(),
            Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_)) | None => {
                Vec::new()
            }
        },
        Value::Null | Value::Bool(_) | Value::Number(_) => Vec::new(),
    }
}

pub(super) fn check_permissions(
    doc: &Value,
    source: &str,
    config: &WorkflowConfig,
    out: &mut Vec<WorkflowFinding>,
) {
    let perm_line = find_top_key_line(source, "permissions");
    match doc.get("permissions") {
        Some(Value::Object(map)) => {
            for (scope, level_val) in map {
                let level = json_scalar_to_string(level_val);
                if !config.top_level_permissions.contains(&level) {
                    out.push(WorkflowFinding {
                        rule_short: "permissions",
                        rule_id: "workflow/permissions",
                        line: perm_line,
                        message: format!(
                            "top-level permission {scope} is {level}; grant it on the job that needs it"
                        ),
                        job: None,
                        step_id: None,
                        step_name: None,
                    });
                }
            }
        }
        Some(
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_),
        )
        | None => {
            let allowed: Vec<&str> = config
                .top_level_permissions
                .iter()
                .map(String::as_str)
                .collect();
            out.push(WorkflowFinding {
                rule_short: "permissions",
                rule_id: "workflow/permissions",
                line: perm_line,
                message: format!(
                    "top-level permissions must map each scope to one of: {}",
                    allowed.join(", ")
                ),
                job: None,
                step_id: None,
                step_name: None,
            });
        }
    }

    for (name, job) in workflow_jobs(doc) {
        if let Some(job_perm) = job.get("permissions")
            && !job_perm.is_object()
        {
            out.push(WorkflowFinding {
                rule_short: "permissions",
                rule_id: "workflow/permissions",
                line: find_job_line(source, name),
                message: format!(
                    "job {name} must map each permission scope, not {}",
                    json_scalar_to_string(job_perm)
                ),
                job: Some(name.to_owned()),
                step_id: None,
                step_name: None,
            });
        }
    }
}

pub(super) fn check_pins(
    doc: &Value,
    source: &str,
    config: &WorkflowConfig,
    out: &mut Vec<WorkflowFinding>,
) {
    let has_jobs = doc.get("jobs").is_some_and(Value::is_object);
    for (idx, line) in source.lines().enumerate() {
        let trimmed = line.trim_start();
        let after_dash = trimmed.strip_prefix('-').map_or(trimmed, str::trim_start);
        let Some(rest) = after_dash.strip_prefix("uses:") else {
            continue;
        };
        let reference = rest.trim();
        if reference.is_empty() {
            continue;
        }
        if has_jobs && reference.starts_with("./") {
            continue;
        }
        if !config.pin_re.is_match(reference) {
            let line_num = idx + 1;
            out.push(WorkflowFinding {
                rule_short: "pins",
                rule_id: "workflow/pins",
                line: line_num,
                message: format!(
                    "line {line_num}: uses {reference} must pin a commit SHA and name its release in a comment, such as @<sha> # v1.2.3"
                ),
                job: None,
                step_id: None,
                step_name: None,
            });
        }
    }
}

pub(super) fn check_scripts(
    doc: &Value,
    source: &str,
    config: &WorkflowConfig,
    out: &mut Vec<WorkflowFinding>,
) {
    for (name, job) in workflow_jobs(doc) {
        let Some(steps) = job.get("steps").and_then(Value::as_array) else {
            continue;
        };
        let job_line = find_job_line(source, name);
        for (idx, step) in steps.iter().enumerate() {
            let Some(run) = step.get("run").and_then(Value::as_str) else {
                continue;
            };
            let count = count_command_lines(run);
            if count > config.max_script_commands {
                out.push(WorkflowFinding {
                    rule_short: "scripts",
                    rule_id: "workflow/scripts",
                    line: job_line,
                    message: format!(
                        "job {name}, step {} runs {count} command lines; a step runs at most {}, such as mise run <task>, so move the script into a mise task",
                        idx + 1,
                        config.max_script_commands
                    ),
                    job: Some(name.to_owned()),
                    step_id: step.get("id").and_then(Value::as_str).map(str::to_owned),
                    step_name: step.get("name").and_then(Value::as_str).map(str::to_owned),
                });
            }
        }
    }
}

fn count_command_lines(run: &str) -> usize {
    let lines: Vec<&str> = run.split('\n').collect();
    let mut total = 0usize;
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if idx > 0 && line_continues(lines[idx - 1]) {
            continue;
        }
        total += 1;
    }
    total
}

fn line_continues(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.starts_with('#') {
        return false;
    }
    let clean = line.strip_suffix('\r').unwrap_or(line);
    let backslashes = clean.bytes().rev().take_while(|&b| b == b'\\').count();
    backslashes % 2 == 1
}
