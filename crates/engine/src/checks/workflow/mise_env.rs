use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use super::WorkflowFinding;
use super::config::{WorkflowConfig, find_job_line, json_scalar_to_string, workflow_jobs};

static MISE_ENV_PATTERNS: LazyLock<Result<MiseEnvPatterns, regex::Error>> =
    LazyLock::new(MiseEnvPatterns::compile);

pub(super) fn check_mise_env(
    doc: &Value,
    source: &str,
    file_name: &str,
    config: &WorkflowConfig,
    out: &mut Vec<WorkflowFinding>,
) {
    let Ok(patterns) = MISE_ENV_PATTERNS.as_ref() else {
        return;
    };

    let workflow_env = doc
        .get("env")
        .and_then(|e| e.get("MISE_ENV"))
        .map(json_scalar_to_string);
    let expected = config.mise_env_profiles.join(" or ");

    for (name, job) in workflow_jobs(doc) {
        let job_line = find_job_line(source, name);
        let job_env = job
            .get("env")
            .and_then(|e| e.get("MISE_ENV"))
            .map(json_scalar_to_string);

        if job.get("uses").is_some()
            && let Some(with_map) = job.get("with").and_then(Value::as_object)
            && let Some(val) = with_map.get("mise-env")
        {
            let value = json_scalar_to_string(val);
            if !is_accepted_profile(&value, file_name, config) {
                out.push(WorkflowFinding {
                    rule_short: "mise_env",
                    rule_id: "workflow/mise-env",
                    line: job_line,
                    message: format!(
                        "job {name} passes mise-env {value} to a reusable workflow; pass {expected}"
                    ),
                    job: Some(name.to_owned()),
                    step_id: None,
                    step_name: None,
                });
            }
        }

        let Some(steps) = job.get("steps").and_then(Value::as_array) else {
            continue;
        };
        for (idx, step) in steps.iter().enumerate() {
            let step_id = step.get("id").and_then(Value::as_str).map(str::to_owned);
            let step_name = step.get("name").and_then(Value::as_str).map(str::to_owned);
            let effective = step
                .get("env")
                .and_then(|e| e.get("MISE_ENV"))
                .map(json_scalar_to_string)
                .or_else(|| job_env.clone())
                .or_else(|| workflow_env.clone())
                .unwrap_or_default();

            if step_runs_mise(step, &patterns.word_mise)
                && !is_accepted_profile(&effective, file_name, config)
            {
                out.push(WorkflowFinding {
                    rule_short: "mise_env",
                    rule_id: "workflow/mise-env",
                    line: job_line,
                    message: format!(
                        "job {name}, step {} runs mise without MISE_ENV={expected} in its own, its job's or the workflow's env",
                        idx + 1
                    ),
                    job: Some(name.to_owned()),
                    step_id: step_id.clone(),
                    step_name: step_name.clone(),
                });
            }

            let Some(raw_run) = step.get("run").and_then(Value::as_str) else {
                continue;
            };
            let joined = raw_run.replace("\\\n", " ");
            check_run_script_overrides(
                &joined,
                name,
                idx + 1,
                job_line,
                file_name,
                step_id.as_deref(),
                step_name.as_deref(),
                config,
                patterns,
                out,
            );
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "contextual step metadata for diagnostics"
)]
fn check_run_script_overrides(
    joined: &str,
    job_name: &str,
    step_num: usize,
    line: usize,
    file_name: &str,
    step_id: Option<&str>,
    step_name: Option<&str>,
    config: &WorkflowConfig,
    patterns: &MiseEnvPatterns,
    out: &mut Vec<WorkflowFinding>,
) {
    for cap in patterns.inline_env.captures_iter(joined) {
        let value = cap.get(2).map_or("", |m| m.as_str());
        if !is_accepted_profile(value, file_name, config) {
            out.push(WorkflowFinding {
                rule_short: "mise_env",
                rule_id: "workflow/mise-env",
                line,
                message: format!(
                    "job {job_name}, step {step_num} sets MISE_ENV={value} in its run script"
                ),
                job: Some(job_name.to_owned()),
                step_id: step_id.map(str::to_owned),
                step_name: step_name.map(str::to_owned),
            });
        }
    }

    for words_cap in patterns.mise_words.captures_iter(joined) {
        let words = words_cap.get(2).map_or("", |m| m.as_str());
        for flag_cap in patterns.flag_env.captures_iter(words) {
            let value = flag_cap.get(1).map_or("", |m| m.as_str());
            if !is_accepted_profile(value, file_name, config) {
                out.push(WorkflowFinding {
                    rule_short: "mise_env",
                    rule_id: "workflow/mise-env",
                    line,
                    message: format!("job {job_name}, step {step_num} runs mise --env {value}"),
                    job: Some(job_name.to_owned()),
                    step_id: step_id.map(str::to_owned),
                    step_name: step_name.map(str::to_owned),
                });
            }
        }
    }

    if script_unsets_mise_env(joined, patterns) {
        out.push(WorkflowFinding {
            rule_short: "mise_env",
            rule_id: "workflow/mise-env",
            line,
            message: format!("job {job_name}, step {step_num} unsets MISE_ENV in its run script"),
            job: Some(job_name.to_owned()),
            step_id: step_id.map(str::to_owned),
            step_name: step_name.map(str::to_owned),
        });
    }
}

fn step_runs_mise(step: &Value, word_mise: &Regex) -> bool {
    if let Some(uses) = step.get("uses").and_then(Value::as_str)
        && let Some((action_ref, _)) = uses.split_once('@')
        && (action_ref == "jdx/mise-action"
            || action_ref.ends_with("/mise-action")
            || action_ref.ends_with("/actions/mise"))
    {
        return true;
    }
    step.get("run")
        .and_then(Value::as_str)
        .is_some_and(|run| word_mise.is_match(run))
}

fn is_accepted_profile(value: &str, file_name: &str, config: &WorkflowConfig) -> bool {
    if value.contains("${{") {
        return true;
    }
    if config
        .mise_env_profiles
        .iter()
        .any(|profile| value == profile || value.starts_with(&format!("{profile},")))
    {
        return true;
    }
    config
        .mise_env_exempt
        .iter()
        .any(|entry| entry.file == file_name && entry.profiles.iter().any(|p| p == value))
}

fn script_unsets_mise_env(joined: &str, patterns: &MiseEnvPatterns) -> bool {
    if patterns.unset_env.is_match(joined) {
        return true;
    }
    for cap in patterns.env_ignore.captures_iter(joined) {
        let assignments = cap.get(1).map_or("", |m| m.as_str());
        if !patterns.reassigned_mise_env.is_match(assignments) {
            return true;
        }
    }
    false
}

struct MiseEnvPatterns {
    word_mise: Regex,
    inline_env: Regex,
    mise_words: Regex,
    flag_env: Regex,
    unset_env: Regex,
    env_ignore: Regex,
    reassigned_mise_env: Regex,
}

impl MiseEnvPatterns {
    fn compile() -> Result<Self, regex::Error> {
        Ok(Self {
            word_mise: Regex::new(r"(^|[^\w.-])mise($|[^\w.-])")?,
            inline_env: Regex::new(r#"(^|[^A-Za-z0-9_])MISE_ENV=["']?([^\s"';&|)]*)"#)?,
            mise_words: Regex::new(
                r#"(^|[^\w.-])mise["']?((?:[ \t]+(?:--[^\s;&|]+|-(?:[^\s;&|-][^\s;&|]*)?|[^\s;&|-][^\s;&|]*))*)"#,
            )?,
            flag_env: Regex::new(
                r#"(?:^|\s)(?:-[A-Za-z]*E(?:=|\s+)?|--env(?:=|\s+))["']?([^\s"';&|]*)"#,
            )?,
            unset_env: Regex::new(
                r"(^|[\s;&|(])unset\s(?:[^;&|\n]*\s)?MISE_ENV([\s;&|]|$)|(^|\s)(?:-u\s*|--unset[\s=]+)MISE_ENV([\s;&|]|$)",
            )?,
            env_ignore: Regex::new(
                r#"(?:^|[\s;&|(])env(?:\s+-\S*(?:\s+[^\s-]\S*)?)*\s+(?:-i|--ignore-environment|-)((?:[ \t]+(?:"[A-Za-z_][A-Za-z0-9_]*=[^"]*"|'[A-Za-z_][A-Za-z0-9_]*=[^']*'|[A-Za-z_][A-Za-z0-9_]*=(?:"[^"]*"|'[^']*'|[^\s;&|)"']+)*))*)(?:[\s;&|)]|$)"#,
            )?,
            reassigned_mise_env: Regex::new(r#"(^|\s)["']?MISE_ENV="#)?,
        })
    }
}
