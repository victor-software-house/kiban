//! Workflow settings and YAML helpers.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use kiban_core::error::KibanError;
use kiban_core::plan::Plan;
use regex::Regex;
use saphyr::{LoadableYamlNode, Scalar, Yaml};
use serde_json::{Map, Value};

use super::super::lookup_override;

const DEFAULT_DRAFT_TYPES: &[&str] = &["opened", "synchronize", "reopened", "ready_for_review"];
const DEFAULT_DRAFT_CONDITION: &str = "!github.event.pull_request.draft";
const DEFAULT_CONCURRENCY_ENDINGS: &[&str] = &[
    "${{ github.event.pull_request.number || github.ref_name }}",
    "${{ github.event.pull_request.number || github.ref_name }}${{ github.event.pull_request.draft && '-draft' || '' }}",
    "${{ github.event_name == 'merge_group' && format('queue-{0}', github.event.merge_group.base_ref) || format('{0}-{1}{2}', github.event_name, github.event.pull_request.number || github.ref_name, github.event.pull_request.draft && '-draft' || '') }}",
];
const DEFAULT_CANCEL_VALUES: &[&str] = &[
    "true",
    "${{ github.event_name == 'pull_request' }}",
    "${{ github.event_name != 'push' }}",
];
const DEFAULT_HOSTED_RUNNERS: &[&str] = &[
    "ubuntu-26.04",
    "ubuntu-26.04-arm",
    "ubuntu-slim",
    "macos-latest",
    "macos-26",
    "xcode-27",
    "macos-15",
    "macos-14",
    "windows-latest",
    "windows-2025",
    "windows-2022",
    "windows-11-arm",
];
const DEFAULT_SUPERSEDED_PATTERN: &str = r"^ubuntu-(latest|2[0-5]\.04)(-arm)?$";
const DEFAULT_TOP_LEVEL_PERMISSIONS: &[&str] = &["read", "none"];
const DEFAULT_PIN_PATTERN: &str = r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_./-]+@[0-9a-f]{40} # (v[0-9]+(\.[0-9]+)*(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?|[A-Za-z0-9_./-]+, [0-9]{4}-[0-9]{2}-[0-9]{2})$";

#[derive(Debug, Clone)]
pub(super) struct WorkflowException {
    pub(super) rule: String,
    pub(super) file: String,
    pub(super) job: Option<String>,
    pub(super) step: Option<String>,
    pub(super) reason: String,
}

#[derive(Debug, Clone)]
pub(super) struct MiseEnvExempt {
    pub(super) file: String,
    pub(super) profiles: Vec<String>,
}

#[derive(Debug)]
pub(super) struct WorkflowConfig {
    pub(super) draft_events: Vec<String>,
    pub(super) draft_condition: String,
    pub(super) concurrency_endings: Vec<String>,
    pub(super) cancel_in_progress: Vec<String>,
    pub(super) hosted_runners: BTreeSet<String>,
    pub(super) allowed_runners: BTreeSet<String>,
    pub(super) actionlint_runners: BTreeSet<String>,
    pub(super) superseded_re: Regex,
    pub(super) top_level_permissions: BTreeSet<String>,
    pub(super) pin_re: Regex,
    pub(super) max_script_commands: usize,
    pub(super) mise_env_profiles: Vec<String>,
    pub(super) mise_env_exempt: Vec<MiseEnvExempt>,
    pub(super) exceptions: Vec<WorkflowException>,
}

