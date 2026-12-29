//! Typed Luau host API descriptors and `std.d.luau` renderer.
//!
//! Both `kiban-luau` (runtime bindings) and `kiban-engine` (`kiban ide setup`)
//! use these constants and tables so `std.d.luau` stays in sync with Rust.

mod tables;

use std::fmt::Write as _;

pub use self::tables::LUAU_TABLES;
use crate::{
    assets::LUAU_API_EXAMPLES,
    diagnostic::OutputFormat,
    plan::{
        AuditLevel, BoundaryEnforcement, CompilerJsonFormat, ImportComparator, ImportGroupStrategy,
        ImportSortMode, ReexportPolicy, Severity, TargetOs, VisibilityPromotion,
    },
};

/// One field inside an exported Luau table type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuauField {
    /// Table key name in Luau.
    pub name: &'static str,
    /// Luau type string for the field.
    pub annotation: &'static str,
}

/// One exported Luau table (`export type Name = { ... }`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuauTable {
    /// Exported Luau type name.
    pub name: &'static str,
    /// Ordered table fields.
    pub fields: &'static [LuauField],
}

/// One Phase 1 global function (`declare function ...`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuauFunctionDecl {
    /// Global function name bound in Phase 1.
    pub name: &'static str,
    /// Parameter list inside parentheses.
    pub params: &'static str,
    /// Return type after `: `.
    pub returns: &'static str,
}

/// One Phase 2 host global (`declare name: TableName`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuauGlobalDecl {
    /// Global name bound during Phase 2 callbacks.
    pub name: &'static str,
    /// Exported Luau table name for this global.
    pub table: &'static str,
}

/// Phase 1 global names and keys for spec tables.
pub mod phase1 {
    /// Global `repo { ... }`.
    pub const REPO: &str = "repo";
    /// Global `use { ... }`.
    pub const USE: &str = "use";
    /// Global `disable { ... }`.
    pub const DISABLE: &str = "disable";
    /// Global `configure "<id>" { ... }`.
    pub const CONFIGURE: &str = "configure";
    /// Global `rule "<id>" { ... }`.
    pub const RULE: &str = "rule";
    /// Global `check "<id>" { ... }`.
    pub const CHECK: &str = "check";
    /// Global `tool "<id>" { ... }`.
    pub const TOOL: &str = "tool";
    /// Global `component "<name>" { ... }`.
    pub const COMPONENT: &str = "component";
    /// Global `profile "<name>" { ... }`.
    pub const PROFILE: &str = "profile";
    /// Global `overlay "<name>" { ... }`.
    pub const OVERLAY: &str = "overlay";
    /// Global `size_budget { ... }`.
    pub const SIZE_BUDGET: &str = "size_budget";
    /// Global `ignore { ... }`.
    pub const IGNORE: &str = "ignore";
    /// Global `sanity { ... }`.
    pub const SANITY: &str = "sanity";
    /// Global `artifacts { ... }`.
    pub const ARTIFACTS: &str = "artifacts";
    /// Global `organize_imports { ... }`.
    pub const ORGANIZE_IMPORTS: &str = "organize_imports";
    /// Global `task_queue { ... }`.
    pub const TASK_QUEUE: &str = "task_queue";
    /// Global `grammars { ... }`.
    pub const GRAMMARS: &str = "grammars";

    /// Keys accepted by `RepoSpec`.
    pub mod repo {
        /// Default Git branch name.
        pub const DEFAULT_BRANCH: &str = "default_branch";
        /// Globs for generated files.
        pub const GENERATED: &str = "generated";
        /// Opt-in strict error-promotion profile for heuristic and audit gates.
        pub const STRICT: &str = "strict";
    }

    /// Keys accepted by `RuleSpec`.
    pub mod rule {
        /// Tree-sitter language key.
        pub const LANG: &str = "lang";
        /// File glob filter.
        pub const FILES: &str = "files";
        /// Node or doc selector.
        pub const ON: &str = "on";
        /// Pattern text.
        pub const PATTERN: &str = "pattern";
        /// Severity name.
        pub const SEVERITY: &str = "severity";
        /// Default diagnostic message.
        pub const MESSAGE: &str = "message";
        /// Per-rule allow list.
        pub const ALLOW: &str = "allow";
        /// Custom Luau match callback.
        pub const MATCH: &str = "match";
    }

