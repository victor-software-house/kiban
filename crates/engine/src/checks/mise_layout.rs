//! Native `mise` configuration and task layout checks (`mise/*`).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, Severity};
use regex::Regex;

use super::{Selector, line_span, pack_or_selector_active, rule_selected};
use crate::files::DiscoveredFile;

const MISE_PACKS: &[&str] = &["@std/mise", "mise"];
const FLAT_PREFIXES: &[&str] = &["lint-", "hooks-", "specs-", "template-"];

/// Whether a discovered or open `mise-tasks/` file is treated as an
/// executable script task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptMode {
    /// Non-executable file (for example a `.toml` file or helper).
    NotExecutable,
    /// Executable script task file.
    Executable,
}

struct MisePatterns {
    nested_mise: Regex,
    chain_and: Regex,
    interp_target: Regex,
    direct_target: Regex,
    tera_arg: Regex,
    inline_mise_env: Regex,
    double_quoted: Regex,
    single_quoted: Regex,
    allow_nested: Regex,
    mise_tools_directive: Regex,
}

impl MisePatterns {
    fn compile() -> Result<Self, KibanError> {
        let map_err = |err: regex::Error| KibanError::Eval(format!("mise regex error: {err}"));
        Ok(Self {
            nested_mise: Regex::new(
                r#"(?:^|[\s;|&(^`'"{])mise(?:\s+-[A-Za-z]+(?:\s+\S+)?|\s+--\S+(?:\s+\S+)?)*\s+(?:run|r|x|exec)(?:\s|$)"#,
            )
            .map_err(map_err)?,
            chain_and: Regex::new(r"(?:^|[^&])&&(?:[^&]|$)").map_err(map_err)?,
            interp_target: Regex::new(
                r#"(?:^|[\s;|&(`'"{])(?:(?:bash|zsh|dash|ash|sh|bun|node|deno|python3?|nu|ruby)(?:\s+-[A-Za-z]+)*\s+|uv\s+run(?:\s+--?\S+)*\s+)["']?(?:[^\s"'`;|&()]*/)?(mise-tasks/[^\s"'`;|&)]+\.[A-Za-z0-9]+)(?:[\s"'`;|&)]|$)"#,
            )
            .map_err(map_err)?,
            direct_target: Regex::new(
                r#"(?:^|[;|&(`{]\s*)(?:(?:env\s+)?(?:[A-Za-z_][A-Za-z0-9_]*=\S+\s+)*)?["']?(?:[^\s"'`;|&()]*/)?(mise-tasks/[^\s"'`;|&)]+\.[A-Za-z0-9]+)(?:[\s"'`;|&)]|$)"#,
            )
            .map_err(map_err)?,
            tera_arg: Regex::new(r"\{\{\s*(?:arg|option|flag)\s*\(").map_err(map_err)?,
            inline_mise_env: Regex::new(r"(?:^|[\s;|&(^])(?:export\s+)?MISE_ENV=")
                .map_err(map_err)?,
            double_quoted: Regex::new(r#""[^"]*""#).map_err(map_err)?,
            single_quoted: Regex::new(r"'[^']*'").map_err(map_err)?,
            allow_nested: Regex::new(r"^\s*#\s*allow-nested-mise\b").map_err(map_err)?,
            mise_tools_directive: Regex::new(r"^\s*#MISE\s+tools\b").map_err(map_err)?,
        })
    }

    fn strip_quotes(&self, input: &str) -> String {
        let no_double = self.double_quoted.replace_all(input, r#""""#);
        self.single_quoted
            .replace_all(&no_double, "''")
            .into_owned()
    }
}

static MISE_PATTERNS: LazyLock<Result<MisePatterns, String>> =
    LazyLock::new(|| MisePatterns::compile().map_err(|err| err.to_string()));

fn mise_patterns() -> Result<&'static MisePatterns, KibanError> {
    MISE_PATTERNS
        .as_ref()
        .map_err(|msg| KibanError::Eval(msg.clone()))
}

/// Evaluates all 9 native `mise/*` layout rules across discovered `mise`
/// config files and `mise-tasks/` scripts.
///
/// # Errors
///
/// Fails with [`KibanError`] when reading a discovered file fails.
pub fn evaluate_mise_layout(
    _repo_root: &Path,
    plan: &Plan,
    discovered: &[DiscoveredFile],
    selectors: &[Selector],
) -> Result<Vec<Diagnostic>, KibanError> {
    if !pack_or_selector_active(plan, selectors, MISE_PACKS, "mise") {
        return Ok(Vec::new());
    }
    let patterns = mise_patterns()?;
    let mut out = Vec::new();
    for file in discovered {
        let norm = normalize_rel(&file.display_path);
        if is_mise_toml_target(&norm) {
            let source =
                fs::read_to_string(&file.path).map_err(|err| KibanError::io(&file.path, err))?;
            evaluate_toml_file(plan, selectors, patterns, &norm, &source, &mut out);
        } else if is_mise_script_candidate(&norm) && is_executable_file(&file.path) {
            let source =
                fs::read_to_string(&file.path).map_err(|err| KibanError::io(&file.path, err))?;
            evaluate_script_file(plan, selectors, patterns, &norm, &source, &mut out);
        }
    }
    Ok(out)
}

/// Evaluates `mise/*` layout rules against one in-memory buffer (used by
/// `kiban lsp`).
///
/// # Errors
///
/// Fails with [`KibanError`] if internal patterns fail to compile.
pub fn evaluate_mise_buffer(
    plan: &Plan,
    rel_path: &str,
    source: &str,
    script_mode: ScriptMode,
) -> Result<Vec<Diagnostic>, KibanError> {
    if !pack_or_selector_active(plan, &[], MISE_PACKS, "mise") {
        return Ok(Vec::new());
    }
    let norm = normalize_rel(rel_path);
    let patterns = mise_patterns()?;
    let mut out = Vec::new();
    if is_mise_toml_target(&norm) {
        evaluate_toml_file(plan, &[], patterns, &norm, source, &mut out);
    } else if is_mise_script_candidate(&norm) && script_mode == ScriptMode::Executable {
        evaluate_script_file(plan, &[], patterns, &norm, source, &mut out);
    }
    Ok(out)
}

/// Returns true when `rel_path` is a `mise` TOML file or a `mise-tasks/`
/// script path.
#[must_use]
pub fn is_mise_layout_path(rel_path: &str) -> bool {
    let norm = normalize_rel(rel_path);
    is_mise_toml_target(&norm) || is_mise_script_candidate(&norm)
}

fn evaluate_toml_file(
    plan: &Plan,
    selectors: &[Selector],
    patterns: &MisePatterns,
    path: &str,
    source: &str,
    out: &mut Vec<Diagnostic>,
) {
    let Ok(doc) = toml::from_str::<toml::Value>(source) else {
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
    doc: &toml::Value,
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

fn evaluate_script_file(
    plan: &Plan,
    selectors: &[Selector],
    patterns: &MisePatterns,
    path: &str,
    source: &str,
    out: &mut Vec<Diagnostic>,
) {
    let code_lines: Vec<(usize, &str)> = source
        .lines()
        .enumerate()
        .filter_map(|(idx, raw)| {
            let trimmed = raw.trim();
            (!trimmed.is_empty() && !trimmed.starts_with('#')).then_some((idx + 1, trimmed))
        })
        .collect();

    if rule_selected(plan, selectors, "mise/short-script-task") && code_lines.len() <= 1 {
        let count = code_lines.len();
        out.push(mise_diag(
            "mise/short-script-task",
            path,
            source,
            1,
            format!(
                "{path} has {count} command line(s); move short tasks into mise-tasks/<group>.toml or .config/mise/conf.d/<group>.toml"
            ),
        ));
    }

    if rule_selected(plan, selectors, "mise/no-nested-mise") {
        let allowed = source
            .lines()
            .any(|line| patterns.allow_nested.is_match(line));
        if !allowed {
            for (line_num, line) in &code_lines {
                let unquoted = patterns.strip_quotes(line);
                if patterns.nested_mise.is_match(&unquoted) {
                    out.push(mise_diag(
                        "mise/no-nested-mise",
                        path,
                        source,
                        *line_num,
                        format!(
                            "{path} invokes nested mise run/x/exec; use depends or direct tool calls (or mark a fixture probe with # allow-nested-mise)"
                        ),
                    ));
                    break;
                }
            }
        }
    }

    if rule_selected(plan, selectors, "mise/no-task-tools") {
        for (idx, line) in source.lines().enumerate() {
            if patterns.mise_tools_directive.is_match(line) {
                out.push(mise_diag(
                    "mise/no-task-tools",
                    path,
                    source,
                    idx + 1,
                    format!(
                        "{path} declares #MISE tools inside mise-tasks/; move tools to mise.toml or mise.<env>.toml to avoid duplicate lock entries"
                    ),
                ));
                break;
            }
        }
    }
}

fn mise_diag(
    rule_id: &str,
    path: &str,
    source: &str,
    line_num: usize,
    message: String,
) -> Diagnostic {
    Diagnostic {
        rule_id: rule_id.to_owned(),
        path: path.to_owned(),
        span: line_span(source, line_num),
        severity: Severity::Error,
        message,
        note: None,
        fix: None,
    }
}

fn normalize_rel(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_owned()
}

fn basename(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, leaf)| leaf)
}

fn is_conf_d(path: &str) -> bool {
    let Some(rest) = path
        .strip_prefix(".config/mise/conf.d/")
        .or_else(|| path.strip_prefix(".mise/conf.d/"))
        .or_else(|| path.strip_prefix("mise/conf.d/"))
        .or_else(|| path.rsplit_once("/.config/mise/conf.d/").map(|(_, r)| r))
        .or_else(|| path.rsplit_once("/.mise/conf.d/").map(|(_, r)| r))
        .or_else(|| path.rsplit_once("/mise/conf.d/").map(|(_, r)| r))
    else {
        return false;
    };
    !rest.contains('/') && Path::new(rest).extension().is_some_and(|ext| ext == "toml")
}

fn is_task_toml(path: &str) -> bool {
    let in_tasks = path.starts_with("mise-tasks/") || path.contains("/mise-tasks/");
    in_tasks && Path::new(path).extension().is_some_and(|ext| ext == "toml")
}

fn is_root_mise(path: &str) -> bool {
    if is_conf_d(path) || is_task_toml(path) {
        return false;
    }
    let name = basename(path);
    name == "mise.toml"
        || (name.starts_with("mise.")
            && Path::new(name).extension().is_some_and(|ext| ext == "toml"))
}

fn is_mise_toml_target(path: &str) -> bool {
    is_root_mise(path) || is_conf_d(path) || is_task_toml(path)
}

fn is_mise_script_candidate(path: &str) -> bool {
    let under_tasks = path.starts_with("mise-tasks/") || path.contains("/mise-tasks/");
    let in_lib = path.starts_with("mise-tasks/lib/") || path.contains("/mise-tasks/lib/");
    let is_toml = Path::new(path).extension().is_some_and(|ext| ext == "toml");
    under_tasks && !in_lib && !is_toml
}

fn is_executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(path) {
            return meta.permissions().mode() & 0o111 != 0;
        }
        false
    }
    #[cfg(not(unix))]
    {
        fs::read_to_string(path).is_ok_and(|text| text.starts_with("#!"))
    }
}

fn collect_toml_tasks<'a>(path: &str, doc: &'a toml::Value) -> Vec<(String, &'a toml::Value)> {
    let mut out = Vec::new();
    let table = if is_task_toml(path) {
        doc.as_table()
    } else {
        doc.get("tasks").and_then(toml::Value::as_table)
    };
    if let Some(tbl) = table {
        for (name, decl) in tbl {
            out.push((name.clone(), decl));
        }
    }
    out
}

fn extract_task_runs(decl: &toml::Value) -> Vec<&str> {
    if let Some(s) = decl.as_str() {
        return vec![s];
    }
    if let Some(arr) = decl.as_array() {
        return arr.iter().filter_map(toml::Value::as_str).collect();
    }
    if let Some(tbl) = decl.as_table()
        && let Some(run) = tbl.get("run")
    {
        if let Some(s) = run.as_str() {
            return vec![s];
        }
        if let Some(arr) = run.as_array() {
            return arr.iter().filter_map(toml::Value::as_str).collect();
        }
    }
    Vec::new()
}

fn env_conf_d_has_tools(doc: &toml::Value) -> bool {
    if doc.get("tools").is_some() {
        return true;
    }
    doc.get("tasks")
        .and_then(toml::Value::as_table)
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
