//! Phase 2 host globals, methods, and payload keys.

/// Global `git` table.
pub const GIT: &str = "git";
/// Global `fs` table.
pub const FS: &str = "fs";
/// Global `proc` table.
pub const PROC: &str = "proc";
/// Global `cargo` table.
pub const CARGO: &str = "cargo";
/// Global `toml` table.
pub const TOML: &str = "toml";
/// Global `yaml` table.
pub const YAML: &str = "yaml";
/// Global `json` table.
pub const JSON: &str = "json";
/// Global `env` table.
pub const ENV: &str = "env";

/// Methods on `git`.
pub mod git {
    /// Runs `git` with args.
    pub const RUN: &str = "run";
}

/// Methods on `fs`.
pub mod fs {
    /// Reads a UTF-8 file inside the repo root.
    pub const READ: &str = "read";
    /// Checks whether a confined path exists.
    pub const EXISTS: &str = "exists";
}

/// Methods on `proc`.
pub mod proc {
    /// Runs an argv inside the repo root.
    pub const RUN: &str = "run";
}

/// Methods on `cargo`.
pub mod cargo {
    /// Runs `cargo` with args.
    pub const RUN: &str = "run";
}

/// Methods on `toml`.
pub mod toml {
    /// Parses TOML text into a Luau table.
    pub const PARSE: &str = "parse";
}

/// Methods on `yaml`.
pub mod yaml {
    /// Parses YAML text into a Luau table.
    pub const PARSE: &str = "parse";
}

/// Methods on `json`.
pub mod json {
    /// Parses JSON text into a Luau table.
    pub const PARSE: &str = "parse";
    /// Encodes a Luau table or scalar into JSON text.
    pub const STRINGIFY: &str = "stringify";
}

/// Methods on `env`.
pub mod env {
    /// Reads an env var by name.
    pub const GET: &str = "get";
}

/// Keys returned in `ProcResult`.
pub mod proc_result {
    /// Numeric exit status.
    pub const CODE: &str = "code";
    /// True when exit status is zero.
    pub const OK: &str = "ok";
    /// Captured stdout text.
    pub const STDOUT: &str = "stdout";
    /// Captured stderr text.
    pub const STDERR: &str = "stderr";
}

/// Keys passed in `CheckContext`.
pub mod check_ctx {
    /// Repo root folder path.
    pub const ROOT: &str = "root";
    /// Active check ID.
    pub const CHECK_ID: &str = "check_id";
    /// Relative file list.
    pub const FILES: &str = "files";
    /// Callback that reports a finding.
    pub const REPORT: &str = "report";
}

/// Keys accepted by `DiagnosticInput`.
pub mod diag_input {
    /// Relative file path.
    pub const PATH: &str = "path";
    /// Finding message.
    pub const MESSAGE: &str = "message";
    /// 1-indexed start line.
    pub const LINE: &str = "line";
    /// 1-indexed start column.
    pub const COL: &str = "col";
    /// 1-indexed end line.
    pub const END_LINE: &str = "end_line";
    /// 1-indexed end column.
    pub const END_COL: &str = "end_col";
    /// Optional severity override.
    pub const SEVERITY: &str = "severity";
    /// Optional rule ID override.
    pub const RULE_ID: &str = "rule_id";
    /// Optional fix guidance note.
    pub const NOTE: &str = "note";
}

/// Keys passed in `TaskResolverContext`.
pub mod task_resolver_ctx {
    /// Repo root folder path.
    pub const ROOT: &str = "root";
    /// Configured local manifest paths.
    pub const SOURCES: &str = "sources";
}

/// Keys returned in `TaskRow`.
pub mod task_row {
    /// Task identifier.
    pub const ID: &str = "id";
    /// Task status label.
    pub const STATUS: &str = "status";
    /// Removal or acceptance criteria text.
    pub const CRITERIA: &str = "criteria";
    /// Alternate criteria key matching manifest default.
    pub const ACCEPTANCE_CRITERIA: &str = "acceptance_criteria";
    /// Optional source label shown in diagnostics.
    pub const SOURCE: &str = "source";
    /// Optional 1-indexed line number in the backing snapshot.
    pub const LINE: &str = "line";
}

/// Methods on `SyntaxNode`.
pub mod syntax_node {
    /// Returns UTF-8 text for the node.
    pub const TEXT: &str = "text";
    /// Returns spanned line count.
    pub const LINE_COUNT: &str = "line_count";
    /// True when the node sits inside a test block.
    pub const IN_TEST_CODE: &str = "in_test_code";
    /// Decodes a Rust string literal node.
    pub const AS_RUST_STRING: &str = "as_rust_string";
    /// Formats a Rust string literal as a raw string.
    pub const TO_RAW_STRING: &str = "to_raw_string";
}
