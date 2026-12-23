use super::{LuauField, LuauTable, phase1, phase2};

/// Luau tables written to `std.d.luau`.
pub const LUAU_TABLES: &[LuauTable] = &[
    LuauTable {
        name: "RepoSpec",
        fields: &[
            LuauField {
                name: phase1::repo::DEFAULT_BRANCH,
                annotation: "string?",
            },
            LuauField {
                name: phase1::repo::GENERATED,
                annotation: "{ string }?",
            },
        ],
    },
    LuauTable {
        name: "RuleSpec",
        fields: &[
            LuauField {
                name: phase1::rule::LANG,
                annotation: "string?",
            },
            LuauField {
                name: phase1::rule::FILES,
                annotation: "StringOrList?",
            },
            LuauField {
                name: phase1::rule::ON,
                annotation: "string?",
            },
            LuauField {
                name: phase1::rule::PATTERN,
                annotation: "string?",
            },
            LuauField {
                name: phase1::rule::SEVERITY,
                annotation: "Severity?",
            },
            LuauField {
                name: phase1::rule::MESSAGE,
                annotation: "string?",
            },
            LuauField {
                name: phase1::rule::ALLOW,
                annotation: "StringOrList?",
            },
            LuauField {
                name: phase1::rule::MATCH,
                annotation: "((node: SyntaxNode, report: (diag: DiagnosticInput) -> ()) -> ())?",
            },
        ],
    },
    LuauTable {
        name: "DiagnosticInput",
        fields: &[
            LuauField {
                name: phase2::diag_input::PATH,
                annotation: "string",
            },
            LuauField {
                name: phase2::diag_input::MESSAGE,
                annotation: "string",
            },
            LuauField {
                name: phase2::diag_input::LINE,
                annotation: "number?",
            },
            LuauField {
                name: phase2::diag_input::COL,
                annotation: "number?",
            },
            LuauField {
                name: phase2::diag_input::END_LINE,
                annotation: "number?",
            },
            LuauField {
                name: phase2::diag_input::END_COL,
                annotation: "number?",
            },
            LuauField {
                name: phase2::diag_input::SEVERITY,
                annotation: "Severity?",
            },
            LuauField {
                name: phase2::diag_input::RULE_ID,
                annotation: "string?",
            },
            LuauField {
                name: phase2::diag_input::NOTE,
                annotation: "string?",
            },
        ],
    },
    LuauTable {
        name: "CheckContext",
        fields: &[
            LuauField {
                name: phase2::check_ctx::ROOT,
                annotation: "string",
            },
            LuauField {
                name: phase2::check_ctx::CHECK_ID,
                annotation: "string",
            },
            LuauField {
                name: phase2::check_ctx::FILES,
                annotation: "{ string }",
            },
            LuauField {
                name: phase2::check_ctx::REPORT,
                annotation: "(diag: DiagnosticInput) -> ()",
            },
        ],
    },
    LuauTable {
        name: "CheckSpec",
        fields: &[
            LuauField {
                name: phase1::check::OS,
                annotation: "TargetOs?",
            },
            LuauField {
                name: phase1::check::GLOBS,
                annotation: "StringOrList?",
            },
            LuauField {
                name: phase1::check::TOOLS,
                annotation: "StringOrList?",
            },
            LuauField {
                name: phase1::check::CMD,
                annotation: "StringOrList?",
            },
            LuauField {
                name: phase1::check::RUN,
                annotation: "((ctx: CheckContext) -> ())?",
            },
            LuauField {
                name: phase1::check::FIX,
                annotation: "((ctx: CheckContext) -> ())?",
            },
        ],
    },
    LuauTable {
        name: "ToolAdapterSpec",
        fields: &[
            LuauField {
                name: phase1::tool::BIN,
                annotation: "string?",
            },
            LuauField {
                name: phase1::tool::GLOBS,
                annotation: "StringOrList?",
            },
        ],
    },
    LuauTable {
        name: "ComponentSpec",
        fields: &[
            LuauField {
                name: phase1::component::PATH,
                annotation: "string",
            },
            LuauField {
                name: phase1::component::USE,
                annotation: "StringOrList?",
            },
        ],
    },
    LuauTable {
        name: "ProfileSpec",
        fields: &[
            LuauField {
                name: phase1::profile::OS,
                annotation: "TargetOs?",
            },
            LuauField {
                name: phase1::profile::FORMAT,
                annotation: "OutputFormat?",
            },
            LuauField {
                name: phase1::profile::RUN,
                annotation: "StringOrList?",
            },
        ],
    },
    LuauTable {
        name: "OverlaySpec",
        fields: &[
            LuauField {
                name: phase1::overlay::DISABLE,
                annotation: "StringOrList?",
            },
            LuauField {
                name: phase1::overlay::RUN,
                annotation: "StringOrList?",
            },
        ],
    },
    LuauTable {
        name: "SizeBudgetSpec",
        fields: &[
            LuauField {
                name: phase1::size_budget::COMPRESSED_MAX_BYTES,
                annotation: "number?",
            },
            LuauField {
                name: phase1::size_budget::UNPACKED_MAX_BYTES,
                annotation: "number?",
            },
            LuauField {
                name: phase1::size_budget::COMPRESSION_LEVEL,
                annotation: "number?",
            },
            LuauField {
                name: phase1::size_budget::WARN_RATIO,
                annotation: "number?",
            },
        ],
    },
    LuauTable {
        name: "IgnoreSpec",
        fields: &[
            LuauField {
                name: phase1::ignore::PATHS,
                annotation: "StringOrList",
            },
            LuauField {
                name: phase1::ignore::REASON,
                annotation: "string?",
            },
            LuauField {
                name: phase1::ignore::TASK,
                annotation: "string?",
            },
            LuauField {
                name: phase1::ignore::ON_UNUSED,
                annotation: "AuditLevel?",
            },
        ],
    },
    LuauTable {
        name: "SanitySpec",
        fields: &[
            LuauField {
                name: phase1::sanity::MAX_PER_RULE_PER_FILE,
                annotation: "number?",
            },
            LuauField {
                name: phase1::sanity::MAX_TOTAL_PER_FILE,
                annotation: "number?",
            },
        ],
    },
    LuauTable {
        name: "SyntaxNode",
        fields: &[
            LuauField {
                name: phase2::syntax_node::TEXT,
                annotation: "(self: SyntaxNode) -> string",
            },
            LuauField {
                name: phase2::syntax_node::LINE_COUNT,
                annotation: "(self: SyntaxNode) -> number",
            },
            LuauField {
                name: phase2::syntax_node::IN_TEST_CODE,
                annotation: "(self: SyntaxNode) -> boolean",
            },
            LuauField {
                name: phase2::syntax_node::AS_RUST_STRING,
                annotation: "(self: SyntaxNode) -> string?",
            },
            LuauField {
                name: phase2::syntax_node::TO_RAW_STRING,
                annotation: "(self: SyntaxNode) -> string?",
            },
        ],
    },
    LuauTable {
        name: "ProcResult",
        fields: &[
            LuauField {
                name: phase2::proc_result::CODE,
                annotation: "number",
            },
            LuauField {
                name: phase2::proc_result::OK,
                annotation: "boolean",
            },
            LuauField {
                name: phase2::proc_result::STDOUT,
                annotation: "string",
            },
            LuauField {
                name: phase2::proc_result::STDERR,
                annotation: "string",
            },
        ],
    },
    LuauTable {
        name: "GitApi",
        fields: &[LuauField {
            name: phase2::git::RUN,
            annotation: "(args: { string }) -> ProcResult",
        }],
    },
    LuauTable {
        name: "FsApi",
        fields: &[
            LuauField {
                name: phase2::fs::READ,
                annotation: "(path: string) -> string",
            },
            LuauField {
                name: phase2::fs::EXISTS,
                annotation: "(path: string) -> boolean",
            },
        ],
    },
    LuauTable {
        name: "ProcApi",
        fields: &[LuauField {
            name: phase2::proc::RUN,
            annotation: "(argv: { string }) -> ProcResult",
        }],
    },
    LuauTable {
        name: "CargoApi",
        fields: &[LuauField {
            name: phase2::cargo::RUN,
            annotation: "(args: { string }) -> ProcResult",
        }],
    },
    LuauTable {
        name: "TomlApi",
        fields: &[LuauField {
            name: phase2::toml::PARSE,
            annotation: "(input: string) -> any",
        }],
    },
    LuauTable {
        name: "YamlApi",
        fields: &[LuauField {
            name: phase2::yaml::PARSE,
            annotation: "(input: string) -> any",
        }],
    },
    LuauTable {
        name: "JsonApi",
        fields: &[
            LuauField {
                name: phase2::json::PARSE,
                annotation: "(input: string) -> any",
            },
            LuauField {
                name: phase2::json::STRINGIFY,
                annotation: "(input: any) -> string",
            },
        ],
    },
    LuauTable {
        name: "EnvApi",
        fields: &[LuauField {
            name: phase2::env::GET,
            annotation: "(name: string) -> string?",
        }],
    },
];
