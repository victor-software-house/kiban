//! Core Phase 1 config tables for `std.d.luau`.

use crate::luau_api::{
    LuauField, LuauTable,
    phase1::{
        artifacts, check, compiler_json, compiler_json_mapping, component, ignore, overlay,
        profile, repo, rule, sanity, size_budget, tool,
    },
};

pub(super) const REPO_SPEC: LuauTable = LuauTable {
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
};

pub(super) const RULE_SPEC: LuauTable = LuauTable {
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
};

pub(super) const CHECK_SPEC: LuauTable = LuauTable {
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
};

pub(super) const TOOL_ADAPTER_SPEC: LuauTable = LuauTable {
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
};

pub(super) const COMPONENT_SPEC: LuauTable = LuauTable {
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
};

pub(super) const PROFILE_SPEC: LuauTable = LuauTable {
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
};

pub(super) const OVERLAY_SPEC: LuauTable = LuauTable {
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
};

pub(super) const SIZE_BUDGET_SPEC: LuauTable = LuauTable {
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
};

pub(super) const IGNORE_SPEC: LuauTable = LuauTable {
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
};

pub(super) const IGNORE_OPTIONS: LuauTable = LuauTable {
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
};

pub(super) const SANITY_SPEC: LuauTable = LuauTable {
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
};

pub(super) const COMPILER_JSON_MAPPING: LuauTable = LuauTable {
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
};

pub(super) const COMPILER_JSON_SPEC: LuauTable = LuauTable {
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
};

pub(super) const ARTIFACTS_SPEC: LuauTable = LuauTable {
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
};
