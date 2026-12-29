//! Schemas for the ten `kiban mcp` tools.

use serde_json::{Value, json};

/// Ten MCP tools exposed by `kiban mcp`.
pub(super) const ALL_TOOL_NAMES: &[&str] = &[
    "kiban_check",
    "kiban_map",
    "kiban_preflight",
    "kiban_symbols",
    "kiban_callers",
    "kiban_architecture",
    "kiban_refactor",
    "kiban_extract_file",
    "kiban_organize_imports",
    "kiban_rename",
];

pub(super) fn symbolic_tool_schemas() -> Vec<Value> {
    let mut schemas = core_tool_schemas();
    schemas.extend(analysis_tool_schemas());
    schemas.extend(refactor_tool_schemas());
    schemas
}

fn core_tool_schemas() -> Vec<Value> {
    vec![
        read_only_tool_schema(
            "kiban_check",
            "Run repository checks, active-file lint, --changed or --baseline-from-ref gating, offline artifacts, and preview fixes.",
            &json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string", "description": "Repository root path." },
                    "changed": { "type": "boolean", "description": "Check only files changed against default branch." },
                    "baseline_from_ref": { "type": "string", "description": "Gate only findings new against a Git ref." },
                    "selectors": { "type": "array", "items": { "type": "string" } },
                    "scip": { "type": "array", "items": { "type": "string" }, "description": "Offline index.scip paths or globs." },
                    "compiler_json": { "type": "array", "items": { "type": "string" }, "description": "Offline compiler JSON specs (<format>:<path>)." },
                    "lsp": { "type": "boolean", "description": "Query external language servers when workspace is trusted." }
                }
            }),
        ),
        read_only_tool_schema(
            "kiban_map",
            "Render a token-capped Personalized PageRank map, Shared Utility Hotspots, file_context, or module_api.",
            &json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string" },
                    "tokens": { "type": "integer" },
                    "focus": { "type": "array", "items": { "type": "string" } },
                    "mention": { "type": "array", "items": { "type": "string" } },
                    "file_context": { "type": "string" },
                    "module_api": { "type": "string" },
                    "no_hotspots": { "type": "boolean" }
                }
            }),
        ),
        read_only_tool_schema(
            "kiban_preflight",
            "Pre-write gate for symbol clashes, duplicate stems, boundary preview, and blast radius.",
            &json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string" },
                    "target": { "type": "string" },
                    "name": { "type": "string" },
                    "signature": { "type": "string" },
                    "snippet": { "type": "string" },
                    "max_results": { "type": "integer" }
                },
                "required": ["target", "name"]
            }),
        ),
    ]
}

fn analysis_tool_schemas() -> Vec<Value> {
    vec![
        read_only_tool_schema(
            "kiban_symbols",
            "Six-layer fuzzy and CamelCase symbol search plus cross-crate duplicate stems.",
            &json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string" },
                    "query": { "type": "string" },
                    "max_results": { "type": "integer" },
                    "max_edits": { "type": "integer" }
                },
                "required": ["query"]
            }),
        ),
        read_only_tool_schema(
            "kiban_callers",
            "Symbolic file + Symbol.Member caller lookup with token-based paging.",
            &json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string" },
                    "path": { "type": "string" },
                    "symbol": { "type": "string" },
                    "max_tokens": { "type": "integer" },
                    "cursor": { "type": "integer" }
                },
                "required": ["path", "symbol"]
            }),
        ),
        read_only_tool_schema(
            "kiban_architecture",
            "Audit boundaries, cycle breakers, DSM matrix, containment, and line-anchor drift.",
            &json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string" },
                    "dsm": { "type": "boolean" },
                    "depth": { "type": "integer" },
                    "focus": { "type": "string" },
                    "cycles_only": { "type": "boolean" },
                    "require_evidence": { "type": "boolean" },
                    "lsp": { "type": "boolean", "description": "Verify dead-code findings and pull diagnostics via external LSP." }
                }
            }),
        ),
        read_only_tool_schema(
            "kiban_refactor",
            "Return read-only EditPlan unified diffs for anti-unification or syntax-template rewrites.",
            &json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string" },
                    "helper_name": { "type": "string" },
                    "lang": { "type": "string" },
                    "pattern": { "type": "string" },
                    "replace": { "type": "string" },
                    "roi_multiplier": { "type": "number" },
                    "max_total_params": { "type": "integer" },
                    "max_divergence_params": { "type": "integer" },
                    "lsp": { "type": "boolean", "description": "Use lazy external LSP type lookup when syntax trees lack a type." }
                }
            }),
        ),
    ]
}

fn refactor_tool_schemas() -> Vec<Value> {
    vec![
        read_only_tool_schema(
            "kiban_extract_file",
            "Plan a read-only EditPlan moving declarations into a target file with import and caller updates.",
            &json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string" },
                    "source": { "type": "string", "description": "Repository-relative source file path." },
                    "target": { "type": "string", "description": "Repository-relative destination file path." },
                    "symbols": { "type": "array", "items": { "type": "string" }, "description": "Declaration names to move." },
                    "reexport": { "type": "string", "enum": ["never", "public_only", "always"], "description": "Re-export policy at source." },
                    "visibility_promotion": { "type": "string", "enum": ["minimal", "none"], "description": "Visibility promotion policy." },
                    "preserve_headers": { "type": "boolean" },
                    "update_callers": { "type": "boolean" },
                    "enforce_boundaries": { "type": "string", "enum": ["ignore", "warn", "error"], "description": "Boundary check mode." },
                    "allow_existing_target": { "type": "boolean" },
                    "lsp": { "type": "boolean", "description": "Verify cross-file references via external LSP." }
                },
                "required": ["source", "target", "symbols"]
            }),
        ),
        read_only_tool_schema(
            "kiban_organize_imports",
            "Return a read-only EditPlan sorting, grouping, deduplicating, and optionally pruning unused imports.",
            &json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string" },
                    "paths": { "type": "array", "items": { "type": "string" }, "description": "Specific repository-relative files to organize; defaults to all indexed files." },
                    "remove_unused": { "type": "boolean", "description": "Drop unused imports when safe." }
                }
            }),
        ),
        read_only_tool_schema(
            "kiban_rename",
            "Plan a read-only cross-file symbol rename via an external language server.",
            &json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string" },
                    "path": { "type": "string", "description": "Repository-relative file path." },
                    "line": { "type": "integer", "description": "1-based line number of the symbol." },
                    "column": { "type": "integer", "description": "1-based UTF-8 column of the symbol." },
                    "byte_offset": { "type": "integer", "description": "Optional 0-based byte offset overriding line and column." },
                    "new_name": { "type": "string", "description": "Replacement identifier name." }
                },
                "required": ["path", "new_name"]
            }),
        ),
    ]
}

fn read_only_tool_schema(name: &str, description: &str, input_schema: &Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
        "annotations": {
            "readOnlyHint": true,
            "idempotentHint": true
        }
    })
}
