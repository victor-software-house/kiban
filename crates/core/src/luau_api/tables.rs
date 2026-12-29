use super::{
    LuauField, LuauTable,
    phase1::{
        artifacts, check, compiler_json, compiler_json_mapping, component, grammars, ignore,
        organize_imports, overlay, profile, repo, rule, sanity, size_budget, task_queue, tool,
    },
    phase2::{
        cargo, check_ctx, diag_input, env, fs, git, json, proc, proc_result, syntax_node,
        task_resolver_ctx, task_row, toml, yaml,
    },
};

/// Luau tables written to `std.d.luau`.
pub const LUAU_TABLES: &[LuauTable] = &[
    LuauTable {
        name: "RepoSpec",
        fields: &[
            LuauField {
                name: repo::DEFAULT_BRANCH,
                annotation: "string?",
            },
            LuauField {
                name: repo::GENERATED,
                annotation: "{ string }?",
            },
            LuauField {
                name: repo::STRICT,
                annotation: "boolean?",
            },
        ],
    },
    LuauTable {
        name: "RuleSpec",
        fields: &[
            LuauField {
                name: rule::LANG,
                annotation: "string?",
            },
            LuauField {
                name: rule::FILES,
                annotation: "StringOrList?",
            },
            LuauField {
                name: rule::ON,
                annotation: "string?",
            },
            LuauField {
                name: rule::PATTERN,
                annotation: "string?",
            },
            LuauField {
                name: rule::SEVERITY,
                annotation: "Severity?",
            },
            LuauField {
                name: rule::MESSAGE,
                annotation: "string?",
            },
            LuauField {
                name: rule::ALLOW,
                annotation: "StringOrList?",
            },
            LuauField {
                name: rule::MATCH,
                annotation: "((node: SyntaxNode, report: (diag: DiagnosticInput) -> ()) -> ())?",
            },
        ],
    },
    LuauTable {
        name: "DiagnosticInput",
        fields: &[
            LuauField {
                name: diag_input::PATH,
                annotation: "string",
            },
            LuauField {
                name: diag_input::MESSAGE,
                annotation: "string",
            },
            LuauField {
                name: diag_input::LINE,
                annotation: "number?",
            },
            LuauField {
                name: diag_input::COL,
                annotation: "number?",
            },
            LuauField {
                name: diag_input::END_LINE,
                annotation: "number?",
            },
            LuauField {
                name: diag_input::END_COL,
                annotation: "number?",
            },
            LuauField {
                name: diag_input::SEVERITY,
                annotation: "Severity?",
            },
            LuauField {
                name: diag_input::RULE_ID,
                annotation: "string?",
            },
            LuauField {
                name: diag_input::NOTE,
                annotation: "string?",
            },
        ],
    },
    LuauTable {
        name: "CheckContext",
        fields: &[
            LuauField {
                name: check_ctx::ROOT,
                annotation: "string",
            },
            LuauField {
                name: check_ctx::CHECK_ID,
                annotation: "string",
            },
            LuauField {
                name: check_ctx::FILES,
                annotation: "{ string }",
            },
            LuauField {
                name: check_ctx::REPORT,
                annotation: "(diag: DiagnosticInput) -> ()",
            },
        ],
    },
    LuauTable {
        name: "CheckSpec",
        fields: &[
            LuauField {
                name: check::OS,
                annotation: "TargetOs?",
            },
            LuauField {
                name: check::GLOBS,
                annotation: "StringOrList?",
            },
            LuauField {
                name: check::TOOLS,
                annotation: "StringOrList?",
            },
            LuauField {
                name: check::CMD,
                annotation: "StringOrList?",
            },
            LuauField {
                name: check::RUN,
                annotation: "((ctx: CheckContext) -> ())?",
            },
            LuauField {
                name: check::FIX,
                annotation: "((ctx: CheckContext) -> ())?",
            },
        ],
    },
    LuauTable {
        name: "ToolAdapterSpec",
        fields: &[
            LuauField {
                name: tool::BIN,
                annotation: "string?",
            },
            LuauField {
                name: tool::GLOBS,
                annotation: "StringOrList?",
            },
        ],
    },
    LuauTable {
        name: "ComponentSpec",
        fields: &[
            LuauField {
                name: component::PATH,
                annotation: "string",
            },
            LuauField {
                name: component::USE,
                annotation: "StringOrList?",
            },
        ],
    },
    LuauTable {
        name: "ProfileSpec",
        fields: &[
            LuauField {
                name: profile::OS,
                annotation: "TargetOs?",
            },
            LuauField {
                name: profile::FORMAT,
                annotation: "OutputFormat?",
            },
            LuauField {
                name: profile::RUN,
                annotation: "StringOrList?",
            },
        ],
    },
    LuauTable {
        name: "OverlaySpec",
        fields: &[
            LuauField {
                name: overlay::DISABLE,
                annotation: "StringOrList?",
            },
            LuauField {
                name: overlay::RUN,
                annotation: "StringOrList?",
            },
        ],
    },
    LuauTable {
        name: "SizeBudgetSpec",
        fields: &[
            LuauField {
                name: size_budget::COMPRESSED_MAX_BYTES,
                annotation: "number?",
            },
            LuauField {
                name: size_budget::UNPACKED_MAX_BYTES,
                annotation: "number?",
            },
            LuauField {
                name: size_budget::COMPRESSION_LEVEL,
                annotation: "number?",
            },
            LuauField {
                name: size_budget::WARN_RATIO,
                annotation: "number?",
            },
        ],
    },
    LuauTable {
        name: "IgnoreSpec",
        fields: &[
            LuauField {
                name: ignore::PATHS,
                annotation: "StringOrList",
            },
            LuauField {
                name: ignore::REASON,
                annotation: "string?",
            },
            LuauField {
                name: ignore::TASK,
                annotation: "string?",
            },
            LuauField {
                name: ignore::ON_UNUSED,
                annotation: "AuditLevel?",
            },
        ],
    },
    LuauTable {
        name: "IgnoreOptions",
        fields: &[
            LuauField {
                name: ignore::ON_UNUSED_IGNORE,
                annotation: "AuditLevel?",
            },
            LuauField {
                name: ignore::ON_MISSING_REASON,
                annotation: "AuditLevel?",
            },
            LuauField {
                name: ignore::NESTED_ENABLED,
                annotation: "boolean?",
            },
            LuauField {
                name: ignore::NESTED_FILENAME,
                annotation: "string?",
            },
            LuauField {
                name: ignore::MAX_NESTED_DEPTH,
                annotation: "number?",
            },
            LuauField {
                name: ignore::NESTED_ON_UNUSED,
                annotation: "AuditLevel?",
            },
            LuauField {
                name: ignore::NESTED_ON_MISSING_REASON,
                annotation: "AuditLevel?",
            },
            LuauField {
                name: ignore::NESTED_METADATA_KEYS,
                annotation: "{ string }?",
            },
        ],
    },
    LuauTable {
        name: "SanitySpec",
        fields: &[
            LuauField {
                name: sanity::MAX_PER_RULE_PER_FILE,
                annotation: "number?",
            },
            LuauField {
                name: sanity::MAX_TOTAL_PER_FILE,
                annotation: "number?",
            },
        ],
    },
    LuauTable {
        name: "CompilerJsonMapping",
        fields: &[
            LuauField {
                name: compiler_json_mapping::PATH,
                annotation: "string",
            },
            LuauField {
                name: compiler_json_mapping::LINE,
                annotation: "string?",
            },
            LuauField {
                name: compiler_json_mapping::COL,
                annotation: "string?",
            },
            LuauField {
                name: compiler_json_mapping::CODE,
                annotation: "string?",
            },
            LuauField {
                name: compiler_json_mapping::SEVERITY,
                annotation: "string?",
            },
            LuauField {
                name: compiler_json_mapping::MESSAGE,
                annotation: "string",
            },
        ],
    },
    LuauTable {
        name: "CompilerJsonSpec",
        fields: &[
            LuauField {
                name: compiler_json::PATH,
                annotation: "string",
            },
            LuauField {
                name: compiler_json::FORMAT,
                annotation: "CompilerJsonFormat",
            },
            LuauField {
                name: compiler_json::MAPPING,
                annotation: "CompilerJsonMapping?",
            },
            LuauField {
                name: compiler_json::SEVERITY_MAP,
                annotation: "{ [string]: Severity }?",
            },
        ],
    },
    LuauTable {
        name: "ArtifactsSpec",
        fields: &[
            LuauField {
                name: artifacts::SCIP,
                annotation: "StringOrList?",
            },
            LuauField {
                name: artifacts::LOOKUP_TABLES,
                annotation: "StringOrList?",
            },
            LuauField {
                name: artifacts::COMPILER_JSON,
                annotation: "{ CompilerJsonSpec }?",
            },
            LuauField {
                name: artifacts::ON_STALE,
                annotation: "AuditLevel?",
            },
            LuauField {
                name: artifacts::ON_MISSING,
                annotation: "AuditLevel?",
            },
            LuauField {
                name: artifacts::MAX_ARTIFACT_BYTES,
                annotation: "number?",
            },
            LuauField {
                name: artifacts::TRUST_UNVERIFIED_HASHES,
                annotation: "boolean?",
            },
        ],
    },
    LuauTable {
        name: "AutoImportSpec",
        fields: &[
            LuauField {
                name: organize_imports::PREFER_DIRECT_OVER_BARREL,
                annotation: "boolean?",
            },
            LuauField {
                name: organize_imports::AVOID_SCC_CYCLES,
                annotation: "boolean?",
            },
            LuauField {
                name: organize_imports::RANK_WEIGHTS,
                annotation: "{ [string]: number }?",
            },
            LuauField {
                name: organize_imports::PREFERRED_PATHS,
                annotation: "{ string }?",
            },
            LuauField {
                name: organize_imports::AVOIDED_PATHS,
                annotation: "{ string }?",
            },
        ],
    },
    LuauTable {
        name: "OrganizeImportsSpec",
        fields: &[
            LuauField {
                name: organize_imports::ENABLED,
                annotation: "boolean?",
            },
            LuauField {
                name: organize_imports::GROUP_STRATEGY,
                annotation: "ImportGroupStrategy?",
            },
            LuauField {
                name: organize_imports::GROUPS,
                annotation: "{ any }?",
            },
            LuauField {
                name: organize_imports::SORT_MODE,
                annotation: "ImportSortMode?",
            },
            LuauField {
                name: organize_imports::DEFAULT_SORT_MODE,
                annotation: "ImportComparator?",
            },
            LuauField {
                name: organize_imports::MIN_SORT_CONFIDENCE,
                annotation: "number?",
            },
            LuauField {
                name: organize_imports::AUTO_SORT_TIEBREAK,
                annotation: "{ ImportComparator }?",
            },
            LuauField {
                name: organize_imports::SIDE_EFFECT_BOUNDARY,
                annotation: "boolean?",
            },
            LuauField {
                name: organize_imports::MERGE_DUPLICATES,
                annotation: "boolean?",
            },
            LuauField {
                name: organize_imports::REMOVE_UNUSED,
                annotation: "boolean?",
            },
            LuauField {
                name: organize_imports::AUTO_IMPORT,
                annotation: "AutoImportSpec?",
            },
        ],
    },
    LuauTable {
        name: "TaskQueueSchemaSpec",
        fields: &[
            LuauField {
                name: task_queue::ITEMS_PATH,
                annotation: "string?",
            },
            LuauField {
                name: task_queue::ID_FIELD,
                annotation: "string?",
            },
            LuauField {
                name: task_queue::STATUS_FIELD,
                annotation: "string?",
            },
            LuauField {
                name: task_queue::CRITERIA_FIELD,
                annotation: "string?",
            },
            LuauField {
                name: task_queue::OPEN_STATUSES,
                annotation: "{ string }?",
            },
            LuauField {
                name: task_queue::CLOSED_STATUSES,
                annotation: "{ string }?",
            },
        ],
    },
    LuauTable {
        name: "TaskResolverContext",
        fields: &[
            LuauField {
                name: task_resolver_ctx::ROOT,
                annotation: "string",
            },
            LuauField {
                name: task_resolver_ctx::SOURCES,
                annotation: "{ string }",
            },
        ],
    },
    LuauTable {
        name: "TaskRow",
        fields: &[
            LuauField {
                name: task_row::ID,
                annotation: "string",
            },
            LuauField {
                name: task_row::STATUS,
                annotation: "string",
            },
            LuauField {
                name: task_row::CRITERIA,
                annotation: "StringOrList?",
            },
            LuauField {
                name: task_row::SOURCE,
                annotation: "string?",
            },
            LuauField {
                name: task_row::LINE,
                annotation: "number?",
            },
        ],
    },
    LuauTable {
        name: "TaskQueueSpec",
        fields: &[
            LuauField {
                name: task_queue::ENABLED,
                annotation: "boolean?",
            },
            LuauField {
                name: task_queue::SOURCES,
                annotation: "StringOrList?",
            },
            LuauField {
                name: task_queue::SCHEMA,
                annotation: "TaskQueueSchemaSpec?",
            },
            LuauField {
                name: task_queue::ITEMS_PATH,
                annotation: "string?",
            },
            LuauField {
                name: task_queue::ID_FIELD,
                annotation: "string?",
            },
            LuauField {
                name: task_queue::STATUS_FIELD,
                annotation: "string?",
            },
            LuauField {
                name: task_queue::CRITERIA_FIELD,
                annotation: "string?",
            },
            LuauField {
                name: task_queue::OPEN_STATUSES,
                annotation: "{ string }?",
            },
            LuauField {
                name: task_queue::CLOSED_STATUSES,
                annotation: "{ string }?",
            },
            LuauField {
                name: task_queue::ON_UNKNOWN_TASK,
                annotation: "AuditLevel?",
            },
            LuauField {
                name: task_queue::ON_CLOSED_TASK,
                annotation: "AuditLevel?",
            },
            LuauField {
                name: task_queue::ON_MISSING_REMOVAL_CRITERIA,
                annotation: "AuditLevel?",
            },
            LuauField {
                name: task_queue::REMOVAL_CRITERIA_PATTERN,
                annotation: "string?",
            },
            LuauField {
                name: task_queue::REQUIRE_TASK_FOR_RULES,
                annotation: "StringOrList?",
            },
            LuauField {
                name: task_queue::REQUIRE_TASK_ON_IGNORE,
                annotation: "boolean?",
            },
            LuauField {
                name: task_queue::ON_MISSING_SOURCE,
                annotation: "AuditLevel?",
            },
            LuauField {
                name: task_queue::RESOLVE,
                annotation: "((ctx: TaskResolverContext) -> { TaskRow })?",
            },
        ],
    },
    LuauTable {
        name: "DynamicGrammarSpec",
        fields: &[
            LuauField {
                name: grammars::LIBRARY,
                annotation: "string | { [string]: string }",
            },
            LuauField {
                name: grammars::SYMBOL,
                annotation: "string?",
            },
            LuauField {
                name: grammars::EXTENSIONS,
                annotation: "{ string }?",
            },
            LuauField {
                name: grammars::FILENAMES,
                annotation: "{ string }?",
            },
            LuauField {
                name: grammars::SHA256,
                annotation: "string?",
            },
            LuauField {
                name: grammars::STATEMENT_CONTAINERS,
                annotation: "{ string }?",
            },
            LuauField {
                name: grammars::COMMENT_PREFIXES,
                annotation: "{ string }?",
            },
            LuauField {
                name: grammars::DELIMITER_KINDS,
                annotation: "{ string }?",
            },
            LuauField {
                name: grammars::IGNORE_NODE_KINDS,
                annotation: "{ string }?",
            },
            LuauField {
                name: grammars::SKIP_NODE_KINDS,
                annotation: "{ string }?",
            },
        ],
    },
    LuauTable {
        name: "GrammarsSpec",
        fields: &[
            LuauField {
                name: grammars::SEARCH_PATHS,
                annotation: "{ string }?",
            },
            LuauField {
                name: grammars::DYNAMIC,
                annotation: "{ [string]: DynamicGrammarSpec }?",
            },
            LuauField {
                name: grammars::ON_MISSING,
                annotation: "AuditLevel?",
            },
            LuauField {
                name: grammars::ON_ABI_MISMATCH,
                annotation: "AuditLevel?",
            },
            LuauField {
                name: grammars::DISABLE_DYNAMIC,
                annotation: "boolean?",
            },
        ],
    },
    LuauTable {
        name: "SyntaxNode",
        fields: &[
            LuauField {
                name: syntax_node::TEXT,
                annotation: "(self: SyntaxNode) -> string",
            },
            LuauField {
                name: syntax_node::LINE_COUNT,
                annotation: "(self: SyntaxNode) -> number",
            },
            LuauField {
                name: syntax_node::IN_TEST_CODE,
                annotation: "(self: SyntaxNode) -> boolean",
            },
            LuauField {
                name: syntax_node::AS_RUST_STRING,
                annotation: "(self: SyntaxNode) -> string?",
            },
            LuauField {
                name: syntax_node::TO_RAW_STRING,
                annotation: "(self: SyntaxNode) -> string?",
            },
        ],
    },
    LuauTable {
        name: "ProcResult",
        fields: &[
            LuauField {
                name: proc_result::CODE,
                annotation: "number",
            },
            LuauField {
                name: proc_result::OK,
                annotation: "boolean",
            },
            LuauField {
                name: proc_result::STDOUT,
                annotation: "string",
            },
            LuauField {
                name: proc_result::STDERR,
                annotation: "string",
            },
        ],
    },
    LuauTable {
        name: "GitApi",
        fields: &[LuauField {
            name: git::RUN,
            annotation: "(args: { string }) -> ProcResult",
        }],
    },
    LuauTable {
        name: "FsApi",
        fields: &[
            LuauField {
                name: fs::READ,
                annotation: "(path: string) -> string",
            },
            LuauField {
                name: fs::EXISTS,
                annotation: "(path: string) -> boolean",
            },
        ],
    },
    LuauTable {
        name: "ProcApi",
        fields: &[LuauField {
            name: proc::RUN,
            annotation: "(argv: { string }) -> ProcResult",
        }],
    },
    LuauTable {
        name: "CargoApi",
        fields: &[LuauField {
            name: cargo::RUN,
            annotation: "(args: { string }) -> ProcResult",
        }],
    },
    LuauTable {
        name: "TomlApi",
        fields: &[LuauField {
            name: toml::PARSE,
            annotation: "(input: string) -> any",
        }],
    },
    LuauTable {
        name: "YamlApi",
        fields: &[LuauField {
            name: yaml::PARSE,
            annotation: "(input: string) -> any",
        }],
    },
    LuauTable {
        name: "JsonApi",
        fields: &[
            LuauField {
                name: json::PARSE,
                annotation: "(input: string) -> any",
            },
            LuauField {
                name: json::STRINGIFY,
                annotation: "(input: any) -> string",
            },
        ],
    },
    LuauTable {
        name: "EnvApi",
        fields: &[LuauField {
            name: env::GET,
            annotation: "(name: string) -> string?",
        }],
    },
];
