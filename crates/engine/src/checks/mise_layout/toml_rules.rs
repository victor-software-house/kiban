//! TOML task and `conf.d` layout rules for `mise/*`.

use std::collections::BTreeSet;

use kiban_core::{diagnostic::Diagnostic, plan::Plan};
use toml::Value;

use super::{MisePatterns, basename, is_conf_d, is_task_toml, mise_diag};
use crate::checks::{Selector, rule_selected};

const FLAT_PREFIXES: &[&str] = &["lint-", "hooks-", "specs-", "template-"];

pub(super) fn evaluate_toml_file(
    plan: &Plan,
    selectors: &[Selector],
    patterns: &MisePatterns,
    path: &str,
    source: &str,
    out: &mut Vec<Diagnostic>,
) {
    let Ok(doc) = toml::from_str::<Value>(source) else {
        return;
    };

    if is_conf_d(path) {
        check_conf_d_file(plan, selectors, path, source, &doc, out);
    }

    let tasks = collect_toml_tasks(path, &doc);
    for (task_name, decl) in tasks {
        let task_line = find_task_line(source, &task_name);
        if is_task_toml(path)
            && rule_selected(plan, selectors, "mise/no-task-tools")
            && decl.as_table().is_some_and(|tbl| tbl.contains_key("tools"))
        {
            out.push(mise_diag(
                "mise/no-task-tools",
                path,
                source,
                task_line,
                format!(
                    "{path} task {task_name:?} declares tools inside mise-tasks/; move tools to mise.toml or mise.<env>.toml to avoid duplicate lock entries"
                ),
            ));
        }

        for cmd in extract_task_runs(decl) {
            check_toml_command(
                plan, selectors, patterns, path, source, task_line, &task_name, cmd, out,
            );
        }
    }
}

fn check_conf_d_file(
    plan: &Plan,
    selectors: &[Selector],
    path: &str,
    source: &str,
    doc: &Value,
    out: &mut Vec<Diagnostic>,
) {
    let name = basename(path);
    if rule_selected(plan, selectors, "mise/no-flat-conf-d") {
        for prefix in FLAT_PREFIXES {
            if name.starts_with(prefix) {
                let group = prefix.trim_end_matches('-');
                out.push(mise_diag(
                    "mise/no-flat-conf-d",
                    path,
                    source,
                    1,
                    format!("{path} uses a flat prefix; group it into {group}.toml"),
                ));
            }
        }
    }

    let stem = name.strip_suffix(".toml").unwrap_or(name);
    if stem.contains('.')
        && rule_selected(plan, selectors, "mise/no-task-tools")
        && env_conf_d_has_tools(doc)
    {
        out.push(mise_diag(
            "mise/no-task-tools",
            path,
            source,
            1,
            format!(
                "{path} declares tools in an env-scoped conf.d file; mise locks those into base mise.lock, so move them to mise.<env>.toml"
            ),
        ));
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "contextual task metadata for diagnostics"
)]
fn check_toml_command(
    plan: &Plan,
    selectors: &[Selector],
    patterns: &MisePatterns,
    path: &str,
    source: &str,
    task_line: usize,
    task_name: &str,
    cmd: &str,
    out: &mut Vec<Diagnostic>,
) {
    let trimmed = cmd.trim();
    if rule_selected(plan, selectors, "mise/inline-script")
        && (trimmed.contains('\n') || trimmed.starts_with("#!"))
    {
        out.push(mise_diag(
            "mise/inline-script",
            path,
            source,
            task_line,
            format!(
                "{path} task {task_name:?} runs a multi-line or shebang inline script; move it to a dedicated script file"
            ),
        ));
    }

    if rule_selected(plan, selectors, "mise/no-and-chain") && patterns.chain_and.is_match(cmd) {
        out.push(mise_diag(
            "mise/no-and-chain",
            path,
            source,
            task_line,
            format!(
                "{path} task {task_name:?} chains commands with &&; use a run array or depends"
            ),
        ));
    }

    if rule_selected(plan, selectors, "mise/no-nested-mise") && patterns.nested_mise.is_match(cmd) {
        out.push(mise_diag(
            "mise/no-nested-mise",
            path,
            source,
            task_line,
            format!(
                r#"{path} task {task_name:?} invokes nested mise run/x/exec; use depends, run = [{{ task = "..." }}], or direct tool calls"#
            ),
        ));
    }

    if rule_selected(plan, selectors, "mise/no-wrapped-task-script") {
        let mut targets = BTreeSet::new();
        for re in [&patterns.interp_target, &patterns.direct_target] {
            for cap in re.captures_iter(cmd) {
                if let Some(m) = cap.get(1) {
                    let target = m.as_str();
                    if !target.starts_with("mise-tasks/lib/") {
                        targets.insert(target.to_owned());
                    }
                }
            }
        }
        for target in targets {
            out.push(mise_diag(
                "mise/no-wrapped-task-script",
                path,
                source,
                task_line,
                format!(
                    r#"{path} task {task_name:?} invokes {target} via shell or path; move the script to its namespace path under mise-tasks/ or call it with run = [{{ task = "..." }}]"#
                ),
            ));
        }
    }

    if rule_selected(plan, selectors, "mise/no-tera-args") && patterns.tera_arg.is_match(cmd) {
        out.push(mise_diag(
            "mise/no-tera-args",
            path,
            source,
            task_line,
            format!(
                "{path} task {task_name:?} uses deprecated Tera arg()/option()/flag() macros; declare arguments with a usage spec instead"
            ),
        ));
    }

    if rule_selected(plan, selectors, "mise/no-inline-mise-env") {
        let unquoted = patterns.strip_quotes(cmd);
        if patterns.inline_mise_env.is_match(&unquoted) {
            out.push(mise_diag(
                "mise/no-inline-mise-env",
                path,
                source,
                task_line,
                format!(
                    "{path} task {task_name:?} sets MISE_ENV inline; load profiles through mise config or the caller environment"
                ),
            ));
        }
    }
}

