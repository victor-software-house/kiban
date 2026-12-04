//! Script-file task checks under `mise-tasks/` for `mise/*`.

use std::fs;
use std::path::Path;

use kiban_core::diagnostic::Diagnostic;
use kiban_core::plan::Plan;

use super::super::{Selector, rule_selected};
use super::{MisePatterns, mise_diag};

/// Whether a discovered or open `mise-tasks/` file is treated as an
/// executable script task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptMode {
    /// Non-executable file (for example a `.toml` file or helper).
    NotExecutable,
    /// Executable script task file.
    Executable,
}

pub(super) fn evaluate_script_file(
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

pub(super) fn is_executable_file(path: &Path) -> bool {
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
