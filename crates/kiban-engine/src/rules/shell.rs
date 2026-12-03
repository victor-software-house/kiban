use kiban_core::diagnostic::Diagnostic;
use kiban_core::plan::{Plan, Severity};
use kiban_syntax::{Node, node_span};

use super::{pack_enabled, rule_enabled};

const SHELL_PACKS: &[&str] = &["@std/shell", "shell"];

const CODE_HEREDOC_EXTENSIONS: &[&str] = &[
    ".py", ".java", ".rs", ".go", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".sh", ".bash",
    ".nix", ".rb", ".pl", ".awk", ".sql", ".c", ".cc", ".cpp", ".h", ".hpp", ".swift",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuleSwitch {
    Off,
    On,
}

#[derive(Debug)]
pub(super) struct ShellRules {
    mise_task_no_inline_mise_env: RuleSwitch,
    mise_task_usage_spec: RuleSwitch,
    no_code_heredoc: RuleSwitch,
    no_embedded_language: RuleSwitch,
}

impl ShellRules {
    pub(super) fn from_plan(plan: &Plan) -> Self {
        if !pack_enabled(&plan.packs, SHELL_PACKS) {
            return Self::disabled();
        }
        Self {
            mise_task_no_inline_mise_env: switch_for(plan, "shell/mise-task-no-inline-mise-env"),
            mise_task_usage_spec: switch_for(plan, "shell/mise-task-usage-spec"),
            no_code_heredoc: switch_for(plan, "shell/no-code-heredoc"),
            no_embedded_language: switch_for(plan, "shell/no-embedded-language"),
        }
    }

    pub(super) const fn is_active(&self) -> bool {
        matches!(self.mise_task_no_inline_mise_env, RuleSwitch::On)
            || matches!(self.mise_task_usage_spec, RuleSwitch::On)
            || matches!(self.no_code_heredoc, RuleSwitch::On)
            || matches!(self.no_embedded_language, RuleSwitch::On)
    }

    pub(super) fn check_node(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        let is_mise_task = is_mise_task_script(path);
        let ignored_script = is_ignored_mise_script(path);

        match node.kind() {
            "variable_assignment" => {
                if is_mise_task && matches!(self.mise_task_no_inline_mise_env, RuleSwitch::On) {
                    check_inline_mise_env(path, node, source, out);
                }
            }
            "simple_expansion" | "expansion" => {
                if is_mise_task && matches!(self.mise_task_usage_spec, RuleSwitch::On) {
                    check_usage_expansion(path, node, source, out);
                }
            }
            "string" => {
                if is_mise_task && matches!(self.mise_task_usage_spec, RuleSwitch::On) {
                    check_usage_string(path, node, source, out);
                }
            }
            "command" => {
                if is_mise_task && matches!(self.mise_task_usage_spec, RuleSwitch::On) {
                    check_usage_command(path, node, source, out);
                }
                if !ignored_script && matches!(self.no_embedded_language, RuleSwitch::On) {
                    check_embedded_language(path, node, source, out);
                }
            }
            "redirected_statement" => {
                if !ignored_script && matches!(self.no_code_heredoc, RuleSwitch::On) {
                    check_code_heredoc(path, node, source, out);
                }
            }
            _ => {}
        }
    }

    fn disabled() -> Self {
        Self {
            mise_task_no_inline_mise_env: RuleSwitch::Off,
            mise_task_usage_spec: RuleSwitch::Off,
            no_code_heredoc: RuleSwitch::Off,
            no_embedded_language: RuleSwitch::Off,
        }
    }
}

fn check_inline_mise_env(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let Some(name_node) = node.child_by_field_name("name") else {
        return;
    };
    if name_node.kind() != "variable_name" {
        return;
    }
    if name_node.utf8_text(source).ok() == Some("MISE_ENV") {
        out.push(Diagnostic {
            rule_id: "shell/mise-task-no-inline-mise-env".to_owned(),
            path: path.to_owned(),
            span: node_span(node),
            severity: Severity::Error,
            message: "Inline MISE_ENV assignment inside a mise task script".to_owned(),
            note: Some(
                "Load mise profiles through repository configuration or caller environment."
                    .to_owned(),
            ),
            fix: None,
        });
    }
}

fn check_usage_expansion(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    if is_inside_function_definition(node) {
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "variable_name"
            && child
                .utf8_text(source)
                .ok()
                .is_some_and(is_positional_index)
        {
            push_usage_diag(path, node, out);
            return;
        }
        if node.kind() == "simple_expansion"
            && child.kind() == "special_variable_name"
            && child.utf8_text(source).ok() == Some("#")
        {
            push_usage_diag(path, node, out);
            return;
        }
    }
    if node.kind() == "expansion" && node.utf8_text(source).ok() == Some("${#}") {
        push_usage_diag(path, node, out);
    }
}

fn check_usage_command(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    if is_inside_function_definition(node) {
        return;
    }
    let Some(name_node) = node.child_by_field_name("name") else {
        return;
    };
    if name_node.kind() != "command_name" {
        return;
    }
    if matches!(name_node.utf8_text(source).ok(), Some("shift" | "getopts")) {
        push_usage_diag(path, node, out);
    }
}

fn check_usage_string(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let Ok(text) = node.utf8_text(source) else {
        return;
    };
    if !contains_usage_dollar_zero(text) {
        return;
    }
    if string_has_zero_expansion(node, source) {
        push_usage_diag(path, node, out);
    }
}

fn push_usage_diag(path: &str, node: Node<'_>, out: &mut Vec<Diagnostic>) {
    out.push(Diagnostic {
        rule_id: "shell/mise-task-usage-spec".to_owned(),
        path: path.to_owned(),
        span: node_span(node),
        severity: Severity::Error,
        message: "Manual CLI argument or usage parsing in a mise task script".to_owned(),
        note: Some(
            "Declare CLI flags with #USAGE headers and read ${usage_<name>} variables.".to_owned(),
        ),
        fix: None,
    });
}

fn check_code_heredoc(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let mut cursor = node.walk();
    let has_heredoc = node
        .children(&mut cursor)
        .any(|child| child.kind() == "heredoc_redirect");
    if !has_heredoc {
        return;
    }

    let body_is_interpreter = node
        .child_by_field_name("body")
        .filter(|body| body.kind() == "command")
        .and_then(|cmd| cmd.child_by_field_name("name"))
        .filter(|name| name.kind() == "command_name")
        .and_then(|name| name.utf8_text(source).ok())
        .is_some_and(is_heredoc_interpreter);

    if body_is_interpreter || has_code_file_redirect(node, source) {
        out.push(Diagnostic {
            rule_id: "shell/no-code-heredoc".to_owned(),
            path: path.to_owned(),
            span: node_span(node),
            severity: Severity::Error,
            message: "Embedded source code heredoc inside a shell script".to_owned(),
            note: Some(
                "Move embedded scripts into dedicated files checked in their native language."
                    .to_owned(),
            ),
            fix: None,
        });
    }
}

fn check_embedded_language(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let Some(name_node) = node.child_by_field_name("name") else {
        return;
    };
    if name_node.kind() != "command_name" {
        return;
    }
    let Ok(cmd) = name_node.utf8_text(source) else {
        return;
    };

    let matched = if is_awk_command(cmd) {
        !command_has_arg(node, source, &["-f", "--file"])
    } else if is_python_command(cmd) {
        command_has_arg(node, source, &["-c"])
    } else if matches!(cmd, "node" | "bun" | "perl" | "ruby") {
        command_has_arg(node, source, &["-e", "--eval"])
    } else {
        false
    };

    if matched {
        out.push(Diagnostic {
            rule_id: "shell/no-embedded-language".to_owned(),
            path: path.to_owned(),
            span: node_span(name_node),
            severity: Severity::Error,
            message: "Embedded interpreter or inline awk program inside a shell script".to_owned(),
            note: Some(
                "Move inline programs into dedicated script files or use structured CLI tools."
                    .to_owned(),
            ),
            fix: None,
        });
    }
}

fn command_has_arg(cmd: Node<'_>, source: &[u8], targets: &[&str]) -> bool {
    let mut cursor = cmd.walk();
    for arg in cmd.children_by_field_name("argument", &mut cursor) {
        if let Ok(text) = arg.utf8_text(source)
            && targets.contains(&text)
        {
            return true;
        }
    }
    false
}

fn has_code_file_redirect(root: Node<'_>, source: &[u8]) -> bool {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "file_redirect"
            && let Some(dest) = node.child_by_field_name("destination")
            && let Ok(text) = dest.utf8_text(source)
        {
            let trimmed = text.trim_end_matches(['"', '\'']);
            if CODE_HEREDOC_EXTENSIONS
                .iter()
                .any(|ext| trimmed.ends_with(ext))
            {
                return true;
            }
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}

fn string_has_zero_expansion(string_node: Node<'_>, source: &[u8]) -> bool {
    let mut cursor = string_node.walk();
    for child in string_node.children(&mut cursor) {
        if matches!(child.kind(), "simple_expansion" | "expansion") {
            let mut inner = child.walk();
            for sub in child.children(&mut inner) {
                if matches!(sub.kind(), "variable_name" | "special_variable_name")
                    && sub.utf8_text(source).ok() == Some("0")
                {
                    return true;
                }
            }
        }
    }
    false
}

fn contains_usage_dollar_zero(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut offset = 0usize;
    while let Some(pos) = lower[offset..].find("usage:") {
        let abs = offset + pos;
        let word_boundary =
            abs == 0 || (!bytes[abs - 1].is_ascii_alphanumeric() && bytes[abs - 1] != b'_');
        if word_boundary {
            let rest = lower[abs + "usage:".len()..].trim_start();
            if rest.starts_with("$0") || rest.starts_with("${0}") {
                return true;
            }
        }
        offset = abs + "usage:".len();
    }
    false
}

fn is_inside_function_definition(node: Node<'_>) -> bool {
    let mut parent = node.parent();
    while let Some(cur) = parent {
        if cur.kind() == "function_definition" {
            return true;
        }
        parent = cur.parent();
    }
    false
}

fn is_positional_index(name: &str) -> bool {
    let bytes = name.as_bytes();
    matches!(bytes.first(), Some(b'1'..=b'9')) && bytes.iter().all(u8::is_ascii_digit)
}

fn is_awk_command(cmd: &str) -> bool {
    matches!(cmd, "awk" | "gawk" | "mawk" | "nawk")
}

fn is_python_command(cmd: &str) -> bool {
    if cmd == "python" || cmd == "python3" {
        return true;
    }
    cmd.strip_prefix("python3.")
        .is_some_and(|minor| !minor.is_empty() && minor.bytes().all(|b| b.is_ascii_digit()))
}

fn is_heredoc_interpreter(cmd: &str) -> bool {
    is_python_command(cmd)
        || is_awk_command(cmd)
        || matches!(cmd, "node" | "bun" | "perl" | "ruby" | "bash" | "sh")
}

fn is_mise_task_script(path: &str) -> bool {
    path.starts_with("mise-tasks/") && !path.starts_with("mise-tasks/lib/")
}

fn is_ignored_mise_script(path: &str) -> bool {
    path.starts_with(".config/mise/scripts/")
}

fn switch_for(plan: &Plan, id: &str) -> RuleSwitch {
    if rule_enabled(&plan.disabled, id) {
        RuleSwitch::On
    } else {
        RuleSwitch::Off
    }
}