    /// Keys accepted by `CheckSpec`.
    pub mod check {
        /// Host OS gate.
        pub const OS: &str = "os";
        /// File globs that trigger the check.
        pub const GLOBS: &str = "globs";
        /// External tools required by the check.
        pub const TOOLS: &str = "tools";
        /// External command argv.
        pub const CMD: &str = "cmd";
        /// Luau check callback.
        pub const RUN: &str = "run";
        /// Luau fix callback.
        pub const FIX: &str = "fix";
    }

    /// Keys accepted by `ToolAdapterSpec`.
    pub mod tool {
        /// Executable binary name.
        pub const BIN: &str = "bin";
        /// File globs for this adapter.
        pub const GLOBS: &str = "globs";
    }

    /// Keys accepted by `ComponentSpec`.
    pub mod component {
        /// Relative path inside the repo.
        pub const PATH: &str = "path";
        /// Packs enabled for the component.
        pub const USE: &str = "use";
    }

    /// Keys accepted by `ProfileSpec`.
    pub mod profile {
        /// Host OS gate.
        pub const OS: &str = "os";
        /// Output format name.
        pub const FORMAT: &str = "format";
        /// Selectors to run.
        pub const RUN: &str = "run";
    }

    /// Keys accepted by `OverlaySpec`.
    pub mod overlay {
        /// Disabled IDs added by the overlay.
        pub const DISABLE: &str = "disable";
        /// Extra check IDs enabled by the overlay.
        pub const RUN: &str = "run";
    }

    /// Keys accepted by `SizeBudgetSpec`.
    pub mod size_budget {
        /// Maximum compressed release binary bytes.
        pub const COMPRESSED_MAX_BYTES: &str = "compressed_max_bytes";
        /// Maximum unpacked stripped release binary bytes.
        pub const UNPACKED_MAX_BYTES: &str = "unpacked_max_bytes";
        /// Gzip compression level (`1` through `9`).
        pub const COMPRESSION_LEVEL: &str = "compression_level";
        /// Headroom warning ratio (`0.0 < warn_ratio <= 1.0`).
        pub const WARN_RATIO: &str = "warn_ratio";
    }

    /// Keys accepted by `IgnoreSpec` and `IgnoreOptions`.
    pub mod ignore {
        /// Ordered path globs.
        pub const PATHS: &str = "paths";
        /// Explanation for skipping these paths.
        pub const REASON: &str = "reason";
        /// Optional task or issue identifier.
        pub const TASK: &str = "task";
        /// Per-entry unused-ignore audit override.
        pub const ON_UNUSED: &str = "on_unused";
        /// Global unused-ignore audit level.
        pub const ON_UNUSED_IGNORE: &str = "on_unused_ignore";
        /// Global missing-reason audit level.
        pub const ON_MISSING_REASON: &str = "on_missing_reason";
        /// Enable walking per-folder nested ignore files.
        pub const NESTED_ENABLED: &str = "nested_enabled";
        /// Filename scanned in subfolders for nested ignore rules.
        pub const NESTED_FILENAME: &str = "nested_filename";
        /// Optional maximum subfolder depth for nested ignore walking.
        pub const MAX_NESTED_DEPTH: &str = "max_nested_depth";
        /// Optional unused-rule audit override for nested ignore files.
        pub const NESTED_ON_UNUSED: &str = "nested_on_unused";
        /// Optional missing-reason audit override for nested ignore files.
        pub const NESTED_ON_MISSING_REASON: &str = "nested_on_missing_reason";
        /// Allowed comment metadata keys in nested ignore files.
        pub const NESTED_METADATA_KEYS: &str = "nested_metadata_keys";
    }

    /// Keys accepted by `SanitySpec`.
    pub mod sanity {
        /// Maximum findings per rule per syntax-broken file.
        pub const MAX_PER_RULE_PER_FILE: &str = "max_per_rule_per_file";
        /// Maximum total findings per syntax-broken file.
        pub const MAX_TOTAL_PER_FILE: &str = "max_total_per_file";
    }

    /// Keys accepted by `ArtifactsSpec`.
    pub mod artifacts {
        /// Paths or globs to `index.scip` files.
        pub const SCIP: &str = "scip";
        /// Paths or globs to compact compiler symbol and subtype lookup tables.
        pub const LOOKUP_TABLES: &str = "lookup_tables";
        /// Compiler JSON diagnostic input specs.
        pub const COMPILER_JSON: &str = "compiler_json";
        /// Policy when a configured artifact is stale against disk.
        pub const ON_STALE: &str = "on_stale";
        /// Policy when a configured artifact path or glob matches no file.
        pub const ON_MISSING: &str = "on_missing";
        /// Maximum byte size accepted from any single artifact file.
        pub const MAX_ARTIFACT_BYTES: &str = "max_artifact_bytes";
        /// Allow unverified-hash records to raise reachability confidence.
        pub const TRUST_UNVERIFIED_HASHES: &str = "trust_unverified_hashes";
    }