impl WorkflowConfig {
    pub(super) fn load(repo_root: &Path, plan: &Plan) -> Result<Self, KibanError> {
        let mut merged = load_repo_policy_yaml(repo_root);
        if let Some(root_cfg) = lookup_override(plan, "workflow/*")
            .or_else(|| lookup_override(plan, "workflow"))
            .or_else(|| lookup_override(plan, "@std/workflows"))
        {
            merge_json_objects(&mut merged, root_cfg);
        }
        for short in [
            "concurrency",
            "drafts",
            "labels",
            "mise_env",
            "mise-env",
            "permissions",
            "pins",
            "scripts",
        ] {
            let full = format!("workflow/{short}");
            if let Some(val) = lookup_override(plan, &full) {
                let key = if short == "mise-env" { "mise_env" } else { short };
                if let Value::Object(map) = &mut merged {
                    let entry = map
                        .entry(key.to_owned())
                        .or_insert_with(|| Value::Object(Map::new()));
                    merge_json_objects(entry, val);
                }
            }
        }

        let draft_events = read_string_list(&merged, "drafts", "types").unwrap_or_else(|| {
            DEFAULT_DRAFT_TYPES
                .iter()
                .map(|s| (*s).to_owned())
                .collect()
        });
        let draft_condition = read_string(&merged, "drafts", "condition")
            .unwrap_or_else(|| DEFAULT_DRAFT_CONDITION.to_owned());
        let concurrency_endings = read_string_list(&merged, "concurrency", "endings")
            .unwrap_or_else(|| {
                DEFAULT_CONCURRENCY_ENDINGS
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect()
            });
        let cancel_in_progress = read_stringish_list(&merged, "concurrency", "cancel_in_progress")
            .unwrap_or_else(|| {
                DEFAULT_CANCEL_VALUES
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect()
            });
        let hosted_runners: BTreeSet<String> = read_string_list(&merged, "labels", "hosted")
            .unwrap_or_else(|| {
                DEFAULT_HOSTED_RUNNERS
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect()
            })
            .into_iter()
            .collect();
        let allowed_runners: BTreeSet<String> = read_string_list(&merged, "labels", "allowed")
            .unwrap_or_default()
            .into_iter()
            .collect();
        let actionlint_runners = load_actionlint_runners(repo_root);
        let superseded_pat = read_string(&merged, "labels", "superseded")
            .unwrap_or_else(|| DEFAULT_SUPERSEDED_PATTERN.to_owned());
        let superseded_re = Regex::new(&superseded_pat).map_err(|err| {
            KibanError::Plan(format!("invalid workflow labels.superseded regex: {err}"))
        })?;
        let top_level_permissions: BTreeSet<String> =
            read_string_list(&merged, "permissions", "top_level")
                .unwrap_or_else(|| {
                    DEFAULT_TOP_LEVEL_PERMISSIONS
                        .iter()
                        .map(|s| (*s).to_owned())
                        .collect()
                })
                .into_iter()
                .collect();
        let pin_pat = read_string(&merged, "pins", "pattern")
            .unwrap_or_else(|| DEFAULT_PIN_PATTERN.to_owned());
        let pin_re = Regex::new(&pin_pat).map_err(|err| {
            KibanError::Plan(format!("invalid workflow pins.pattern regex: {err}"))
        })?;
        let max_script_commands = read_usize(&merged, "scripts", "commands").unwrap_or(1);
        let mise_env_profiles = read_string_list(&merged, "mise_env", "profiles")
            .unwrap_or_else(|| vec!["ci".to_owned()]);
        let mise_env_exempt = read_mise_env_exempt(&merged);
        let exceptions = read_exceptions(&merged);

        Ok(Self {
            draft_events,
            draft_condition,
            concurrency_endings,
            cancel_in_progress,
            hosted_runners,
            allowed_runners,
            actionlint_runners,
            superseded_re,
            top_level_permissions,
            pin_re,
            max_script_commands,
            mise_env_profiles,
            mise_env_exempt,
            exceptions,
        })
    }
}

fn load_repo_policy_yaml(repo_root: &Path) -> Value {
    let path = repo_root.join(".github/workflow-policy/config.yaml");
    let Ok(raw) = fs::read_to_string(path) else {
        return Value::Object(Map::new());
    };
    let Ok(parsed) = parse_yaml_to_json(&raw) else {
        return Value::Object(Map::new());
    };
    parsed
        .get("workflow_policy")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()))
}

fn load_actionlint_runners(repo_root: &Path) -> BTreeSet<String> {
    let mut labels = BTreeSet::new();
    for rel in [".github/actionlint.yaml", ".github/actionlint.yml"] {
        let Ok(raw) = fs::read_to_string(repo_root.join(rel)) else {
            continue;
        };
        let Ok(parsed) = parse_yaml_to_json(&raw) else {
            continue;
        };
        if let Some(arr) = parsed
            .get("self-hosted-runner")
            .and_then(|s| s.get("labels"))
            .and_then(Value::as_array)
        {
            for item in arr {
                if let Some(text) = item.as_str() {
                    labels.insert(text.to_owned());
                }
            }
        }
    }
    labels
}

fn merge_json_objects(dst: &mut Value, src: &Value) {
    if let (Value::Object(dst_map), Value::Object(src_map)) = (dst, src) {
        for (key, val) in src_map {
            dst_map.insert(key.clone(), val.clone());
        }
    }
}

fn read_string(root: &Value, section: &str, key: &str) -> Option<String> {
    root.get(section)?.get(key)?.as_str().map(str::to_owned)
}

fn read_usize(root: &Value, section: &str, key: &str) -> Option<usize> {
    root.get(section)?
        .get(key)?
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
}

fn read_string_list(root: &Value, section: &str, key: &str) -> Option<Vec<String>> {
    let arr = root.get(section)?.get(key)?.as_array()?;
    Some(
        arr.iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
    )
}

fn read_stringish_list(root: &Value, section: &str, key: &str) -> Option<Vec<String>> {
    let arr = root.get(section)?.get(key)?.as_array()?;
    Some(arr.iter().map(json_scalar_to_string).collect())
}

fn read_mise_env_exempt(root: &Value) -> Vec<MiseEnvExempt> {
    if let Some(arr) = root
        .get("mise_env")
        .and_then(|s| s.get("exempt"))
        .and_then(Value::as_array)
    {
        return arr
            .iter()
            .filter_map(|entry| {
                let file = entry.get("file")?.as_str()?.to_owned();
                let profiles = entry
                    .get("profiles")?
                    .as_array()?
                    .iter()
                    .filter_map(|p| p.as_str().map(str::to_owned))
                    .collect();
                Some(MiseEnvExempt { file, profiles })
            })
            .collect();
    }
    vec![MiseEnvExempt {
        file: "secrets.yml".to_owned(),
        profiles: vec!["dev,hooks".to_owned()],
    }]
}

