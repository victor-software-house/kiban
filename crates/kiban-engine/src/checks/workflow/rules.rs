use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use super::{
    WorkflowConfig, WorkflowFinding, find_job_line, find_top_key_line, is_on_pull_request,
    json_scalar_to_string, workflow_jobs, workflow_triggers,
};

pub(super) fn check_concurrency(
    doc: &Value,
    source: &str,
    config: &WorkflowConfig,
    out: &mut Vec<WorkflowFinding>,
) {
    if !is_on_pull_request(doc) {
        return;
    }
    let line = find_top_key_line(source, "concurrency");
    let group = doc
        .get("concurrency")
        .and_then(|c| c.get("group"))
        .and_then(Value::as_str)
        .map_or("", str::trim);

    let ends_in_key = config
        .concurrency_endings
        .iter()
        .any(|ending| group.ends_with(ending.as_str()));
    if !ends_in_key {
        out.push(WorkflowFinding {
            rule_short: "concurrency",
            rule_id: "workflow/concurrency",
            line,
            message: format!(
                "concurrency.group must end in one of: {}",
                config.concurrency_endings.join(", ")
            ),
            job: None,
            step_id: None,
            step_name: None,
        });
    }

    let cancel = doc
        .get("concurrency")
        .and_then(|c| c.get("cancel-in-progress"))
        .map_or_else(|| "false".to_owned(), json_scalar_to_string);
    if !config.cancel_in_progress.iter().any(|val| val == &cancel) {
        out.push(WorkflowFinding {
            rule_short: "concurrency",
            rule_id: "workflow/concurrency",
            line,
            message: format!(
                "concurrency must set cancel-in-progress to one of: {}",
                config.cancel_in_progress.join(", ")
            ),
            job: None,
            step_id: None,
            step_name: None,
        });
    }
}

pub(super) fn check_drafts(
    doc: &Value,
    source: &str,
    config: &WorkflowConfig,
    out: &mut Vec<WorkflowFinding>,
) {
    if !is_on_pull_request(doc) {
        return;
    }
    let on_line = find_top_key_line(source, "on");
    let types: BTreeSet<&str> = workflow_triggers(doc)
        .and_then(|t| t.get("pull_request"))
        .and_then(|pr| pr.get("types"))
        .and_then(Value::as_array)
        .map_or_default(|arr| arr.iter().filter_map(Value::as_str).collect());

    for required in &config.draft_events {
        if !types.contains(required.as_str()) {
            out.push(WorkflowFinding {
                rule_short: "drafts",
                rule_id: "workflow/drafts",
                line: on_line,
                message: format!(
                    "pull_request types must list {required}, so marking a draft ready starts the run"
                ),
                job: None,
                step_id: None,
                step_name: None,
            });
        }
    }

    let jobs = workflow_jobs(doc);
    let mut graph: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (&name, &job) in &jobs {
        if overrides_skip(job) {
            graph.insert(name, Vec::new());
        } else {
            graph.insert(name, job_needs(job));
        }
    }

    for (&name, &job) in &jobs {
        if job_skips_draft(job, &config.draft_condition)
            || job_needs_skipper(job, &jobs, &graph, &config.draft_condition)
        {
            continue;
        }
        out.push(WorkflowFinding {
            rule_short: "drafts",
            rule_id: "workflow/drafts",
            line: find_job_line(source, name),
            message: format!(
                "job {name} must skip drafts with if: ${{{{ {} }}}}, or need a job that does",
                config.draft_condition
            ),
            job: Some(name.to_owned()),
            step_id: None,
            step_name: None,
        });
    }
}

fn overrides_skip(job: &Value) -> bool {
    let gate = job.get("if").and_then(Value::as_str).unwrap_or("");
    if gate.is_empty() {
        return false;
    }
    let lower = gate.to_ascii_lowercase();
    if contains_empty_call(&lower, "always")
        || contains_empty_call(&lower, "cancelled")
        || contains_empty_call(&lower, "failure")
    {
        return true;
    }
    if has_negated_success(&lower) {
        return true;
    }
    if contains_empty_call(&lower, "success")
        && (lower.contains("||") || contains_bang_paren(&lower))
    {
        return true;
    }
    false
}

