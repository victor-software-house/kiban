//! Phase 2 runtime sandbox API table descriptors for `std.d.luau`.

use crate::luau_api::{
    LuauField, LuauTable,
    phase2::{
        cargo, check_ctx, diag_input, env, fs, git, json, proc, proc_result, syntax_node,
        task_resolver_ctx, task_row, toml, yaml,
    },
};

pub(super) const DIAGNOSTIC_INPUT: LuauTable = LuauTable {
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
};

pub(super) const CHECK_CONTEXT: LuauTable = LuauTable {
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
};

pub(super) const TASK_RESOLVER_CONTEXT: LuauTable = LuauTable {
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
};

pub(super) const TASK_ROW: LuauTable = LuauTable {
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
};

pub(super) const SYNTAX_NODE: LuauTable = LuauTable {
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
};

pub(super) const PROC_RESULT: LuauTable = LuauTable {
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
};

pub(super) const GIT_API: LuauTable = LuauTable {
    name: "GitApi",
    fields: &[LuauField {
        name: git::RUN,
        annotation: "(args: { string }) -> ProcResult",
    }],
};

pub(super) const FS_API: LuauTable = LuauTable {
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
};

pub(super) const PROC_API: LuauTable = LuauTable {
    name: "ProcApi",
    fields: &[LuauField {
        name: proc::RUN,
        annotation: "(argv: { string }) -> ProcResult",
    }],
};

pub(super) const CARGO_API: LuauTable = LuauTable {
    name: "CargoApi",
    fields: &[LuauField {
        name: cargo::RUN,
        annotation: "(args: { string }) -> ProcResult",
    }],
};

pub(super) const TOML_API: LuauTable = LuauTable {
    name: "TomlApi",
    fields: &[LuauField {
        name: toml::PARSE,
        annotation: "(input: string) -> any",
    }],
};

pub(super) const YAML_API: LuauTable = LuauTable {
    name: "YamlApi",
    fields: &[LuauField {
        name: yaml::PARSE,
        annotation: "(input: string) -> any",
    }],
};

pub(super) const JSON_API: LuauTable = LuauTable {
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
};

pub(super) const ENV_API: LuauTable = LuauTable {
    name: "EnvApi",
    fields: &[LuauField {
        name: env::GET,
        annotation: "(name: string) -> string?",
    }],
};