fn read_exceptions(root: &Value) -> Vec<WorkflowException> {
    let Some(arr) = root.get("exceptions").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|entry| {
            let rule = entry.get("rule")?.as_str()?.to_owned();
            let file = entry.get("file")?.as_str()?.to_owned();
            let reason = entry
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let job = entry.get("job").and_then(Value::as_str).map(str::to_owned);
            let step = entry.get("step").and_then(Value::as_str).map(str::to_owned);
            Some(WorkflowException {
                rule,
                file,
                job,
                step,
                reason,
            })
        })
        .collect()
}

pub(super) fn json_scalar_to_string(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => String::new(),
        Value::Array(_) | Value::Object(_) => val.to_string(),
    }
}

pub(super) fn parse_yaml_to_json(raw: &str) -> Result<Value, KibanError> {
    let docs = Yaml::load_from_str(raw)
        .map_err(|err| KibanError::Eval(format!("invalid YAML document: {err}")))?;
    let Some(first) = docs.first() else {
        return Ok(Value::Object(Map::new()));
    };
    Ok(yaml_to_json(first))
}

fn yaml_scalar_key(node: &Yaml<'_>) -> Option<String> {
    match node {
        Yaml::Value(Scalar::String(s)) => Some(s.as_ref().to_owned()),
        Yaml::Value(Scalar::Integer(n)) => Some(n.to_string()),
        Yaml::Value(Scalar::Boolean(b)) => Some(b.to_string()),
        Yaml::Representation(raw, _, _) => Some(raw.as_ref().to_owned()),
        Yaml::Value(Scalar::Null | Scalar::FloatingPoint(_))
        | Yaml::Sequence(_)
        | Yaml::Mapping(_)
        | Yaml::Tagged(_, _)
        | Yaml::Alias(_)
        | Yaml::BadValue => None,
    }
}

fn yaml_to_json(node: &Yaml<'_>) -> Value {
    match node {
        Yaml::Value(scalar) => match scalar {
            Scalar::Null => Value::Null,
            Scalar::Boolean(b) => Value::Bool(*b),
            Scalar::Integer(i) => Value::from(*i),
            Scalar::FloatingPoint(f) => {
                serde_json::Number::from_f64(f.into_inner()).map_or(Value::Null, Value::Number)
            }
            Scalar::String(s) => Value::String(s.as_ref().to_owned()),
        },
        Yaml::Representation(raw, _, _) => Value::String(raw.as_ref().to_owned()),
        Yaml::Sequence(items) => Value::Array(items.iter().map(yaml_to_json).collect()),
        Yaml::Mapping(entries) => {
            let mut map = Map::with_capacity(entries.len());
            for (k, v) in entries {
                if let Some(key) = yaml_scalar_key(k) {
                    map.insert(key, yaml_to_json(v));
                }
            }
            Value::Object(map)
        }
        Yaml::Tagged(_, inner) => yaml_to_json(inner),
        Yaml::Alias(_) | Yaml::BadValue => Value::Null,
    }
}

pub(super) fn workflow_jobs(doc: &Value) -> BTreeMap<&str, &Value> {
    let mut out = BTreeMap::new();
    if let Some(obj) = doc.get("jobs").and_then(Value::as_object) {
        for (name, job) in obj {
            out.insert(name.as_str(), job);
        }
    }
    out
}

pub(super) fn workflow_triggers(doc: &Value) -> Option<&Value> {
    doc.get("on").or_else(|| doc.get("true"))
}

pub(super) fn is_on_pull_request(doc: &Value) -> bool {
    match workflow_triggers(doc) {
        Some(Value::String(s)) => s == "pull_request",
        Some(Value::Array(items)) => items
            .iter()
            .any(|item| item.as_str() == Some("pull_request")),
        Some(Value::Object(map)) => map.contains_key("pull_request"),
        Some(Value::Null | Value::Bool(_) | Value::Number(_)) | None => false,
    }
}

pub(super) fn find_top_key_line(source: &str, key: &str) -> usize {
    let prefix = format!("{key}:");
    for (idx, line) in source.lines().enumerate() {
        if line.starts_with(&prefix) {
            return idx + 1;
        }
    }
    1
}

pub(super) fn find_job_line(source: &str, job_name: &str) -> usize {
    let needle = format!("{job_name}:");
    let mut in_jobs = false;
    for (idx, line) in source.lines().enumerate() {
        if line.starts_with("jobs:") {
            in_jobs = true;
            continue;
        }
        if in_jobs && !line.is_empty() && !line.starts_with(' ') && !line.starts_with('#') {
            in_jobs = false;
        }
        if in_jobs && line.starts_with("  ") && !line.starts_with("   ") {
            let trimmed = line.trim_start();
            if trimmed == needle || trimmed.starts_with(&format!("{job_name}: ")) {
                return idx + 1;
            }
        }
    }
    1
}
