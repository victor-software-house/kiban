//! Import, task queue, and grammar tables for `std.d.luau`.

use crate::luau_api::{
    LuauField, LuauTable,
    phase1::{grammars, organize_imports, task_queue},
};

pub(super) const AUTO_IMPORT_SPEC: LuauTable = LuauTable {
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
};

pub(super) const ORGANIZE_IMPORTS_SPEC: LuauTable = LuauTable {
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
};

pub(super) const TASK_QUEUE_SCHEMA_SPEC: LuauTable = LuauTable {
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
};

pub(super) const TASK_QUEUE_SPEC: LuauTable = LuauTable {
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
};

pub(super) const DYNAMIC_GRAMMAR_SPEC: LuauTable = LuauTable {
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
};

pub(super) const GRAMMARS_SPEC: LuauTable = LuauTable {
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
};