fn contains_empty_call(lower: &str, name: &str) -> bool {
    let mut rest = lower;
    while let Some(pos) = rest.find(name) {
        let after = rest[pos + name.len()..].trim_start();
        if let Some(inside) = after.strip_prefix('(')
            && inside.trim_start().starts_with(')')
        {
            return true;
        }
        rest = &rest[pos + name.len()..];
    }
    false
}

fn has_negated_success(lower: &str) -> bool {
    let mut rest = lower;
    while let Some(pos) = rest.find('!') {
        let after = rest[pos + 1..].trim_start();
        if after.starts_with("success") && contains_empty_call(after, "success") {
            let tail = after["success".len()..].trim_start();
            if tail
                .strip_prefix('(')
                .is_some_and(|inner| inner.trim_start().starts_with(')'))
            {
                return true;
            }
        }
        rest = &rest[pos + 1..];
    }
    false
}

fn contains_bang_paren(text: &str) -> bool {
    let mut rest = text;
    while let Some(pos) = rest.find('!') {
        if rest[pos + 1..].trim_start().starts_with('(') {
            return true;
        }
        rest = &rest[pos + 1..];
    }
    false
}

fn job_skips_draft(job: &Value, condition: &str) -> bool {
    let gate = job.get("if").and_then(Value::as_str).unwrap_or("");
    if gate.is_empty() {
        return false;
    }
    if is_non_pr_event_gate(gate) {
        return true;
    }
    if gate.contains("||") {
        return false;
    }
    let trimmed = gate.trim();
    let bare = trimmed
        .strip_prefix("${{")
        .unwrap_or(trimmed)
        .strip_suffix("}}")
        .unwrap_or(trimmed)
        .trim();
    let unquoted = strip_single_quoted(bare);
    let without_calls = strip_empty_fn_calls(&unquoted);
    if without_calls.contains('(') || without_calls.contains(')') {
        return false;
    }
    unquoted.split("&&").any(|term| term.trim() == condition)
}

fn is_non_pr_event_gate(gate: &str) -> bool {
    let trimmed = gate.trim();
    let inner = trimmed
        .strip_prefix("${{")
        .and_then(|s| s.strip_suffix("}}"))
        .map_or(trimmed, str::trim);
    let Some(rest) = inner.strip_prefix("github.event_name") else {
        return false;
    };
    let Some(rhs) = rest.trim_start().strip_prefix("==") else {
        return false;
    };
    let Some(val) = rhs
        .trim()
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
    else {
        return false;
    };
    !val.is_empty()
        && val.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        && !val.starts_with("pull_request")
}

fn strip_single_quoted(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_quote = false;
    for ch in input.chars() {
        if ch == '\'' {
            in_quote = !in_quote;
            out.push('\'');
        } else if !in_quote {
            out.push(ch);
        }
    }
    out
}

static EMPTY_FN_CALL_RE: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"\w+\s*\(\s*\)"));

fn strip_empty_fn_calls(input: &str) -> String {
    if let Ok(re) = EMPTY_FN_CALL_RE.as_ref() {
        return re.replace_all(input, "").into_owned();
    }
    input.to_owned()
}

fn job_needs(job: &Value) -> Vec<&str> {
    match job.get("needs") {
        Some(Value::String(s)) => vec![s.as_str()],
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).collect(),
        Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_)) | None => {
            Vec::new()
        }
    }
}

fn job_needs_skipper(
    job: &Value,
    jobs: &BTreeMap<&str, &Value>,
    graph: &BTreeMap<&str, Vec<&str>>,
    condition: &str,
) -> bool {
    if overrides_skip(job) {
        return false;
    }
    let mut visited = BTreeSet::new();
    let mut stack = job_needs(job);
    while let Some(target) = stack.pop() {
        if !visited.insert(target) {
            continue;
        }
        if let Some(&dep) = jobs.get(target)
            && job_skips_draft(dep, condition)
        {
            return true;
        }
        if let Some(next) = graph.get(target) {
            stack.extend(next.iter().copied());
        }
    }
    false
}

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
