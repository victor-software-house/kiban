//! Schemas for the seven `kiban mcp` tools.

use serde_json::{Value, json};

/// Seven MCP tools exposed by `kiban mcp`.
pub(super) const ALL_TOOL_NAMES: &[&str] = &[
    "kiban_check",
    "kiban_map",
    "kiban_preflight",
    "kiban_symbols",
    "kiban_callers",
    "kiban_architecture",
    "kiban_refactor",
];

pub(super) fn symbolic_tool_schemas() -> Vec<Value> {
    let mut schemas = core_tool_schemas();
    schemas.extend(analysis_tool_schemas());
    schemas
}

fn core_tool_schemas() -> Vec<Value> {
    vec![
        read_only_tool_schema(
            "kiban_check",
            "Run repository checks, active-file lint, --changed or --baseline-from-ref gating, and preview fixes.",
            &json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string", "description": "Repository root path." },
                    "changed": { "type": "boolean", "description": "Check only files changed against default branch." },
                    "baseline_from_ref": { "type": "string", "description": "Gate only findings new against a Git ref." },
                    "selectors": { "type": "array", "items": { "type": "string" } }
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
                    "require_evidence": { "type": "boolean" }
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
                    "max_divergence_params": { "type": "integer" }
                }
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
