//! Native `mise` configuration and task layout checks (`mise/*`).

mod script_rules;
mod toml_rules;

use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::fs_path::is_executable_file;
use kiban_core::pack::MISE_PACKS;
use kiban_core::plan::{Plan, Severity};
use regex::Regex;

pub use self::script_rules::ScriptMode;
use self::script_rules::evaluate_script_file;
use self::toml_rules::evaluate_toml_file;
use super::{Selector, line_span, pack_or_selector_active};
use crate::files::DiscoveredFile;

pub(super) struct MisePatterns {
    pub(super) nested_mise: Regex,
    pub(super) chain_and: Regex,
    pub(super) interp_target: Regex,
    pub(super) direct_target: Regex,
    pub(super) tera_arg: Regex,
    pub(super) inline_mise_env: Regex,
    double_quoted: Regex,
    single_quoted: Regex,
    pub(super) allow_nested: Regex,
    pub(super) mise_tools_directive: Regex,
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

    pub(super) fn strip_quotes(&self, input: &str) -> String {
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

pub(super) fn mise_diag(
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
        related: Vec::new(),
    }
}

fn normalize_rel(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_owned()
}

pub(super) fn basename(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, leaf)| leaf)
}

pub(super) fn is_conf_d(path: &str) -> bool {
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

pub(super) fn is_task_toml(path: &str) -> bool {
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