    /// Keys accepted by `CompilerJsonSpec`.
    pub mod compiler_json {
        /// Path or glob to the compiler JSON file.
        pub const PATH: &str = "path";
        /// Built-in preset or `"custom"`.
        pub const FORMAT: &str = "format";
        /// Explicit JSON pointer field mapping for `"custom"`.
        pub const MAPPING: &str = "mapping";
        /// Optional raw severity to `kiban` severity map.
        pub const SEVERITY_MAP: &str = "severity_map";
    }

    /// Keys accepted by `CompilerJsonMapping`.
    pub mod compiler_json_mapping {
        /// JSON pointer to the relative file path.
        pub const PATH: &str = "path";
        /// JSON pointer to the 1-indexed line number.
        pub const LINE: &str = "line";
        /// JSON pointer to the 1-indexed column number.
        pub const COL: &str = "col";
        /// JSON pointer to the diagnostic code.
        pub const CODE: &str = "code";
        /// JSON pointer to the raw severity string.
        pub const SEVERITY: &str = "severity";
        /// JSON pointer to the diagnostic message.
        pub const MESSAGE: &str = "message";
    }

    /// Keys accepted by `OrganizeImportsSpec` and `AutoImportSpec`.
    pub mod organize_imports {
        /// Enable import organization.
        pub const ENABLED: &str = "enabled";
        /// Grouping strategy (`preserve_blank_lines` or `rules`).
        pub const GROUP_STRATEGY: &str = "group_strategy";
        /// Ordered matcher rules for `"rules"` grouping.
        pub const GROUPS: &str = "groups";
        /// Sort mode (`auto`, comparator, or `none`).
        pub const SORT_MODE: &str = "sort_mode";
        /// Fallback comparator when `"auto"` falls below confidence floor.
        pub const DEFAULT_SORT_MODE: &str = "default_sort_mode";
        /// Minimum normalized inversion confidence in `[0.5, 1.0]`.
        pub const MIN_SORT_CONFIDENCE: &str = "min_sort_confidence";
        /// Tie-break order across comparators under `"auto"`.
        pub const AUTO_SORT_TIEBREAK: &str = "auto_sort_tiebreak";
        /// Keep side-effect imports as fixed barriers.
        pub const SIDE_EFFECT_BOUNDARY: &str = "side_effect_boundary";
        /// Merge duplicate imports from the same module.
        pub const MERGE_DUPLICATES: &str = "merge_duplicates";
        /// Drop unused import bindings when true.
        pub const REMOVE_UNUSED: &str = "remove_unused";
        /// Nested auto-import ranking settings.
        pub const AUTO_IMPORT: &str = "auto_import";
        /// Prefer direct declaring module over barrel re-exports.
        pub const PREFER_DIRECT_OVER_BARREL: &str = "prefer_direct_over_barrel";
        /// Query `kiban-arch` strongly connected component reachability to
        /// avoid cyclic barrels.
        pub const AVOID_SCC_CYCLES: &str = "avoid_scc_cycles";
        /// Scoring weights for the auto-import ranking cascade.
        pub const RANK_WEIGHTS: &str = "rank_weights";
        /// Ordered preferred path globs.
        pub const PREFERRED_PATHS: &str = "preferred_paths";
        /// Ordered avoided path globs.
        pub const AVOIDED_PATHS: &str = "avoided_paths";
    }

    /// Keys accepted by `TaskQueueSpec` and `TaskQueueSchemaSpec`.
    pub mod task_queue {
        /// Explicit enable toggle.
        pub const ENABLED: &str = "enabled";
        /// Local YAML or JSON task manifest paths.
        pub const SOURCES: &str = "sources";
        /// Nested field and status mapping schema.
        pub const SCHEMA: &str = "schema";
        /// Dot-path to the task array inside a manifest.
        pub const ITEMS_PATH: &str = "items_path";
        /// Field name for each task ID.
        pub const ID_FIELD: &str = "id_field";
        /// Field name for each task status.
        pub const STATUS_FIELD: &str = "status_field";
        /// Field name for removal or acceptance notes.
        pub const CRITERIA_FIELD: &str = "criteria_field";
        /// Status labels considered open.
        pub const OPEN_STATUSES: &str = "open_statuses";
        /// Status labels considered closed.
        pub const CLOSED_STATUSES: &str = "closed_statuses";
        /// Audit level when a cited task ID is missing from all sources.
        pub const ON_UNKNOWN_TASK: &str = "on_unknown_task";
        /// Audit level when a cited task is closed.
        pub const ON_CLOSED_TASK: &str = "on_closed_task";
        /// Audit level when an open task lacks removal criteria.
        pub const ON_MISSING_REMOVAL_CRITERIA: &str = "on_missing_removal_criteria";
        /// Optional regex checked against task criteria text.
        pub const REMOVAL_CRITERIA_PATTERN: &str = "removal_criteria_pattern";
        /// Rule IDs or globs requiring a task link on inline disables.
        pub const REQUIRE_TASK_FOR_RULES: &str = "require_task_for_rules";
        /// Require a task link on root and nested ignore entries.
        pub const REQUIRE_TASK_ON_IGNORE: &str = "require_task_on_ignore";
        /// Audit level when a configured manifest file is missing.
        pub const ON_MISSING_SOURCE: &str = "on_missing_source";
        /// Optional Phase-2 Luau resolver callback returning task rows.
        pub const RESOLVE: &str = "resolve";
    }

