//! Phase 1 global names and keys for spec tables.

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