fn collect_toml_tasks<'a>(path: &str, doc: &'a Value) -> Vec<(String, &'a Value)> {
    let mut out = Vec::new();
    let table = if is_task_toml(path) {
        doc.as_table()
    } else {
        doc.get("tasks").and_then(Value::as_table)
    };
    if let Some(tbl) = table {
        for (name, decl) in tbl {
            out.push((name.clone(), decl));
        }
    }
    out
}

fn extract_run_strings(val: &Value) -> Vec<&str> {
    match val {
        Value::String(s) => vec![s.as_str()],
        Value::Array(arr) => arr.iter().filter_map(Value::as_str).collect(),
        Value::Integer(_)
        | Value::Float(_)
        | Value::Boolean(_)
        | Value::Datetime(_)
        | Value::Table(_) => Vec::new(),
    }
}

fn extract_task_runs(decl: &Value) -> Vec<&str> {
    match decl {
        Value::Table(tbl) => tbl.get("run").map_or_else(Vec::new, extract_run_strings),
        Value::String(_)
        | Value::Array(_)
        | Value::Integer(_)
        | Value::Float(_)
        | Value::Boolean(_)
        | Value::Datetime(_) => extract_run_strings(decl),
    }
}

fn env_conf_d_has_tools(doc: &Value) -> bool {
    if doc.get("tools").is_some() {
        return true;
    }
    doc.get("tasks")
        .and_then(Value::as_table)
        .is_some_and(|tasks| {
            tasks
                .values()
                .any(|decl| decl.as_table().is_some_and(|tbl| tbl.contains_key("tools")))
        })
}

fn find_task_line(source: &str, task_name: &str) -> usize {
    let header_plain = format!("[tasks.{task_name}]");
    let header_quoted = format!(r#"[tasks."{task_name}"]"#);
    let root_plain = format!("[{task_name}]");
    let root_quoted = format!(r#"["{task_name}"]"#);
    let assign_plain = format!("{task_name} =");
    let assign_quoted = format!(r#""{task_name}" ="#);

    for (idx, raw) in source.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed == header_plain
            || trimmed == header_quoted
            || trimmed == root_plain
            || trimmed == root_quoted
            || trimmed.starts_with(&assign_plain)
            || trimmed.starts_with(&assign_quoted)
        {
            return idx + 1;
        }
    }
    1
}