    /// Keys accepted by `GrammarsSpec` and `DynamicGrammarSpec`.
    pub mod grammars {
        /// Ordered local directories searched for dynamic grammar libraries.
        pub const SEARCH_PATHS: &str = "search_paths";
        /// Map of dynamic language IDs to grammar specs.
        pub const DYNAMIC: &str = "dynamic";
        /// Audit level when a configured library file is missing.
        pub const ON_MISSING: &str = "on_missing";
        /// Audit level when a loaded grammar exports an unsupported ABI.
        pub const ON_ABI_MISMATCH: &str = "on_abi_mismatch";
        /// Disables dynamic grammar loading when `true`.
        pub const DISABLE_DYNAMIC: &str = "disable_dynamic";
        /// Explicit file path, filename, or platform map for a grammar library.
        pub const LIBRARY: &str = "library";
        /// Exported C symbol name (defaults to `tree_sitter_<lang_id>`).
        pub const SYMBOL: &str = "symbol";
        /// File extensions matched by a dynamic grammar.
        pub const EXTENSIONS: &str = "extensions";
        /// Exact basenames matched by a dynamic grammar.
        pub const FILENAMES: &str = "filenames";
        /// Optional hex SHA-256 hash verified before opening the library.
        pub const SHA256: &str = "sha256";
        /// Statement container node kinds for clones and indexing.
        pub const STATEMENT_CONTAINERS: &str = "statement_containers";
        /// Single-line comment prefixes for inline disables.
        pub const COMMENT_PREFIXES: &str = "comment_prefixes";
        /// Punctuation or delimiter node kinds zero-weighted in clones.
        pub const DELIMITER_KINDS: &str = "delimiter_kinds";
        /// Comment or trivia node kinds ignored in clones and scanned for
        /// inline disables.
        pub const IGNORE_NODE_KINDS: &str = "ignore_node_kinds";
        /// Subtree node kinds skipped entirely during clone extraction.
        pub const SKIP_NODE_KINDS: &str = "skip_node_kinds";
    }
}

/// Phase 2 host globals, methods, and payload keys.
pub mod phase2 {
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
}

/// Ordered Phase 1 global functions declared in `std.d.luau`.
pub const PHASE1_FUNCTIONS: &[LuauFunctionDecl] = &[
    LuauFunctionDecl {
        name: phase1::REPO,
        params: "spec: RepoSpec",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::USE,
        params: "packs: { string }",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::DISABLE,
        params: "ids: { string }",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::CONFIGURE,
        params: "id: string",
        returns: "(config: { [string]: any }) -> ()",
    },
    LuauFunctionDecl {
        name: phase1::RULE,
        params: "id: string",
        returns: "(spec: RuleSpec) -> ()",
    },
    LuauFunctionDecl {
        name: phase1::CHECK,
        params: "id: string",
        returns: "(spec: CheckSpec) -> ()",
    },
    LuauFunctionDecl {
        name: phase1::TOOL,
        params: "id: string",
        returns: "(spec: ToolAdapterSpec) -> ()",
    },
    LuauFunctionDecl {
        name: phase1::COMPONENT,
        params: "name: string",
        returns: "(spec: ComponentSpec) -> ()",
    },
    LuauFunctionDecl {
        name: phase1::PROFILE,
        params: "name: string",
        returns: "(spec: ProfileSpec) -> ()",
    },
    LuauFunctionDecl {
        name: phase1::OVERLAY,
        params: "name: string",
        returns: "(spec: OverlaySpec) -> ()",
    },
    LuauFunctionDecl {
        name: phase1::SIZE_BUDGET,
        params: "spec: SizeBudgetSpec",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::IGNORE,
        params: "entries: { string | IgnoreSpec } & IgnoreOptions",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::SANITY,
        params: "spec: SanitySpec",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::ARTIFACTS,
        params: "spec: ArtifactsSpec",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::ORGANIZE_IMPORTS,
        params: "spec: OrganizeImportsSpec",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::TASK_QUEUE,
        params: "spec: TaskQueueSpec",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::GRAMMARS,
        params: "spec: GrammarsSpec",
        returns: "()",
    },
];

/// Ordered Phase 2 host globals bound during check callbacks.
pub const PHASE2_GLOBALS: &[LuauGlobalDecl] = &[
    LuauGlobalDecl {
        name: phase2::GIT,
        table: "GitApi",
    },
    LuauGlobalDecl {
        name: phase2::FS,
        table: "FsApi",
    },
    LuauGlobalDecl {
        name: phase2::PROC,
        table: "ProcApi",
    },
    LuauGlobalDecl {
        name: phase2::CARGO,
        table: "CargoApi",
    },
    LuauGlobalDecl {
        name: phase2::TOML,
        table: "TomlApi",
    },
    LuauGlobalDecl {
        name: phase2::YAML,
        table: "YamlApi",
    },
    LuauGlobalDecl {
        name: phase2::JSON,
        table: "JsonApi",
    },
    LuauGlobalDecl {
        name: phase2::ENV,
        table: "EnvApi",
    },
];

/// Finds a declared table descriptor by name.
#[must_use]
pub fn find_table(name: &str) -> Option<&'static LuauTable> {
    LUAU_TABLES.iter().find(|table| table.name == name)
}

/// Renders the standard `@std` Luau type definitions from the Rust descriptors.
#[must_use]
pub fn render_std_luau_defs() -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        r#"-- Standard kiban Luau type declarations for luau-lsp (`luau-lsp.platform.type = "standard"`)."#
    );
    out.push('\n');
    write_literal_union(&mut out, "Severity", Severity::LUAU_LITERALS);
    write_literal_union(&mut out, "AuditLevel", AuditLevel::LUAU_LITERALS);
    write_literal_union(&mut out, "TargetOs", TargetOs::LUAU_LITERALS);
    write_literal_union(&mut out, "OutputFormat", OutputFormat::LUAU_LITERALS);
    write_literal_union(
        &mut out,
        "CompilerJsonFormat",
        CompilerJsonFormat::LUAU_LITERALS,
    );
    write_literal_union(&mut out, "ReexportPolicy", ReexportPolicy::LUAU_LITERALS);
    write_literal_union(
        &mut out,
        "VisibilityPromotion",
        VisibilityPromotion::LUAU_LITERALS,
    );
    write_literal_union(
        &mut out,
        "BoundaryEnforcement",
        BoundaryEnforcement::LUAU_LITERALS,
    );
    write_literal_union(
        &mut out,
        "ImportGroupStrategy",
        ImportGroupStrategy::LUAU_LITERALS,
    );
    write_literal_union(&mut out, "ImportSortMode", ImportSortMode::LUAU_LITERALS);
    write_literal_union(
        &mut out,
        "ImportComparator",
        ImportComparator::LUAU_LITERALS,
    );
    let _ = writeln!(out, "export type StringOrList = string | {{ string }}");

    for table in LUAU_TABLES {
        out.push('\n');
        let _ = writeln!(out, "export type {} = {{", table.name);
        for field in table.fields {
            let _ = writeln!(out, "\t{}: {},", field.name, field.annotation);
        }
        out.push_str("}\n");
    }

    out.push('\n');
    for func in PHASE1_FUNCTIONS {
        let _ = writeln!(
            out,
            "declare function {}({}): {}",
            func.name, func.params, func.returns
        );
    }

    out.push('\n');
    for global in PHASE2_GLOBALS {
        let _ = writeln!(out, "declare {}: {}", global.name, global.table);
    }

    out
}

/// Renders runnable Luau configuration examples covering every Phase 1 block
/// and built-in subsystem `configure` schema.
#[must_use]
pub fn render_luau_examples() -> String {
    LUAU_API_EXAMPLES.to_owned()
}

fn write_literal_union(out: &mut String, name: &str, literals: &[&str]) {
    let _ = write!(out, "export type {name} = ");
    for (idx, literal) in literals.iter().enumerate() {
        if idx > 0 {
            out.push_str(" | ");
        }
        let _ = write!(out, r#""{literal}""#);
    }
    out.push('\n');
}
